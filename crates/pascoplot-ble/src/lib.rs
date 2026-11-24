//! Async BLE worker service bridging [`pascorust`] directly into `pascoplot-app`.
//!
//! Runs on a dedicated background `tokio` multi-threaded runtime so BLE scanning, connecting,
//! concurrent multi-sensor sampling (up to 100 Hz), and `//code.Node` / `//control.Node` actuator
//! commands never block the `egui` UI thread.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use pascoplot_core::{MeasurementSpec, NodeKind};
use pascorust::{
    CodeNode, ControlNode, ControlPort, DiscoveredDevice, Icon, LedMatrix, PascoDevice,
    PascoScanner, PowerOutChannel, PowerOutMode, ServoCommand, ServoPort,
};
use tokio::sync::{Mutex, mpsc};
use tokio::task::JoinHandle;
use tracing::{debug, warn};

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
    },
    /// Stop active BLE sampling.
    StopRecording,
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
    /// Sensor disconnected.
    Disconnected {
        /// Sensor ID.
        id: String,
    },
    /// One synchronized multi-sensor sample batch.
    SampleBatch {
        /// Elapsed time in seconds since recording started.
        elapsed_s: f64,
        /// `"<sensor_id>:<measurement>" -> value`.
        values: HashMap<String, f64>,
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
    measurements: Vec<String>,
    device: Arc<Mutex<DeviceHandle>>,
}

/// Handle owned by the UI to communicate with the background `pascorust` BLE actor.
pub struct BleService {
    cmd_tx: mpsc::UnboundedSender<BleCommand>,
    evt_rx: mpsc::UnboundedReceiver<BleEvent>,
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

        runtime.spawn(run_actor(cmd_rx, evt_tx, wakeup));

