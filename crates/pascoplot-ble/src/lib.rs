//! Async BLE worker service bridging [`pascorust`] directly into `pascoplot-app`.
//!
//! Runs on a dedicated background `tokio` multi-threaded runtime so BLE scanning, connecting,
//! concurrent multi-sensor sampling (up to 100 Hz), idle keepalives, diagnostic GATT/telemetry
//! logging, and `//code.Node` / `//control.Node` actuator commands never block the `egui` UI.

pub mod diag;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use pascoplot_core::{MeasurementSpec, NodeKind};
use pascorust::{
    BATTERY_LEVEL_UUID, CodeNode, ControlNode, ControlPort, DiscoveredDevice, Icon, LedMatrix,
    NotificationPacket, PascoDevice, PascoError, PascoScanner, PowerOutChannel, PowerOutMode,
    ServoCommand, ServoPort, protocol::parse_notification,
};
use tokio::sync::{Mutex, broadcast, mpsc};
use tokio::task::JoinHandle;
use tracing::{debug, warn};

pub use diag::BleDiagLogger;

use crate::diag::{format_hex, printable_utf8_preview};

/// Interval between idle fire-and-forget keepalive pings (`0x00`) when connected and not recording.
const IDLE_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);

/// Commands sent from the UI thread to the background BLE actor.
#[derive(Debug, Clone)]
pub enum BleCommand {
    /// Scan for nearby PASCO wireless sensors.
    Scan {
        /// Optional substring filter.
        filter: Option<String>,
    },
    /// Connect to a previously scanned device by address.
    Connect {
        /// BLE address string.
        address: String,
        /// Display name for error reporting.
        name: String,
    },
    /// Scan and connect using the 6-digit printed serial ID (e.g. `"055-808"`).
    ConnectById {
        /// 6-digit serial ID.
        serial: String,
    },
    /// Disconnect one sensor (or all sensors if `None`).
    Disconnect {
        /// Target sensor ID.
        sensor_id: Option<String>,
    },
    /// Start concurrent sampling of all connected real BLE sensors.
    StartRecording {
        /// Target sample rate in Hz (`1..=100`).
        rate_hz: u32,
        /// Optional per-sensor subset of measurement names to poll (empty/absent = poll all).
        /// Filtering avoids polling unused channels on multi-channel sensors (e.g. Force Accel).
        active_measurements: HashMap<String, Vec<String>>,
    },
    /// Stop active BLE sampling.
    StopRecording,
    /// Enable or disable diagnostic BLE file logging.
    SetLogging {
        /// `true` to start writing a timestamped diagnostic log, `false` to stop.
        enabled: bool,
    },
    /// Send a `//code.Node` actuator command.
    CodeNode {
        /// Connected `//code.Node` sensor ID.
        sensor_id: String,
        /// Action to perform.
        action: CodeNodeAction,
    },
    /// Send a `//control.Node` actuator command.
    ControlNode {
        /// Connected `//control.Node` sensor ID.
        sensor_id: String,
        /// Action to perform.
        action: ControlNodeAction,
    },
    /// Disconnect all sensors and terminate the actor cleanly.
    Shutdown,
}

/// Actuator commands for a connected `//code.Node`.
#[derive(Debug, Clone)]
pub enum CodeNodeAction {
    /// Set the full 5×5 LED matrix bitmask at `intensity`.
    SetMatrix {
        /// 5×5 bitmask.
        matrix: LedMatrix,
        /// Brightness `0..=255`.
        intensity: u8,
    },
    /// Display a preset icon.
    ShowIcon {
        /// Preset icon.
        icon: Icon,
        /// Brightness `0..=255`.
        intensity: u8,
    },
    /// Set RGB LED channels (`0..=255`).
    SetRgb {
        /// Red.
        r: u8,
        /// Green.
        g: u8,
        /// Blue.
        b: u8,
    },
    /// Set built-in speaker frequency in Hz (`0` = off).
    SetSound {
        /// Frequency in Hz.
        frequency_hz: u16,
    },
    /// Scroll text across the 5×5 display.
    ScrollText {
        /// Text to scroll.
        text: String,
        /// Brightness `0..=255`.
        intensity: u8,
    },
    /// Reset all outputs off.
    Reset,
}

/// Actuator commands for a connected `//control.Node`.
#[derive(Debug, Clone)]
pub enum ControlNodeAction {
    /// Rotate steppers A & B continuously.
    RotateSteppers {
        /// Port A target speed (deg/s).
        speed_a: f64,
        /// Port A acceleration (deg/s²).
        accel_a: f64,
        /// Port B target speed (deg/s).
        speed_b: f64,
        /// Port B acceleration (deg/s²).
        accel_b: f64,
    },
    /// Stop steppers A & B.
    StopSteppers {
        /// Deceleration (deg/s²).
        accel: f64,
    },
    /// Set servo port 1 or 2.
    SetServo {
        /// Target servo port.
        port: ServoPort,
        /// Target servo command.
        command: ServoCommand,
    },
    /// Set Power Output Board channel.
    SetPowerOut {
        /// Port A or B.
        port: ControlPort,
        /// Channel 1 or 2.
        channel: PowerOutChannel,
        /// USB or PWM terminal output.
        mode: PowerOutMode,
    },
    /// Set Greenhouse Grow Light intensity (`0..=100%`).
    SetGreenhouse {
        /// Port A or B.
        port: ControlPort,
        /// Red percent.
        red_percent: f64,
        /// Blue percent.
        blue_percent: f64,
    },
    /// Set built-in beeper frequency (`0` = off).
    SetSound {
        /// Frequency in Hz.
        frequency_hz: u16,
    },
    /// Stop all accessories.
    Reset,
}

/// Discovery record pushed to the UI after a BLE scan.
#[derive(Debug, Clone)]
pub struct ScannedSensor {
    /// BLE address.
    pub address: String,
    /// Human-readable name.
    pub name: String,
    /// 6-digit serial ID if present.
    pub serial: String,
    /// RSSI if reported.
    pub rssi: Option<i16>,
}

/// Connected sensor metadata pushed to the UI upon connection.
#[derive(Debug, Clone)]
pub struct ConnectedSensor {
    /// Unique ID (BLE address).
    pub id: String,
    /// BLE address.
    pub address: String,
    /// Human-readable display name.
    pub name: String,
    /// 6-digit printed serial ID.
    pub serial: String,
    /// Special node capability (`Standard`, `CodeNode`, `ControlNode`).
    pub node_kind: NodeKind,
    /// GATT Battery level (`0..=100%`) if available.
    pub battery_level: Option<u8>,
    /// Measurements & units exposed by this sensor.
    pub measurements: Vec<MeasurementSpec>,
}

/// Events emitted by [`BleService`] to be drained by the UI thread.
#[derive(Debug, Clone)]
pub enum BleEvent {
    /// BLE scan finished.
    ScanFinished(Vec<ScannedSensor>),
    /// Sensor connected and initialized.
    Connected(ConnectedSensor),
    /// Connection attempt failed.
    ConnectFailed {
        /// Target ID/address or serial.
        id: String,
        /// Display name.
        name: String,
        /// Error detail.
        error: String,
    },
    /// Sensor disconnected (manually or due to unexpected BLE drop/timeout).
    Disconnected {
        /// Sensor ID.
        id: String,
    },
    /// Live battery level update broadcast by a connected PASCO sensor (`0x85` event).
    BatteryLevel {
        /// Sensor ID.
        id: String,
        /// Battery charge percentage (`0..=100`).
        percent: u8,
    },
    /// One synchronized multi-sensor sample batch.
    SampleBatch {
        /// Elapsed time in seconds since recording started.
        elapsed_s: f64,
        /// `"<sensor_id>:<measurement>" -> value`.
        values: HashMap<String, f64>,
    },
    /// Diagnostic BLE logging toggled on or off.
    LoggingState {
        /// Whether logging is currently active.
        enabled: bool,
        /// Active log file path when enabled.
        path: Option<PathBuf>,
    },
    /// Non-fatal error banner message.
    Error(String),
}

enum DeviceHandle {
    Standard(PascoDevice),
    Code(CodeNode),
    Control(ControlNode),
}

impl DeviceHandle {
    fn as_device(&self) -> &PascoDevice {
        match self {
            Self::Standard(d) => d,
            Self::Code(cn) => cn.device(),
            Self::Control(ctrl) => ctrl.device(),
        }
    }

    fn as_device_mut(&mut self) -> &mut PascoDevice {
        match self {
            Self::Standard(d) => d,
            Self::Code(cn) => cn.device_mut(),
            Self::Control(ctrl) => ctrl.device_mut(),
        }
    }

    async fn disconnect(&mut self) {
        match self {
            Self::Standard(d) => {
                let _ = d.disconnect().await;
            }
            Self::Code(cn) => {
                let _ = cn.reset().await;
                let _ = cn.disconnect().await;
            }
            Self::Control(ctrl) => {
                let _ = ctrl.disconnect().await;
            }
        }
    }
}

struct ActiveDevice {
    id: String,
    name: String,
    measurements: Vec<String>,
    device: Arc<Mutex<DeviceHandle>>,
    notif_task: Option<JoinHandle<()>>,
    keepalive_failures: u32,
}

impl Drop for ActiveDevice {
    fn drop(&mut self) {
        if let Some(h) = self.notif_task.take() {
            h.abort();
        }
    }
}

/// Handle owned by the UI to communicate with the background `pascorust` BLE actor.
pub struct BleService {
    cmd_tx: mpsc::UnboundedSender<BleCommand>,
    evt_rx: mpsc::UnboundedReceiver<BleEvent>,
    diag: Arc<BleDiagLogger>,
    _runtime: tokio::runtime::Runtime,
}

impl BleService {
    /// Spawn the background BLE runtime and actor.
    ///
    /// `wakeup` is invoked whenever a new [`BleEvent`] is queued (e.g. `ctx.request_repaint()`).
    pub fn start(wakeup: Arc<dyn Fn() + Send + Sync>) -> Result<Self, String> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("pascoplot-ble")
            .build()
            .map_err(|e| format!("failed to start BLE runtime: {e}"))?;

        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (evt_tx, evt_rx) = mpsc::unbounded_channel();
        let diag = Arc::new(BleDiagLogger::new());

        runtime.spawn(run_actor(cmd_rx, evt_tx, Arc::clone(&diag), wakeup));