        Ok(Self {
            cmd_tx,
            evt_rx,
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
}

impl Drop for BleService {
    fn drop(&mut self) {
        let _ = self.cmd_tx.send(BleCommand::Shutdown);
    }
}

async fn run_actor(
    mut cmd_rx: mpsc::UnboundedReceiver<BleCommand>,
    evt_tx: mpsc::UnboundedSender<BleEvent>,
    wakeup: Arc<dyn Fn() + Send + Sync>,
) {
    let emit = move |evt: BleEvent| {
        let _ = evt_tx.send(evt);
        wakeup();
    };

    let mut discovered: HashMap<String, DiscoveredDevice> = HashMap::new();
    let mut devices: HashMap<String, ActiveDevice> = HashMap::new();
    let mut sampler_task: Option<JoinHandle<()>> = None;

    while let Some(cmd) = cmd_rx.recv().await {
        match cmd {
            BleCommand::Scan { filter } => {
                debug!(?filter, "starting PASCO BLE scan");
                match PascoScanner::scan(filter.as_deref(), Duration::from_secs(4)).await {
                    Ok(found) => {
                        let mut out = Vec::with_capacity(found.len());
                        for dev in found {
                            let addr = dev.address.clone();
                            let name = dev.display_name().to_string();
                            let serial = dev.serial_id().unwrap_or("").to_string();
                            let rssi = dev.rssi;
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
                        emit(BleEvent::Error(format!("Bluetooth scan failed: {e}")));
                        emit(BleEvent::ScanFinished(Vec::new()));
                    }
                }
            }

            BleCommand::Connect { address, name } => {
                if devices.contains_key(&address) {
                    continue;
                }
                let target = match discovered.get(&address).cloned() {
                    Some(d) => Some(d),
                    None => PascoScanner::scan(None, Duration::from_secs(3))
                        .await
                        .ok()
                        .and_then(|list| list.into_iter().find(|d| d.address == address)),
                };
                match target {
                    Some(disc) => match PascoDevice::connect(&disc).await {
                        Ok(dev) => {
                            let payload = finish_connect(dev, &mut devices).await;
                            emit(BleEvent::Connected(payload));
                        }
                        Err(e) => emit(BleEvent::ConnectFailed {
                            id: address,
                            name,
                            error: e.to_string(),
                        }),
                    },
                    None => emit(BleEvent::ConnectFailed {
                        id: address.clone(),
                        name: name.clone(),
                        error: format!("Sensor not found: {name}"),
                    }),
                }
            }

            BleCommand::ConnectById { serial } => match PascoDevice::connect_by_id(&serial).await {
                Ok(dev) => {
                    let payload = finish_connect(dev, &mut devices).await;
                    emit(BleEvent::Connected(payload));
                }
                Err(e) => emit(BleEvent::ConnectFailed {
                    id: serial.clone(),
                    name: serial,
                    error: e.to_string(),
                }),
            },

            BleCommand::Disconnect { sensor_id } => {
                let ids: Vec<String> = match sensor_id {
                    Some(id) => vec![id],
                    None => devices.keys().cloned().collect(),
                };
                for id in ids {
                    if let Some(active) = devices.remove(&id) {
                        let mut guard = active.device.lock().await;
                        guard.disconnect().await;
                        emit(BleEvent::Disconnected { id });
                    }
                }
            }

            BleCommand::StartRecording { rate_hz } => {
                if let Some(h) = sampler_task.take() {
                    h.abort();
                }
                if devices.is_empty() {
                    continue;
                }
                let snapshot: Vec<(String, Vec<String>, Arc<Mutex<DeviceHandle>>)> = devices
                    .values()
                    .map(|d| (d.id.clone(), d.measurements.clone(), Arc::clone(&d.device)))
                    .collect();

                let interval = Duration::from_secs_f64(1.0 / f64::from(rate_hz.clamp(1, 100)));
                let emit_clone = emit.clone();

                sampler_task = Some(tokio::spawn(async move {
                    let t0 = Instant::now();
                    let mut next_tick = tokio::time::Instant::now();
                    loop {
                        let elapsed_s = t0.elapsed().as_secs_f64();
                        let mut handles = Vec::with_capacity(snapshot.len());
                        for (id, meas, dev_arc) in &snapshot {
                            let id = id.clone();
                            let meas = meas.clone();
                            let dev_arc = Arc::clone(dev_arc);
                            handles.push(tokio::spawn(async move {
                                let refs: Vec<&str> = meas.iter().map(String::as_str).collect();
                                let mut guard = dev_arc.lock().await;
                                let res = guard.as_device_mut().read_data_list(&refs).await;
                                (id, res)
                            }));
                        }

                        let mut values = HashMap::new();
                        for h in handles {
                            if let Ok((id, Ok(map))) = h.await {
                                for (k, v) in map {
                                    values.insert(format!("{id}:{k}"), v);
                                }
                            }
                        }

                        if !values.is_empty() {
                            emit_clone(BleEvent::SampleBatch { elapsed_s, values });
                        }

                        next_tick += interval;
                        let now = tokio::time::Instant::now();
                        if next_tick > now {
                            tokio::time::sleep_until(next_tick).await;
                        } else {
                            next_tick = now;
                        }
                    }
                }));
            }

            BleCommand::StopRecording => {
                if let Some(h) = sampler_task.take() {
                    h.abort();
                }
            }

            BleCommand::CodeNode { sensor_id, action } => {
                if let Some(active) = devices.get(&sensor_id) {
                    let dev_arc = Arc::clone(&active.device);
                    let emit_clone = emit.clone();
                    tokio::spawn(async move {
                        let res = execute_code_node_action(dev_arc, action).await;
                        if let Err(e) = res {
                            warn!("CodeNode command error: {e}");
                            emit_clone(BleEvent::Error(format!("//code.Node command failed: {e}")));
                        }
                    });
                }
            }

            BleCommand::ControlNode { sensor_id, action } => {
                if let Some(active) = devices.get(&sensor_id) {
                    let dev_arc = Arc::clone(&active.device);
                    let emit_clone = emit.clone();
                    tokio::spawn(async move {
                        let res = execute_control_node_action(dev_arc, action).await;
                        if let Err(e) = res {
                            warn!("ControlNode command error: {e}");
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
                for (_, active) in devices.drain() {
                    let mut guard = active.device.lock().await;
                    guard.disconnect().await;
                }
                break;
            }
        }
    }
}

async fn finish_connect(
    dev: PascoDevice,
    devices: &mut HashMap<String, ActiveDevice>,
) -> ConnectedSensor {
    let info = dev.info().clone();
    let battery_level = dev.battery_level().await.ok().flatten();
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

    let handle = match node_kind {
        NodeKind::CodeNode => DeviceHandle::Code(CodeNode::from_device(dev)),
        NodeKind::ControlNode => DeviceHandle::Control(ControlNode::from_device(dev)),
        NodeKind::Standard => DeviceHandle::Standard(dev),
    };

    let id = info.address.clone();
    devices.insert(
        id.clone(),
        ActiveDevice {
            id: id.clone(),
            measurements: meas_names,
            device: Arc::new(Mutex::new(handle)),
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
        "percent" => "%".into(),
        "Unitless" => String::new(),
        other => other.to_string(),
    }
}