        Ok(Self {
            cmd_tx,
            evt_rx,
            diag,
            _runtime: runtime,
        })
    }

    /// Enqueue a command for asynchronous execution.
    pub fn send(&self, cmd: BleCommand) {
        let _ = self.cmd_tx.send(cmd);
    }

    /// Non-blocking drain of all pending [`BleEvent`]s.
    pub fn drain_events(&mut self) -> Vec<BleEvent> {
        let mut out = Vec::new();
        while let Ok(evt) = self.evt_rx.try_recv() {
            out.push(evt);
        }
        out
    }

    /// Returns whether BLE diagnostic file logging is currently enabled.
    #[must_use]
    pub fn is_logging_enabled(&self) -> bool {
        self.diag.is_enabled()
    }

    /// Return the currently open BLE diagnostic log file path, if active.
    #[must_use]
    pub fn current_log_path(&self) -> Option<PathBuf> {
        self.diag.current_path()
    }

    /// Default OS directory where BLE diagnostic logs are saved.
    #[must_use]
    pub fn default_log_dir() -> Option<PathBuf> {
        BleDiagLogger::default_log_dir()
    }
}

impl Drop for BleService {
    fn drop(&mut self) {
        let _ = self.cmd_tx.send(BleCommand::Shutdown);
    }
}

/// Internal notification emitted by background watcher/sampler tasks when a device drops.
struct DeadSensorNotice {
    id: String,
    reason: String,
}

/// Snapshot of one connected BLE device passed into the concurrent recording sampler loop.
struct SampleTarget {
    id: String,
    name: String,
    measurements: Vec<String>,
    device: Arc<Mutex<DeviceHandle>>,
}

async fn run_actor(
    mut cmd_rx: mpsc::UnboundedReceiver<BleCommand>,
    evt_tx: mpsc::UnboundedSender<BleEvent>,
    diag: Arc<BleDiagLogger>,
    wakeup: Arc<dyn Fn() + Send + Sync>,
) {
    let emit = move |evt: BleEvent| {
        let _ = evt_tx.send(evt);
        wakeup();
    };

    let (dead_tx, mut dead_rx) = mpsc::unbounded_channel::<DeadSensorNotice>();
    let mut discovered: HashMap<String, DiscoveredDevice> = HashMap::new();
    let mut devices: HashMap<String, ActiveDevice> = HashMap::new();
    let mut sampler_task: Option<JoinHandle<()>> = None;

    let mut keepalive_tick = tokio::time::interval(IDLE_KEEPALIVE_INTERVAL);
    keepalive_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // Consume the immediate first tick so we wait a full interval before first keepalive.
    let _ = keepalive_tick.tick().await;

    loop {
        tokio::select! {
            maybe_cmd = cmd_rx.recv() => {
                let Some(cmd) = maybe_cmd else {
                    break;
                };
                match cmd {
                    BleCommand::SetLogging { enabled } => {
                        match diag.set_enabled(enabled) {
                            Ok(path) => {
                                emit(BleEvent::LoggingState { enabled, path });
                                if enabled && !devices.is_empty() {
                                    diag.log(
                                        "CONN",
                                        &format!(
                                            "Logging enabled while {} device(s) already connected; dumping GATT tables",
                                            devices.len()
                                        ),
                                    );
                                    for active in devices.values() {
                                        let guard = active.device.lock().await;
                                        log_device_gatt_diagnostics(guard.as_device(), &diag).await;
                                    }
                                }
                            }
                            Err(e) => {
                                emit(BleEvent::Error(format!("BLE logging error: {e}")));
                                emit(BleEvent::LoggingState { enabled: false, path: None });
                            }
                        }
                    }

                    BleCommand::Scan { filter } => {
                        debug!(?filter, "starting PASCO BLE scan");
                        diag.log("SCAN", &format!("Starting BLE scan (filter={filter:?}, duration=4s)"));
                        let t_scan = Instant::now();
                        match PascoScanner::scan(filter.as_deref(), Duration::from_secs(4)).await {
                            Ok(found) => {
                                diag.log(
                                    "SCAN",
                                    &format!(
                                        "Scan finished in {} ms: {} PASCO sensor(s) found",
                                        t_scan.elapsed().as_millis(),
                                        found.len()
                                    ),
                                );
                                let mut out = Vec::with_capacity(found.len());
                                for dev in found {
                                    let addr = dev.address.clone();
                                    let name = dev.display_name().to_string();
                                    let serial = dev.serial_id().unwrap_or("").to_string();
                                    let rssi = dev.rssi;
                                    let iface_id = dev.identity.as_ref().map(|i| i.interface_id);
                                    diag.log(
                                        "SCAN",
                                        &format!(
                                            "  found: raw={:?} name={:?} addr={} serial={} rssi={:?} interface_id={:?}",
                                            dev.raw_name, name, addr, serial, rssi, iface_id
                                        ),
                                    );
                                    discovered.insert(addr.clone(), dev);
                                    out.push(ScannedSensor {
                                        address: addr,
                                        name,
                                        serial,
                                        rssi,
                                    });
                                }
                                emit(BleEvent::ScanFinished(out));
                            }
                            Err(e) => {
                                diag.log("SCAN", &format!("Scan failed: {e}"));
                                emit(BleEvent::Error(format!("Bluetooth scan failed: {e}")));
                                emit(BleEvent::ScanFinished(Vec::new()));
                            }
                        }
                    }

                    BleCommand::Connect { address, name } => {
                        if devices.contains_key(&address) {
                            diag.log("CONN", &format!("Connect ignored: {name} ({address}) already connected"));
                            continue;
                        }
                        diag.log("CONN", &format!("Connecting to {name} ({address})..."));
                        let t_conn = Instant::now();
                        let cached = discovered.get(&address).cloned();
                        let connect_res = match cached {
                            Some(disc) => match PascoDevice::connect(&disc).await {
                                Ok(dev) => Ok(dev),
                                Err(first_err) => {
                                    // Cached BlueZ D-Bus Peripheral handles expire after disconnect
                                    // or sleep; drop the stale entry, rescan once, and retry.
                                    diag.log(
                                        "CONN",
                                        &format!(
                                            "Cached handle connect failed for {name} ({address}): {first_err}; rescanning..."
                                        ),
                                    );
                                    discovered.remove(&address);
                                    let fresh = PascoScanner::scan(None, Duration::from_secs(3))
                                        .await
                                        .ok()
                                        .and_then(|list| {
                                            let mut matched = None;
                                            for item in list {
                                                if item.address == address {
                                                    matched = Some(item.clone());
                                                }
                                                discovered.insert(item.address.clone(), item);
                                            }
                                            matched
                                        });
                                    match fresh {
                                        Some(fresh_disc) => PascoDevice::connect(&fresh_disc).await,
                                        None => Err(first_err),
                                    }
                                }
                            },
                            None => {
                                let fresh = PascoScanner::scan(None, Duration::from_secs(3))
                                    .await
                                    .ok()
                                    .and_then(|list| {
                                        let mut matched = None;
                                        for item in list {
                                            if item.address == address {
                                                matched = Some(item.clone());
                                            }
                                            discovered.insert(item.address.clone(), item);
                                        }
                                        matched
                                    });
                                match fresh {
                                    Some(fresh_disc) => PascoDevice::connect(&fresh_disc).await,
                                    None => Err(PascoError::DeviceNotFound(name.clone())),
                                }
                            }
                        };

                        match connect_res {
                            Ok(dev) => {
                                diag.log(
                                    "CONN",
                                    &format!(
                                        "Connected to {} ({}) in {} ms",
                                        dev.info().name,
                                        dev.info().address,
                                        t_conn.elapsed().as_millis()
                                    ),
                                );
                                let payload = finish_connect(
                                    dev,
                                    &mut devices,
                                    Arc::clone(&diag),
                                    dead_tx.clone(),
                                    emit.clone(),
                                )
                                .await;
                                emit(BleEvent::Connected(payload));
                            }
                            Err(e) => {
                                diag.log(
                                    "CONN",
                                    &format!(
                                        "Connect failed for {name} ({address}) after {} ms: {e}",
                                        t_conn.elapsed().as_millis()
                                    ),
                                );
                                emit(BleEvent::ConnectFailed {
                                    id: address,
                                    name,
                                    error: e.to_string(),
                                });
                            }
                        }
                    }

                    BleCommand::ConnectById { serial } => {
                        diag.log("CONN", &format!("ConnectById serial={serial:?}..."));
                        let t_conn = Instant::now();
                        match PascoDevice::connect_by_id(&serial).await {
                            Ok(dev) => {
                                diag.log(
                                    "CONN",
                                    &format!(
                                        "ConnectById succeeded: {} ({}) in {} ms",
                                        dev.info().name,
                                        dev.info().address,
                                        t_conn.elapsed().as_millis()
                                    ),
                                );
                                let payload = finish_connect(
                                    dev,
                                    &mut devices,
                                    Arc::clone(&diag),
                                    dead_tx.clone(),
                                    emit.clone(),
                                )
                                .await;
                                emit(BleEvent::Connected(payload));
                            }
                            Err(e) => {
                                diag.log(
                                    "CONN",
                                    &format!(
                                        "ConnectById failed for {serial:?} after {} ms: {e}",
                                        t_conn.elapsed().as_millis()
                                    ),
                                );
                                emit(BleEvent::ConnectFailed {
                                    id: serial.clone(),
                                    name: serial,
                                    error: e.to_string(),
                                });
                            }
                        }
                    }

                    BleCommand::Disconnect { sensor_id } => {
                        let ids: Vec<String> = match sensor_id {
                            Some(id) => vec![id],
                            None => devices.keys().cloned().collect(),
                        };
                        for id in ids {
                            if let Some(active) = devices.remove(&id) {
                                diag.log("CONN", &format!("Disconnecting {} ({id}) on request", active.name));
                                let mut guard = active.device.lock().await;
                                guard.disconnect().await;
                                emit(BleEvent::Disconnected { id });
                            }
                        }
                    }

                    BleCommand::StartRecording {
                        rate_hz,
                        active_measurements,
                    } => {
                        if let Some(h) = sampler_task.take() {
                            h.abort();
                        }
                        if devices.is_empty() {
                            diag.log("REC", "StartRecording ignored: no connected BLE devices");
                            continue;
                        }

                        let mut snapshot: Vec<SampleTarget> = Vec::with_capacity(devices.len());
                        for d in devices.values() {
                            let chosen = active_measurements
                                .get(&d.id)
                                .map(|requested| {
                                    requested
                                        .iter()
                                        .filter(|m| d.measurements.contains(m))
                                        .cloned()
                                        .collect::<Vec<String>>()
                                })
                                .filter(|v| !v.is_empty())
                                .unwrap_or_else(|| d.measurements.clone());
                            diag.log(
                                "REC",
                                &format!(
                                    "Recording sensor {} ({}) at target {} Hz; polling {:?} (of {:?})",
                                    d.name, d.id, rate_hz, chosen, d.measurements
                                ),
                            );
                            snapshot.push(SampleTarget {
                                id: d.id.clone(),
                                name: d.name.clone(),
                                measurements: chosen,
                                device: Arc::clone(&d.device),
                            });
                        }

                        let interval =
                            Duration::from_secs_f64(1.0 / f64::from(rate_hz.clamp(1, 100)));
                        let emit_clone = emit.clone();
                        let diag_clone = Arc::clone(&diag);
                        let dead_tx_clone = dead_tx.clone();

                        sampler_task = Some(tokio::spawn(async move {
                            run_sampler_loop(
                                snapshot,
                                rate_hz,
                                interval,
                                emit_clone,
                                diag_clone,
                                dead_tx_clone,
                            )
                            .await;
                        }));
                    }

                    BleCommand::StopRecording => {
                        if let Some(h) = sampler_task.take() {
                            h.abort();
                            diag.log("REC", "Stopped BLE recording");
                        }
                    }

                    BleCommand::CodeNode { sensor_id, action } => {
                        if let Some(active) = devices.get(&sensor_id) {
                            let dev_arc = Arc::clone(&active.device);
                            let emit_clone = emit.clone();
                            let diag_clone = Arc::clone(&diag);
                            tokio::spawn(async move {
                                let res = execute_code_node_action(dev_arc, action).await;
                                if let Err(e) = res {
                                    warn!("CodeNode command error: {e}");
                                    diag_clone.log("NODE", &format!("//code.Node error: {e}"));
                                    emit_clone(BleEvent::Error(format!(
                                        "//code.Node command failed: {e}"
                                    )));
                                }
                            });
                        }
                    }

                    BleCommand::ControlNode { sensor_id, action } => {
                        if let Some(active) = devices.get(&sensor_id) {
                            let dev_arc = Arc::clone(&active.device);
                            let emit_clone = emit.clone();
                            let diag_clone = Arc::clone(&diag);
                            tokio::spawn(async move {
                                let res = execute_control_node_action(dev_arc, action).await;
                                if let Err(e) = res {
                                    warn!("ControlNode command error: {e}");
                                    diag_clone.log("NODE", &format!("//control.Node error: {e}"));
                                    emit_clone(BleEvent::Error(format!(
                                        "//control.Node command failed: {e}"
                                    )));
                                }
                            });
                        }
                    }

                    BleCommand::Shutdown => {
                        if let Some(h) = sampler_task.take() {
                            h.abort();
                        }
                        diag.log("CONN", "Shutting down BLE actor");
                        for (_, active) in devices.drain() {
                            let mut guard = active.device.lock().await;
                            guard.disconnect().await;
                        }
                        break;
                    }
                }
            }

            Some(notice) = dead_rx.recv() => {
                if let Some(active) = devices.remove(&notice.id) {
                    diag.log(
                        "CONN",
                        &format!("Removing disconnected sensor {} ({}): {}", active.name, active.id, notice.reason),
                    );
                    emit(BleEvent::Disconnected { id: notice.id });
                    emit(BleEvent::Error(format!(
                        "{} disconnected: {}",
                        active.name, notice.reason
                    )));
                }
            }

            _ = keepalive_tick.tick() => {
                if sampler_task.is_some() || devices.is_empty() {
                    continue;
                }
                let mut dropped: Vec<(String, String, String)> = Vec::new();
                for active in devices.values_mut() {
                    let t_ka = Instant::now();
                    let guard = active.device.lock().await;
                    let dev = guard.as_device();
                    if !dev.is_connected().await {
                        diag.log(
                            "KEEPALIVE",
                            &format!("{} ({}): transport reports disconnected", active.name, active.id),
                        );
                        dropped.push((
                            active.id.clone(),
                            active.name.clone(),
                            "BLE link dropped while idle".into(),
                        ));
                        continue;
                    }
                    match dev.keepalive().await {
                        Ok(()) => {
                            active.keepalive_failures = 0;
                            diag.log(
                                "KEEPALIVE",
                                &format!(
                                    "{} ({}): ok ({} ms)",
                                    active.name,
                                    active.id,
                                    t_ka.elapsed().as_millis()
                                ),
                            );
                        }
                        Err(e) => {
                            active.keepalive_failures = active.keepalive_failures.saturating_add(1);
                            let still_conn = dev.is_connected().await;
                            diag.log(
                                "KEEPALIVE",
                                &format!(
                                    "{} ({}): failed #{} ({} ms, connected={still_conn}): {e}",
                                    active.name,
                                    active.id,
                                    active.keepalive_failures,
                                    t_ka.elapsed().as_millis()
                                ),
                            );
                            if !still_conn
                                || matches!(e, PascoError::NotConnected)
                                || active.keepalive_failures >= 3
                            {
                                dropped.push((
                                    active.id.clone(),
                                    active.name.clone(),
                                    format!("idle keepalive failed ({e})"),
                                ));
                            }
                        }
                    }
                }
                for (id, name, reason) in dropped {
                    if let Some(active) = devices.remove(&id) {
                        let mut guard = active.device.lock().await;
                        guard.disconnect().await;
                    }
                    emit(BleEvent::Disconnected { id });
                    emit(BleEvent::Error(format!("{name} disconnected: {reason}")));
                }
            }
        }
    }
}

struct SensorSampleStats {
    id: String,
    name: String,
    ok_reads: u64,
    err_reads: u64,
    consecutive_errors: u32,
    reported_streak_error: bool,
    dead: bool,
    min_ms: f64,
    max_ms: f64,
    sum_ms: f64,
}

impl SensorSampleStats {
    fn new(id: String, name: String) -> Self {
        Self {
            id,
            name,
            ok_reads: 0,
            err_reads: 0,
            consecutive_errors: 0,
            reported_streak_error: false,
            dead: false,
            min_ms: f64::INFINITY,
            max_ms: 0.0,
            sum_ms: 0.0,
        }
    }

    fn record_ok(&mut self, ms: f64) {
        self.ok_reads += 1;
        self.consecutive_errors = 0;
        self.reported_streak_error = false;
        self.min_ms = self.min_ms.min(ms);
        self.max_ms = self.max_ms.max(ms);
        self.sum_ms += ms;
    }

    fn reset_window(&mut self) {
        self.ok_reads = 0;
        self.err_reads = 0;
        self.min_ms = f64::INFINITY;
        self.max_ms = 0.0;
        self.sum_ms = 0.0;
    }
}

async fn run_sampler_loop(
    snapshot: Vec<SampleTarget>,
    rate_hz: u32,
    interval: Duration,
    emit: impl Fn(BleEvent) + Clone + Send + 'static,
    diag: Arc<BleDiagLogger>,
    dead_tx: mpsc::UnboundedSender<DeadSensorNotice>,
) {
    let t0 = Instant::now();
    let mut next_tick = tokio::time::Instant::now();
    let mut stats: Vec<SensorSampleStats> = snapshot
        .iter()
        .map(|target| SensorSampleStats::new(target.id.clone(), target.name.clone()))
        .collect();
    let mut window_start = Instant::now();
    let mut window_batches: u64 = 0;

    loop {
        if stats.iter().all(|s| s.dead) {
            diag.log("REC", "All BLE sensors disconnected; stopping sampler loop");
            break;
        }

        let elapsed_s = t0.elapsed().as_secs_f64();
        let mut handles = Vec::with_capacity(snapshot.len());
        for (idx, target) in snapshot.iter().enumerate() {
            if stats[idx].dead {
                continue;
            }
            let id = target.id.clone();
            let meas = target.measurements.clone();
            let dev_arc = Arc::clone(&target.device);
            handles.push(tokio::spawn(async move {
                let refs: Vec<&str> = meas.iter().map(String::as_str).collect();
                let t_read = Instant::now();
                let mut guard = dev_arc.lock().await;
                let res = guard.as_device_mut().read_data_list(&refs).await;
                let still_connected = if res.is_err() {
                    guard.as_device().is_connected().await
                } else {
                    true
                };
                (
                    idx,
                    id,
                    res,
                    still_connected,
                    t_read.elapsed().as_secs_f64() * 1000.0,
                )
            }));
        }

        let mut values = HashMap::new();
        for h in handles {
            let Ok((idx, id, res, still_connected, ms)) = h.await else {
                continue;
            };
            let st = &mut stats[idx];
            match res {
                Ok(map) => {
                    st.record_ok(ms);
                    for (k, v) in map {
                        values.insert(format!("{id}:{k}"), v);
                    }
                }
                Err(err) => {
                    st.err_reads += 1;
                    st.consecutive_errors = st.consecutive_errors.saturating_add(1);
                    diag.log(
                        "SAMPLE",
                        &format!(
                            "{} ({id}): read error #{} ({ms:.1} ms, connected={still_connected}): {err}",
                            st.name, st.consecutive_errors
                        ),
                    );
                    let fatal_disconnect = matches!(err, PascoError::NotConnected)
                        || (!still_connected && st.consecutive_errors >= 2);
                    if fatal_disconnect {
                        st.dead = true;
                        let _ = dead_tx.send(DeadSensorNotice {
                            id: st.id.clone(),
                            reason: format!("lost connection during recording ({err})"),
                        });
                    } else if st.consecutive_errors >= 3 && !st.reported_streak_error {
                        st.reported_streak_error = true;
                        emit(BleEvent::Error(format!(
                            "{} stopped responding ({err}) — check sensor power or reconnect",
                            st.name
                        )));
                    }
                }
            }
        }

        if !values.is_empty() {
            window_batches += 1;
            emit(BleEvent::SampleBatch { elapsed_s, values });
        }

        let win_secs = window_start.elapsed().as_secs_f64();
        if win_secs >= 1.0 {
            if diag.is_enabled() {
                let actual_hz = (window_batches as f64) / win_secs;
                let mut per_sensor = Vec::with_capacity(stats.len());
                for st in &mut stats {
                    let avg_ms = if st.ok_reads > 0 {
                        st.sum_ms / (st.ok_reads as f64)
                    } else {
                        0.0
                    };
                    let min_ms = if st.ok_reads > 0 { st.min_ms } else { 0.0 };
                    per_sensor.push(format!(
                        "{}: ok={} err={} lat={min_ms:.1}/{avg_ms:.1}/{:.1}ms",
                        st.name, st.ok_reads, st.err_reads, st.max_ms
                    ));
                    st.reset_window();
                }
                diag.log(
                    "RATE",
                    &format!(
                        "target={rate_hz}Hz actual={actual_hz:.1}Hz ({window_batches} batches/{win_secs:.2}s) | {}",
                        per_sensor.join(" ; ")
                    ),
                );
            } else {
                for st in &mut stats {
                    st.reset_window();
                }
            }
            window_start = Instant::now();
            window_batches = 0;
        }

        next_tick += interval;
        let now = tokio::time::Instant::now();
        if next_tick > now {
            tokio::time::sleep_until(next_tick).await;
        } else {
            next_tick = now;
        }
    }
}

async fn finish_connect(
    dev: PascoDevice,
    devices: &mut HashMap<String, ActiveDevice>,
    diag: Arc<BleDiagLogger>,
    dead_tx: mpsc::UnboundedSender<DeadSensorNotice>,
    emit: impl Fn(BleEvent) + Clone + Send + 'static,
) -> ConnectedSensor {
    let info = dev.info().clone();
    if diag.is_enabled() {
        log_device_gatt_diagnostics(&dev, &diag).await;
    }

    let battery_level = dev.battery_level().await.ok().flatten();
    diag.log(
        "BATTERY",
        &format!(
            "{} ({}): GATT 0x2A19 battery_level() -> {:?} (also listening for 0x85 PASCO broadcasts)",
            info.name, info.address, battery_level
        ),
    );

    let node_kind = match info.interface_id {
        1056 => NodeKind::CodeNode,
        1057 => NodeKind::ControlNode,
        _ => NodeKind::Standard,
    };
    let meas_infos = dev.measurement_infos();
    let meas_names: Vec<String> = meas_infos.iter().map(|m| m.name.clone()).collect();
    let measurements: Vec<MeasurementSpec> = meas_infos
        .into_iter()
        .map(|m| MeasurementSpec::new(m.name, prettify_unit(&m.unit)))
        .collect();

    let id = info.address.clone();
    let notif_task = match dev.subscribe_raw_notifications() {
        Ok(rx) => Some(spawn_notification_watcher(
            id.clone(),
            info.name.clone(),
            rx,
            diag,
            dead_tx,
            emit,
        )),
        Err(_) => None,
    };

    let handle = match node_kind {
        NodeKind::CodeNode => DeviceHandle::Code(CodeNode::from_device(dev)),
        NodeKind::ControlNode => DeviceHandle::Control(ControlNode::from_device(dev)),
        NodeKind::Standard => DeviceHandle::Standard(dev),
    };

    devices.insert(
        id.clone(),
        ActiveDevice {
            id: id.clone(),
            name: info.name.clone(),
            measurements: meas_names,
            device: Arc::new(Mutex::new(handle)),
            notif_task,
            keepalive_failures: 0,
        },
    );

    ConnectedSensor {
        id,
        address: info.address,
        name: info.name,
        serial: info.serial_id,
        node_kind,
        battery_level,
        measurements,
    }
}

/// Dump complete GATT services/characteristics, Device Information strings, and safe read-only
/// non-PASCO characteristics to the diagnostic log for hardware debugging.
async fn log_device_gatt_diagnostics(dev: &PascoDevice, diag: &BleDiagLogger) {
    let info = dev.info();
    diag.log(
        "GATT",
        &format!(
            "=== Device: name={:?} type={:?} serial={:?} addr={} interface_id={} ===",
            info.name, info.device_type, info.serial_id, info.address, info.interface_id
        ),
    );

    for ch in dev.channel_info() {
        diag.log(
            "GATT",
            &format!(
                "  channel {}: sensor_id={} name={:?} data_size={} measurements={:?}",
                ch.channel_id, ch.sensor_id, ch.sensor_name, ch.total_data_size, ch.measurements
            ),
        );
    }

    let chars = dev.gatt_characteristics();
    diag.log(
        "GATT",
        &format!("  discovered {} GATT characteristic(s):", chars.len()),
    );

    let mut found_battery_char = false;
    for ch in &chars {
        let uuid_str = ch.uuid.to_string();
        let svc_str = ch.service_uuid.to_string();
        let is_battery = ch.uuid == BATTERY_LEVEL_UUID;
        if is_battery {
            found_battery_char = true;
        }
        diag.log(
            "GATT",
            &format!(
                "    svc={} char={} props=[{}]{}",
                svc_str,
                uuid_str,
                ch.properties.join(","),
                if is_battery {
                    "  <-- BATTERY 0x2A19"
                } else {
                    ""
                }
            ),
        );

        // Safely read standard Device Information (0x180A), Battery Service (0x180F), Service 0
        // static info (`4a5c0000-0001`), or any non-PASCO readable characteristic.
        let is_pasco_char = uuid_str.starts_with("4a5c");
        let is_pasco_svc0_info = uuid_str == "4a5c0000-0001-0000-0000-5c1e741f1c00";
        let is_readable = ch.properties.iter().any(|p| p == "READ");
        if is_readable && (!is_pasco_char || is_battery || is_pasco_svc0_info) {
            match dev.read_gatt_characteristic(ch.uuid).await {
                Ok(bytes) => {
                    let preview = printable_utf8_preview(&bytes)
                        .map(|s| format!(" ascii={s:?}"))
                        .unwrap_or_default();
                    diag.log(
                        "GATT",
                        &format!(
                            "      read({}) -> {} byte(s): [{}]{preview}",
                            uuid_str,
                            bytes.len(),
                            format_hex(&bytes)
                        ),
                    );
                }
                Err(e) => {
                    diag.log("GATT", &format!("      read({uuid_str}) -> ERROR: {e}"));
                }
            }
        }
    }

    if !found_battery_char {
        diag.log(
            "BATTERY",
            "  Standard GATT Battery Level characteristic 0x2A19 NOT present on this sensor",
        );
    }
}

/// Watch a device's raw notification stream to:
/// 1. Decode PASCO's unsolicited `0x85` battery telemetry broadcasts and emit live updates.
/// 2. Detect unexpected BLE disconnects immediately when the notification stream closes.
/// 3. Log unsolicited/non-standard notifications (excluding routine `0xC0 .. 0x05` one-shot reads)
///    when diagnostic logging is enabled.
fn spawn_notification_watcher(
    id: String,
    name: String,
    mut rx: broadcast::Receiver<pascorust::BleNotification>,
    diag: Arc<BleDiagLogger>,
    dead_tx: mpsc::UnboundedSender<DeadSensorNotice>,
    emit: impl Fn(BleEvent) + Clone + Send + 'static,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut logged_packets: u64 = 0;
        let mut last_battery: Option<(u8, u16)> = None;
        loop {
            match rx.recv().await {
                Ok(notif) => {
                    // Always decode PASCO proprietary battery broadcasts (`0x85` on service 0)
                    // even when diagnostic logging is turned off.
                    if let NotificationPacket::BatteryStatus {
                        voltage_mv,
                        percent,
                        flags,
                    } = parse_notification(notif.service_id, &notif.data)
                    {
                        emit(BleEvent::BatteryLevel {
                            id: id.clone(),
                            percent,
                        });
                        if last_battery != Some((percent, voltage_mv)) {
                            last_battery = Some((percent, voltage_mv));
                            diag.log(
                                "BATTERY",
                                &format!(
                                    "{name} ({id}): {percent}% ({voltage_mv} mV, flags=0x{flags:04X})"
                                ),
                            );
                        }
                        continue;
                    }

                    if !diag.is_enabled() {
                        continue;
                    }
                    // Skip routine one-shot read replies (`[0xC0, status, 0x05, ...]`), which on
                    // some sensors (e.g. Force Accel) arrive on service 0.
                    let is_oneshot_reply =
                        notif.data.len() >= 3 && notif.data[0] == 0xC0 && notif.data[2] == 0x05;
                    if is_oneshot_reply {
                        continue;
                    }

                    let first_byte = notif.data.first().copied();
                    let interesting = match notif.service_id {
                        None => true,
                        Some(0) => true,
                        Some(_) => first_byte != Some(0xC0),
                    };
                    if interesting && logged_packets < 250 {
                        logged_packets += 1;
                        let preview = printable_utf8_preview(&notif.data)
                            .map(|s| format!(" ascii={s:?}"))
                            .unwrap_or_default();
                        diag.log(
                            "NOTIFY",
                            &format!(
                                "{name} svc={:?} char={} len={} [{}]{preview}",
                                notif.service_id,
                                notif.characteristic_uuid,
                                notif.data.len(),
                                format_hex(&notif.data)
                            ),
                        );
                    }
                }
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    diag.log(
                        "NOTIFY",
                        &format!("{name}: notification watcher lagged ({skipped} packets skipped)"),
                    );
                }
                Err(broadcast::error::RecvError::Closed) => {
                    diag.log(
                        "CONN",
                        &format!("{name} ({id}): BLE notification stream closed"),
                    );
                    let _ = dead_tx.send(DeadSensorNotice {
                        id,
                        reason: "BLE connection closed by sensor or adapter".into(),
                    });
                    break;
                }
            }
        }
    })
}

async fn execute_code_node_action(
    dev_arc: Arc<Mutex<DeviceHandle>>,
    action: CodeNodeAction,
) -> pascorust::Result<()> {
    let guard = dev_arc.lock().await;
    let DeviceHandle::Code(node) = &*guard else {
        return Ok(());
    };
    match action {
        CodeNodeAction::SetMatrix { matrix, intensity } => node.set_matrix(matrix, intensity).await,
        CodeNodeAction::ShowIcon { icon, intensity } => node.show_icon(icon, intensity).await,
        CodeNodeAction::SetRgb { r, g, b } => node.set_rgb_led(r, g, b).await,
        CodeNodeAction::SetSound { frequency_hz } => node.set_sound_frequency(frequency_hz).await,
        CodeNodeAction::ScrollText { text, intensity } => {
            node.scroll_text_in_array(&text, intensity, Duration::from_millis(120))
                .await
        }
        CodeNodeAction::Reset => node.reset().await,
    }
}

async fn execute_control_node_action(
    dev_arc: Arc<Mutex<DeviceHandle>>,
    action: ControlNodeAction,
) -> pascorust::Result<()> {
    let guard = dev_arc.lock().await;
    let DeviceHandle::Control(ctrl) = &*guard else {
        return Ok(());
    };
    match action {
        ControlNodeAction::RotateSteppers {
            speed_a,
            accel_a,
            speed_b,
            accel_b,
        } => {
            ctrl.rotate_steppers_continuously(speed_a, accel_a, speed_b, accel_b)
                .await
        }
        ControlNodeAction::StopSteppers { accel } => ctrl.stop_steppers(accel, accel).await,
        ControlNodeAction::SetServo { port, command } => ctrl.set_servo(port, command).await,
        ControlNodeAction::SetPowerOut {
            port,
            channel,
            mode,
        } => ctrl.set_power_out(port, channel, mode).await,
        ControlNodeAction::SetGreenhouse {
            port,
            red_percent,
            blue_percent,
        } => {
            ctrl.set_greenhouse_light(port, red_percent, blue_percent)
                .await
        }
        ControlNodeAction::SetSound { frequency_hz } => {
            ctrl.set_sound_frequency(frequency_hz).await
        }
        ControlNodeAction::Reset => ctrl.reset().await,
    }
}

fn prettify_unit(raw: &str) -> String {
    match raw {
        "DegC" => "°C".into(),
        "DegF" => "°F".into(),
        "mps" => "m/s".into(),
        "ms2" => "m/s²".into(),
        "radps" => "rad/s".into(),
        "radps2" => "rad/s²".into(),
        "degps" => "°/s".into(),
        "degps2" => "°/s²".into(),
        "deg" | "Deg" => "°".into(),
        "uT" => "µT".into(),
        "percent" => "%".into(),
        "Unitless" => String::new(),
        other => other.to_string(),
    }
}
