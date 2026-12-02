//! Main `eframe::App` controller wiring `pascoplot-core`, `pascoplot-ble`, cross-platform +
//! gated Omarchy theming, and the ArtCraft-style `egui` UI.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::Instant;

use egui::{CentralPanel, Context, Key, RichText, ScrollArea, SidePanel, TopBottomPanel};
use pascoplot_ble::{BleChannelSpec, BleCommand, BleEvent, BleService, MAX_BLE_SAMPLE_RATE_HZ};
use pascoplot_core::io::{
    export_csv, export_graph_png, export_graph_svg, import_csv, load_project, save_project,
};
use pascoplot_core::{
    InteractionMode, MAX_GRAPHS, NodeKind, SensorState, Session, SimSensorKind, TriggerEdge,
    format_quantity_label, format_quantity_name,
};

use crate::settings::{MAX_PLOT_FONT_SCALE, MIN_PLOT_FONT_SCALE, UserSettings};
use crate::theme::{AppTheme, ThemePreference, blend, contrast_fg};
use crate::ui::dialogs::{DialogState, show_dialogs};
use crate::ui::manual::{ManualState, show_manual_window};
use crate::ui::node_drawer::{NodeDrawerState, show_node_drawer};
use crate::ui::plot_canvas::PlotDragState;
use crate::ui::widgets::{
    badge_pill, card_frame, color_chip, primary_action_button, sensor_card_frame, toggle_button,
};
use crate::ui::workspace::{
    LayoutPreset, WorkspaceActions, WorkspaceBehavior, WorkspaceLayout, WorkspacePane,
    render_pane_contents,
};

#[cfg(target_os = "linux")]
use crate::theme::omarchy::OmarchyWatcher;

/// Startup configuration parsed from CLI flags.
#[derive(Debug, Default)]
pub struct StartupArgs {
    /// Optional CSV or `.pascoplot` file to load at launch.
    pub file: Option<PathBuf>,
    /// Simulated sensors to pre-attach (e.g. `["motion", "motion"]`).
    pub simulate: Vec<SimSensorKind>,
    /// Initial sample rate in Hz.
    pub rate_hz: Option<u32>,
    /// Pre-rasterized app icon shared with secondary OS windows (e.g. User Manual).
    pub window_icon: Option<Arc<egui::IconData>>,
}

/// Result delivered back to the UI thread when an async native file dialog completes.
enum FileDialogResult {
    ImportFile(PathBuf),
    SaveProject(PathBuf),
    ExportCsv(PathBuf),
    ExportGraphImage {
        graph_id: usize,
        as_png: bool,
        path: PathBuf,
    },
}

/// Sample rate presets exposed in both the sidebar and hidden-sidebar toolbar.
const SAMPLE_RATE_PRESETS: [u32; 8] = [5, 10, 20, 50, 100, 200, 250, 500];

/// Per-sensor BLE throughput caution threshold (bytes/sec).
/// Above 2.5 KB/s (e.g. 500 Hz × 6 B = 3.0 KB/s or 250 Hz × 14 B = 3.5 KB/s), slower 30 ms BLE
/// adapters run near their sustained link ceiling and long runs may eventually drop a packet.
const BLE_CAUTION_BYTES_PER_SEC: usize = 2_500;

/// Per-sensor BLE throughput high-risk threshold (bytes/sec).
/// Above 3.5 KB/s (e.g. 500 Hz × 2–3 ch = 4.0–7.0 KB/s), throughput exceeds BLE link capacity
/// and rapidly fills the sensor's internal RAM buffer.
const BLE_HIGH_RISK_BYTES_PER_SEC: usize = 3_500;

/// Two-tier BLE throughput warning level for connected real PASCO sensors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BleBandwidthRisk {
    /// Comfortable headroom on all standard BLE adapters (`<= 2.5 KB/s`).
    Normal,
    /// Near sustained BLE link ceiling on 30 ms adapters (`2.5–3.5 KB/s`).
    Caution,
    /// Exceeds typical BLE throughput (`> 3.5 KB/s`); sensor buffer likely to fill.
    High,
}

const fn classify_ble_bandwidth(max_sensor_bps: usize) -> BleBandwidthRisk {
    if max_sensor_bps > BLE_HIGH_RISK_BYTES_PER_SEC {
        BleBandwidthRisk::High
    } else if max_sensor_bps > BLE_CAUTION_BYTES_PER_SEC {
        BleBandwidthRisk::Caution
    } else {
        BleBandwidthRisk::Normal
    }
}

/// Estimated BLE bandwidth summary across currently connected real PASCO sensors.
struct BleBandwidthEstimate {
    max_sensor_bps: usize,
    active_channels: usize,
    all_periodic: bool,
    risk: BleBandwidthRisk,
}

impl BleBandwidthEstimate {
    const fn warning_text(&self) -> Option<&'static str> {
        match self.risk {
            BleBandwidthRisk::Normal => None,
            BleBandwidthRisk::Caution => {
                Some("Near BLE limit — long runs may fill buffer or drop packets on some adapters.")
            }
            BleBandwidthRisk::High => {
                Some("High BLE load — sensor buffer may fill; reduce rate or hide unused channels.")
            }
        }
    }
}

/// Top-level `pascoplot-rs` desktop application.
pub struct PascoPlotApp {
    session: Session,
    ble: Option<BleService>,
    ble_channel_specs: HashMap<String, Vec<BleChannelSpec>>,
    wakeup: Arc<dyn Fn() + Send + Sync>,
    file_tx: mpsc::Sender<FileDialogResult>,
    file_rx: mpsc::Receiver<FileDialogResult>,

    theme_pref: ThemePreference,
    settings: UserSettings,
    theme: AppTheme,
    omarchy_theme: Option<AppTheme>,
    #[cfg(target_os = "linux")]
    omarchy_watcher: Option<OmarchyWatcher>,

    dialogs: DialogState,
    manual: ManualState,
    window_icon: Option<Arc<egui::IconData>>,
    node_drawer: NodeDrawerState,
    drag_states: HashMap<usize, PlotDragState>,
    workspace: WorkspaceLayout,
    show_node_drawer: bool,
    ble_log_path: Option<PathBuf>,

    sim_clock_start: Option<Instant>,
    sim_last_tick: Option<Instant>,
    sim_time_offset: f64,
}

impl PascoPlotApp {
    /// Create the application inside `eframe`'s `CreationContext`.
    pub fn new(cc: &eframe::CreationContext<'_>, startup: StartupArgs) -> Self {
        let egui_ctx = cc.egui_ctx.clone();
        let wakeup: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            egui_ctx.request_repaint();
        });

        // Probe Omarchy live theming on Linux ONLY; zero overhead elsewhere.
        #[cfg(target_os = "linux")]
        let (omarchy_theme, omarchy_watcher) = match OmarchyWatcher::try_start(Arc::clone(&wakeup))
        {
            Some((t, w)) => (Some(t), Some(w)),
            None => (None, None),
        };
        #[cfg(not(target_os = "linux"))]
        let omarchy_theme: Option<AppTheme> = None;

        let mut settings = UserSettings::load();
        cc.egui_ctx.set_zoom_factor(settings.ui_zoom);

        let initial_theme = match settings.theme_pref {
            ThemePreference::Dark => AppTheme::built_in_dark(),
            ThemePreference::Light => AppTheme::built_in_light(),
            ThemePreference::Auto => omarchy_theme.clone().unwrap_or_else(|| {
                if cc.egui_ctx.style().visuals.dark_mode {
                    AppTheme::built_in_dark()
                } else {
                    AppTheme::built_in_light()
                }
            }),
        };
        initial_theme.apply_to_egui(&cc.egui_ctx);

        let ble = match BleService::start(Arc::clone(&wakeup)) {
            Ok(svc) => {
                if settings.ble_logging {
                    svc.send(BleCommand::SetLogging { enabled: true });
                }
                Some(svc)
            }
            Err(e) => {
                tracing::warn!("BLE runtime unavailable: {e}");
                None
            }
        };
        let (file_tx, file_rx) = mpsc::channel();

        let mut session = Session::new();
        if let Some(hz) = startup.rate_hz {
            session.sample_rate_hz = hz.clamp(1, MAX_BLE_SAMPLE_RATE_HZ);
        }
        if let Some(path) = startup.file {
            if let Some(parent) = path.parent()
                && !parent.as_os_str().is_empty()
                && parent.is_dir()
            {
                let parent_buf = parent.to_path_buf();
                if settings.last_directory.as_ref() != Some(&parent_buf) {
                    settings.last_directory = Some(parent_buf);
                    settings.save();
                }
            }
            let is_proj = path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                e.eq_ignore_ascii_case("pascoplot") || e.eq_ignore_ascii_case("json")
            });
            if is_proj {
                match load_project(&path) {
                    Ok(loaded) => session = loaded,
                    Err(e) => session.error_message = Some(e),
                }
            } else if let Err(e) = import_csv(&mut session, &path) {
                session.error_message = Some(e);
            }
        }
        for kind in startup.simulate {
            session.add_simulated_sensor(kind);
        }

        let workspace =
            WorkspaceLayout::from_json_or_session(session.workspace_layout.as_ref(), &session);

        Self {
            session,
            ble,
            ble_channel_specs: HashMap::new(),
            wakeup,
            file_tx,
            file_rx,
            theme_pref: settings.theme_pref,
            settings,
            theme: initial_theme,
            omarchy_theme,
            #[cfg(target_os = "linux")]
            omarchy_watcher,
            dialogs: DialogState::default(),
            manual: ManualState::default(),
            window_icon: startup.window_icon,
            node_drawer: NodeDrawerState::default(),
            drag_states: HashMap::new(),
            workspace,
            show_node_drawer: true,
            ble_log_path: None,
            sim_clock_start: None,
            sim_last_tick: None,
            sim_time_offset: 0.0,
        }
    }

    fn send_ble(&self, cmd: BleCommand) {
        if let Some(ble) = &self.ble {
            ble.send(cmd);
        }
    }

    fn poll_theme(&mut self, ctx: &Context) {
        #[cfg(target_os = "linux")]
        if let Some(watcher) = &self.omarchy_watcher
            && let Some(updated) = watcher.poll_latest()
        {
            self.omarchy_theme = Some(updated);
        }

        let desired = match self.theme_pref {
            ThemePreference::Dark => AppTheme::built_in_dark(),
            ThemePreference::Light => AppTheme::built_in_light(),
            ThemePreference::Auto => {
                if let Some(om) = &self.omarchy_theme {
                    om.clone()
                } else {
                    match ctx.input(|i| i.raw.system_theme) {
                        Some(egui::Theme::Light) => AppTheme::built_in_light(),
                        _ => AppTheme::built_in_dark(),
                    }
                }
            }
        };

        if desired != self.theme {
            self.theme = desired;
            self.theme.apply_to_egui(ctx);
        }
    }

    fn sync_user_settings(&mut self, ctx: &Context) {
        let mut changed = false;
        let current_zoom = ctx.zoom_factor();
        if (current_zoom - self.settings.ui_zoom).abs() > 0.005 {
            self.settings.ui_zoom = current_zoom;
            changed = true;
        }
        if self.settings.theme_pref != self.theme_pref {
            self.settings.theme_pref = self.theme_pref;
            changed = true;
        }
        if changed {
            self.settings = self.settings.clone().sanitized();
            self.settings.save();
        }
    }

    fn drain_ble_events(&mut self) {
        let events = match &mut self.ble {
            Some(ble) => ble.drain_events(),
            None => return,
        };

        for evt in events {
            match evt {
                BleEvent::ScanFinished(found) => {
                    self.session.scanning = false;
                    // Drop stale unconnected discovered BLE cards from earlier scans, while
                    // preserving any disconnected sensor that still owns recorded data.
                    let keep_ids: Vec<String> = self
                        .session
                        .sensors
                        .iter()
                        .filter(|s| {
                            s.connected
                                || s.connecting
                                || s.simulated
                                || self.session.sensor_has_recorded_data(&s.id)
                        })
                        .map(|s| s.id.clone())
                        .collect();
                    self.session.sensors.retain(|s| keep_ids.contains(&s.id));
                    if found.is_empty() {
                        self.session.status_message = "No PASCO sensors found nearby".into();
                    } else {
                        for item in found {
                            self.session.upsert_discovered_sensor(
                                item.address,
                                item.name,
                                item.serial,
                            );
                        }
                        self.session.status_message = "Scan finished".into();
                    }
                }
                BleEvent::Connected(c) => {
                    let is_node = c.node_kind != NodeKind::Standard;
                    let name = c.name.clone();
                    self.ble_channel_specs.insert(c.id.clone(), c.channels);
                    self.session.upsert_connected_sensor(SensorState {
                        id: c.id,
                        address: c.address,
                        name: c.name,
                        serial: c.serial,
                        connected: true,
                        connecting: false,
                        simulated: false,
                        sim_type: None,
                        sim_variant: 0,
                        node_kind: c.node_kind,
                        color_index: 0,
                        custom_color: None,
                        battery_level: c.battery_level,
                        pending_zero: false,
                        zero_offsets: HashMap::new(),
                        custom_formula: None,
                        measurements: c.measurements,
                    });
                    if is_node {
                        self.show_node_drawer = true;
                    }
                    self.session.status_message = format!("Connected to {name}");
                }
                BleEvent::ConnectFailed { id, name, error } => {
                    if let Some(s) = self.session.sensors.iter_mut().find(|s| s.id == id) {
                        s.connecting = false;
                    }
                    self.session.error_message =
                        Some(format!("Could not connect to {name}: {error}"));
                }
                BleEvent::Disconnected { id } => {
                    self.ble_channel_specs.remove(&id);
                    self.session.mark_sensor_disconnected(&id);
                    if self.session.connected_count() == 0 && self.session.recording {
                        self.stop_recording();
                    }
                }
                BleEvent::BatteryLevel { id, percent } => {
                    if let Some(s) = self.session.sensors.iter_mut().find(|s| s.id == id) {
                        s.battery_level = Some(percent);
                    }
                }
                BleEvent::SampleBatch { elapsed_s, values } => {
                    if self.session.recording && self.session.ingest_sample(elapsed_s, values) {
                        self.send_ble(BleCommand::StopRecording);
                        self.sim_clock_start = None;
                    }
                }
                BleEvent::LoggingState { enabled, path } => {
                    self.ble_log_path = path.clone();
                    if self.settings.ble_logging != enabled {
                        self.settings.ble_logging = enabled;
                        self.settings.save();
                    }
                    self.session.status_message = if enabled {
                        if let Some(p) = path {
                            format!(
                                "BLE logging ON ({})",
                                p.file_name().and_then(|s| s.to_str()).unwrap_or("log")
                            )
                        } else {
                            "BLE logging ON".into()
                        }
                    } else {
                        "BLE logging OFF".into()
                    };
                }
                BleEvent::RecordingStopped { status, reason } => {
                    if self.session.recording {
                        self.stop_recording();
                    }
                    self.session.status_message = status;
                    self.session.error_message = Some(reason);
                }
                BleEvent::Error(msg) => {
                    self.session.error_message = Some(msg);
                }
            }
        }
    }

    fn tick_simulation(&mut self, ctx: &Context) {
        if !self.session.recording || self.session.simulated_count() == 0 {
            return;
        }
        let rate_hz = self.session.sample_rate_hz.clamp(1, MAX_BLE_SAMPLE_RATE_HZ);
        let dt = 1.0 / f64::from(rate_hz);
        let interval = std::time::Duration::from_secs_f64(dt);
        let now = Instant::now();
        let start = *self.sim_clock_start.get_or_insert(now);
        let elapsed_now = self.sim_time_offset + now.duration_since(start).as_secs_f64();

        // Advance simulation in exact `dt` steps (capped per frame) so high rates (100-500 Hz)
        // achieve true target sample density even on 60 Hz monitors.
        let mut next_t = match self.sim_last_tick {
            None => elapsed_now,
            Some(last) => {
                let last_t = self.sim_time_offset + last.duration_since(start).as_secs_f64();
                last_t + dt
            }
        };

        let mut produced = 0usize;
        while next_t <= elapsed_now + 1e-6 && produced < 32 {
            let vals = self.session.evaluate_simulation_at(next_t);
            if self.session.ingest_sample(next_t, vals) {
                self.send_ble(BleCommand::StopRecording);
                self.sim_clock_start = None;
                self.sim_last_tick = None;
                return;
            }
            next_t += dt;
            produced += 1;
        }

        if produced > 0 {
            let last_emitted = next_t - dt;
            let dur_from_start = (last_emitted - self.sim_time_offset).max(0.0);
            self.sim_last_tick = Some(start + std::time::Duration::from_secs_f64(dur_from_start));
        }

        ctx.request_repaint_after(interval.max(std::time::Duration::from_millis(8)));
    }

    fn toggle_recording(&mut self) {
        if self.session.recording {
            self.stop_recording();
        } else if self.session.begin_recording().is_ok() {
            self.sim_time_offset = 0.0;
            self.sim_clock_start = Some(Instant::now());
            self.sim_last_tick = None;
            if self.session.real_ble_count() > 0 {
                let active_measurements = self.compute_active_ble_measurements();
                self.send_ble(BleCommand::StartRecording {
                    rate_hz: self.session.sample_rate_hz,
                    active_measurements,
                });
            }
        }
    }

    /// Determine which native measurements each connected BLE sensor needs to poll so multi-channel
    /// sensors (like Smart Cart's 4 channels or Force Accel's 3 channels) only poll channels used
    /// by open graphs, triggers, or calculated columns—even when the Data Table is open.
    fn compute_active_ble_measurements(&self) -> HashMap<String, Vec<String>> {
        let mut map = HashMap::new();

        let any_calc_plotted = self.session.graphs.iter().any(|g| {
            self.session
                .calculated_columns
                .iter()
                .any(|c| c.name == g.y_quantity || c.name == g.x_quantity)
        });
        if any_calc_plotted {
            return map;
        }

        for s in &self.session.sensors {
            if !s.connected || s.simulated {
                continue;
            }
            let mut needed: Vec<String> = Vec::new();
            let mut push_qty = |qty: &str| {
                if qty == "time" {
                    return;
                }
                if s.measurements.iter().any(|m| m.name == qty) {
                    if !needed.iter().any(|n| n == qty) {
                        needed.push(qty.to_string());
                    }
                    return;
                }
                // Derived Velocity / Acceleration requires the sensor's position/distance channel.
                if (qty == "Velocity" || qty == "Acceleration")
                    && let Some(pos_m) = s.measurements.iter().find(|m| {
                        let l = m.name.to_lowercase();
                        l.contains("position")
                            || l.contains("distance")
                            || l.contains("displacement")
                    })
                    && !needed.iter().any(|n| n == &pos_m.name)
                {
                    needed.push(pos_m.name.clone());
                }
            };

            for g in &self.session.graphs {
                if g.selected_sensor_ids.iter().any(|id| id == &s.id) {
                    push_qty(&g.y_quantity);
                }
                push_qty(&g.x_quantity);
            }

            if self.session.trigger.start_trigger_enabled {
                let trig_matches = self
                    .session
                    .trigger
                    .source_sensor_id
                    .as_deref()
                    .is_none_or(|sid| sid == s.id);
                if trig_matches {
                    push_qty(&self.session.trigger.measurement);
                }
            }
            if self.session.trigger.stop_trigger_enabled {
                let stop_matches = self
                    .session
                    .trigger
                    .stop_source_sensor_id
                    .as_deref()
                    .is_none_or(|sid| sid == s.id);
                if stop_matches {
                    push_qty(&self.session.trigger.stop_measurement);
                }
            }

            if !needed.is_empty() {
                map.insert(s.id.clone(), needed);
            }
        }
        map
    }

    /// Estimate active BLE bandwidth across connected real PASCO sensors for the current
    /// sample rate and active channels so the UI can surface a buffer-overflow warning early.
    fn estimate_ble_bandwidth(&self) -> Option<BleBandwidthEstimate> {
        let real_ids: Vec<&str> = self
            .session
            .sensors
            .iter()
            .filter(|s| s.connected && !s.simulated)
            .map(|s| s.id.as_str())
            .collect();
        if real_ids.is_empty() {
            return None;
        }

        let active_map = self.compute_active_ble_measurements();
        let rate_hz = self.session.sample_rate_hz.clamp(1, MAX_BLE_SAMPLE_RATE_HZ);
        let mut max_sensor_bps: usize = 0;
        let mut active_channels: usize = 0;
        let mut all_periodic = true;

        for id in real_ids {
            let Some(specs) = self.ble_channel_specs.get(id) else {
                continue;
            };
            let filter = active_map.get(id);
            let mut sensor_bytes = 0usize;
            for ch in specs {
                let is_active = match filter {
                    Some(req) if !req.is_empty() => {
                        ch.measurements.iter().any(|m| req.iter().any(|r| r == m))
                    }
                    _ => true,
                };
                if is_active {
                    sensor_bytes += ch.sample_bytes;
                    active_channels += 1;
                    if !ch.supports_periodic {
                        all_periodic = false;
                    }
                }
            }
            max_sensor_bps = max_sensor_bps.max(sensor_bytes * (rate_hz as usize));
        }

        let risk = classify_ble_bandwidth(max_sensor_bps);
        Some(BleBandwidthEstimate {
            max_sensor_bps,
            active_channels,
            all_periodic,
            risk,
        })
    }

    fn set_ble_logging(&mut self, enabled: bool) {
        self.settings.ble_logging = enabled;
        self.settings.save();
        if !enabled {
            self.ble_log_path = None;
        }
        self.send_ble(BleCommand::SetLogging { enabled });
    }

    fn stop_recording(&mut self) {
        self.session.stop_recording();
        self.sim_clock_start = None;
        self.sim_last_tick = None;
        self.send_ble(BleCommand::StopRecording);
    }

    fn open_trigger_dialog(&mut self) {
        // Default start/stop trigger measurement to a real available measurement if the
        // current one isn't present on any connected sensor.
        let valid_meas: Vec<String> = self
            .session
            .quantities
            .iter()
            .filter(|q| q.key != "time" && !q.is_calculated)
            .map(|q| q.key.clone())
            .collect();
        if let Some(first) = valid_meas.first() {
            if !valid_meas
                .iter()
                .any(|k| k == &self.session.trigger.measurement)
            {
                self.session.trigger.measurement = first.clone();
            }
            if !valid_meas
                .iter()
                .any(|k| k == &self.session.trigger.stop_measurement)
            {
                self.session.trigger.stop_measurement = first.clone();
            }
        }
        self.dialogs.start_delay_enabled = self
            .session
            .trigger
            .start_delay_secs
            .is_some_and(|s| s > 0.0);
        self.dialogs.start_delay_secs = self.session.trigger.start_delay_secs.unwrap_or(2.0);
        self.dialogs.auto_stop_enabled =
            self.session.trigger.auto_stop_secs.is_some_and(|s| s > 0.0);
        self.dialogs.auto_stop_secs = self.session.trigger.auto_stop_secs.unwrap_or(5.0);
        self.dialogs.show_trigger = true;
    }

    fn toggle_sidebar(&mut self) {
        self.settings.show_sidebar = !self.settings.show_sidebar;
        self.settings.save();
    }

    fn trigger_scan(&mut self) {
        if self.session.scanning {
            return;
        }
        self.session.error_message = None;
        self.session.scanning = true;
        self.session.status_message = "Scanning for PASCO BLE sensors...".into();
        self.send_ble(BleCommand::Scan { filter: None });
    }

    fn new_file_dialog(&self) -> rfd::AsyncFileDialog {
        let dialog = rfd::AsyncFileDialog::new();
        if let Some(dir) = &self.settings.last_directory
            && dir.is_dir()
        {
            dialog.set_directory(dir)
        } else {
            dialog
        }
    }

    fn remember_directory(&mut self, path: &std::path::Path) {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
            && parent.is_dir()
        {
            let parent_buf = parent.to_path_buf();
            if self.settings.last_directory.as_ref() != Some(&parent_buf) {
                self.settings.last_directory = Some(parent_buf);
                self.settings.save();
            }
        }
    }

    fn drain_file_dialogs(&mut self) {
        while let Ok(res) = self.file_rx.try_recv() {
            match res {
                FileDialogResult::ExportCsv(path) => {
                    self.remember_directory(&path);
                    match export_csv(&self.session, &path) {
                        Ok(()) => {
                            self.session.dirty = false;
                            self.session.status_message = format!(
                                "Exported {}",
                                path.file_name().and_then(|s| s.to_str()).unwrap_or("CSV")
                            );
                        }
                        Err(e) => self.session.error_message = Some(e),
                    }
                }
                FileDialogResult::ImportFile(path) => {
                    self.remember_directory(&path);
                    let is_proj = path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                        e.eq_ignore_ascii_case("pascoplot") || e.eq_ignore_ascii_case("json")
                    });
                    if is_proj {
                        match load_project(&path) {
                            Ok(loaded) => {
                                self.session = loaded;
                                self.workspace = WorkspaceLayout::from_json_or_session(
                                    self.session.workspace_layout.as_ref(),
                                    &self.session,
                                );
                            }
                            Err(e) => self.session.error_message = Some(e),
                        }
                    } else if let Err(e) = import_csv(&mut self.session, &path) {
                        self.session.error_message = Some(e);
                    } else {
                        self.workspace.sync_with_session(&self.session);
                    }
                }
                FileDialogResult::SaveProject(path) => {
                    self.remember_directory(&path);
                    self.session.workspace_layout = self.workspace.to_json();
                    match save_project(&self.session, &path) {
                        Ok(()) => {
                            self.session.dirty = false;
                            self.session.status_message = format!(
                                "Saved {}",
                                path.file_name()
                                    .and_then(|s| s.to_str())
                                    .unwrap_or("session")
                            );
                        }
                        Err(e) => self.session.error_message = Some(e),
                    }
                }
                FileDialogResult::ExportGraphImage {
                    graph_id,
                    as_png,
                    path,
                } => {
                    self.remember_directory(&path);
                    let ext = if as_png { "png" } else { "svg" };
                    let style = self.theme.to_export_style(self.settings.plot_font_scale);
                    let out = if as_png {
                        export_graph_png(&self.session, graph_id, &path, 1280, 720, &style)
                    } else {
                        export_graph_svg(&self.session, graph_id, &path, 1280, 720, &style)
                    };
                    match out {
                        Ok(()) => {
                            self.session.status_message = format!(
                                "Exported {}",
                                path.file_name().and_then(|s| s.to_str()).unwrap_or(ext)
                            );
                        }
                        Err(e) => self.session.error_message = Some(e),
                    }
                }
            }
        }
    }

    fn export_csv_dialog(&mut self) {
        if !self.session.has_data() {
            self.session.error_message = Some("There is no recorded data to export yet.".into());
            return;
        }
        let tx = self.file_tx.clone();
        let wakeup = Arc::clone(&self.wakeup);
        let dialog = self
            .new_file_dialog()
            .set_title("Export CSV")
            .set_file_name("pascoplot_run.csv")
            .add_filter("CSV", &["csv"]);
        tokio::spawn(async move {
            if let Some(handle) = dialog.save_file().await {
                let _ = tx.send(FileDialogResult::ExportCsv(handle.path().to_path_buf()));
                wakeup();
            }
        });
    }

    fn import_file_dialog(&mut self) {
        let tx = self.file_tx.clone();
        let wakeup = Arc::clone(&self.wakeup);
        let dialog = self
            .new_file_dialog()
            .set_title("Open CSV or PascoPlot Session")
            .add_filter("PascoPlot / CSV", &["pascoplot", "csv", "json"]);
        tokio::spawn(async move {
            if let Some(handle) = dialog.pick_file().await {
                let _ = tx.send(FileDialogResult::ImportFile(handle.path().to_path_buf()));
                wakeup();
            }
        });
    }

    fn save_project_dialog(&mut self) {
        let tx = self.file_tx.clone();
        let wakeup = Arc::clone(&self.wakeup);
        let dialog = self
            .new_file_dialog()
            .set_title("Save PascoPlot Session")
            .set_file_name("experiment.pascoplot")
            .add_filter("PascoPlot Session", &["pascoplot"]);
        tokio::spawn(async move {
            if let Some(handle) = dialog.save_file().await {
                let _ = tx.send(FileDialogResult::SaveProject(handle.path().to_path_buf()));
                wakeup();
            }
        });
    }

    fn export_graph_image(&mut self, graph_id: usize, as_png: bool) {
        let (ext, title) = if as_png {
            ("png", "Export Graph as PNG")
        } else {
            ("svg", "Export Graph as SVG")
        };
        let tx = self.file_tx.clone();
        let wakeup = Arc::clone(&self.wakeup);
        let dialog = self
            .new_file_dialog()
            .set_title(title)
            .set_file_name(format!("graph_{graph_id}.{ext}"))
            .add_filter(ext.to_uppercase(), &[ext]);
        tokio::spawn(async move {
            if let Some(handle) = dialog.save_file().await {
                let _ = tx.send(FileDialogResult::ExportGraphImage {
                    graph_id,
                    as_png,
                    path: handle.path().to_path_buf(),
                });
                wakeup();
            }
        });
    }

    fn handle_shortcuts(&mut self, ctx: &Context) {
        if ctx.input(|i| {
            i.key_pressed(Key::F1) && !i.modifiers.ctrl && !i.modifiers.command && !i.modifiers.alt
        }) {
            self.manual.toggle();
            return;
        }
        if self.dialogs.any_open() || ctx.wants_keyboard_input() {
            return;
        }
        ctx.input(|i| {
            let no_mods = !i.modifiers.ctrl && !i.modifiers.command && !i.modifiers.alt;
            if i.key_pressed(Key::Space) && no_mods {
                self.toggle_recording();
            } else if i.key_pressed(Key::S) && no_mods {
                self.trigger_scan();
            } else if i.key_pressed(Key::I) && no_mods {
                self.dialogs.show_by_id = true;
            } else if i.key_pressed(Key::M) && no_mods {
                self.dialogs.show_sim = true;
                self.dialogs.sim_just_opened = true;
            } else if i.key_pressed(Key::Y) && no_mods {
                self.dialogs.show_custom_func = true;
                if self.dialogs.custom_formula.is_empty() {
                    self.dialogs.custom_formula = "0.2 + 2.4x - 0.4x^2".into();
                    self.dialogs.custom_qty = "Distance".into();
                    self.dialogs.custom_unit = "m".into();
                }
            } else if i.key_pressed(Key::K) && no_mods {
                self.dialogs.show_calc_col = true;
            } else if i.key_pressed(Key::T) && no_mods {
                self.workspace.toggle_data_table();
            } else if i.key_pressed(Key::B)
                && (no_mods || ((i.modifiers.ctrl || i.modifiers.command) && !i.modifiers.alt))
            {
                self.toggle_sidebar();
            } else if i.key_pressed(Key::G) && no_mods && self.session.graphs.len() < MAX_GRAPHS {
                if let Some(gid) = self.session.add_graph() {
                    self.workspace.add_pane(WorkspacePane::Graph(gid));
                    self.workspace.maximized = None;
                }
            } else if i.key_pressed(Key::Escape) && self.workspace.maximized.is_some() {
                self.workspace.maximized = None;
            } else if i.key_pressed(Key::P) && no_mods {
                self.session.interaction_mode = InteractionMode::Pan;
            } else if i.key_pressed(Key::R) && no_mods {
                self.session.interaction_mode = InteractionMode::Range;
            } else if i.key_pressed(Key::Num0) && no_mods {
                self.session.reset_all_views();
            } else if i.key_pressed(Key::F) && no_mods && self.session.simulated_count() > 0 {
                self.session.fast_forward_simulation(5.0);
            } else if i.key_pressed(Key::C) && no_mods {
                self.session.clear_active_run();
            } else if i.key_pressed(Key::E) && no_mods {
                self.export_csv_dialog();
            } else if (i.key_pressed(Key::Questionmark)
                || (i.key_pressed(Key::Slash) && i.modifiers.shift))
                && no_mods
            {
                self.dialogs.show_shortcuts = !self.dialogs.show_shortcuts;
            } else if i.key_pressed(Key::Q) && no_mods {
                if self.session.dirty {
                    self.dialogs.show_quit_confirm = true;
                } else {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        });
    }
}

impl eframe::App for PascoPlotApp {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.poll_theme(ctx);
        self.sync_user_settings(ctx);
        self.drain_ble_events();
        self.drain_file_dialogs();
        self.tick_simulation(ctx);
        self.handle_shortcuts(ctx);

        let theme = self.theme.clone();

        // Bottom Status Bar
        TopBottomPanel::bottom("status_bar")
            .frame(
                egui::Frame::NONE
                    .fill(theme.sidebar)
                    .stroke(egui::Stroke::new(1.0_f32, theme.border))
                    .inner_margin(egui::Margin::symmetric(12, 6)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(&self.session.status_message)
                            .size(12.0)
                            .color(theme.muted),
                    );
                    ui.separator();
                    ui.label(
                        RichText::new(format!("{} samples", self.session.active_sample_count()))
                            .size(12.0)
                            .color(theme.muted),
                    );
                    if self.omarchy_theme.is_some() && self.theme_pref == ThemePreference::Auto {
                        ui.separator();
                        badge_pill(
                            ui,
                            "Omarchy theme",
                            theme.accent,
                            theme.accent.linear_multiply(0.16),
                            theme.corner_radius,
                        );
                    }
                    if self.settings.ble_logging {
                        ui.separator();
                        badge_pill(
                            ui,
                            "BLE Log",
                            theme.green,
                            theme.green.linear_multiply(0.16),
                            theme.corner_radius,
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("t = {:.2} s", self.session.elapsed_time()))
                                .monospace()
                                .size(12.0)
                                .color(theme.foreground),
                        );
                    });
                });
            });

        // Left Sidebar: Top actions, scrollable Sensor cards in middle, pinned Recording controls at bottom.
        // Hidden via `B` / `Ctrl+B` or the `«` button to give graphs 100% full width.
        if self.settings.show_sidebar {
            SidePanel::left("sidebar")
                .exact_width(296.0)
                .resizable(false)
                .frame(
                    egui::Frame::NONE
                        .fill(theme.sidebar)
                        .stroke(egui::Stroke::new(1.0_f32, theme.border))
                        .inner_margin(egui::Margin::same(12)),
                )
                .show(ctx, |ui| {
                    // Keep all nested panels strictly within the 296px sidebar width so long
                    // error strings or sensor names can never expand the sidebar into the workspace.
                    ui.set_max_width(ui.available_width());
                    // Pinned top controls
                    TopBottomPanel::top("sidebar_top")
                        .frame(egui::Frame::NONE)
                        .show_separator_line(false)
                        .show_inside(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("Sensors")
                                        .size(16.0)
                                        .strong()
                                        .color(theme.foreground),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui
                                            .small_button("«")
                                            .on_hover_text("Hide Sensors sidebar (B)")
                                            .clicked()
                                        {
                                            self.toggle_sidebar();
                                        }
                                        let log_btn_text = if self.settings.ble_logging {
                                            RichText::new("● Log").size(11.5).color(theme.green)
                                        } else {
                                            RichText::new("Log").size(11.5).color(theme.muted)
                                        };
                                        ui.menu_button(log_btn_text, |ui| {
                                            ui.set_min_width(270.0);
                                            ui.label(
                                                RichText::new("BLE Diagnostic Logging")
                                                    .strong()
                                                    .size(12.5)
                                                    .color(theme.foreground),
                                            );
                                            ui.label(
                                                RichText::new(
                                                    "Logs GATT services, battery probes, sample latency/Hz, keepalives & disconnects.",
                                                )
                                                .size(11.0)
                                                .color(theme.muted),
                                            );
                                            ui.add_space(6.0);
                                            let active = self.settings.ble_logging;
                                            let toggle_lbl = if active {
                                                "Logging: ON (click to stop)"
                                            } else {
                                                "Logging: OFF (click to start)"
                                            };
                                            if toggle_button(ui, &theme, toggle_lbl, active)
                                                .clicked()
                                            {
                                                self.set_ble_logging(!active);
                                            }

                                            let display_path = self.ble_log_path.clone().or_else(
                                                || {
                                                    self.ble
                                                        .as_ref()
                                                        .and_then(BleService::current_log_path)
                                                },
                                            );
                                            let folder_path = display_path
                                                .as_ref()
                                                .and_then(|p| p.parent().map(PathBuf::from))
                                                .or_else(BleService::default_log_dir);

                                            ui.add_space(6.0);
                                            if let Some(p) = &display_path {
                                                ui.label(
                                                    RichText::new("Active log file:")
                                                        .size(11.0)
                                                        .color(theme.muted),
                                                );
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(p.display().to_string())
                                                            .monospace()
                                                            .size(10.5)
                                                            .color(theme.foreground),
                                                    )
                                                    .wrap(),
                                                );
                                            } else if let Some(dir) = &folder_path {
                                                ui.label(
                                                    RichText::new(format!(
                                                        "Saved in: {}",
                                                        dir.display()
                                                    ))
                                                    .size(11.0)
                                                    .color(theme.muted),
                                                );
                                            }

                                            ui.add_space(4.0);
                                            ui.horizontal(|ui| {
                                                if let Some(p) = &display_path
                                                    && ui.small_button("Copy Path").clicked()
                                                {
                                                    ui.ctx().copy_text(p.display().to_string());
                                                    self.session.status_message =
                                                        "Copied BLE log path".into();
                                                }
                                                if let Some(dir) = &folder_path
                                                    && ui.small_button("Open Folder").clicked()
                                                {
                                                    let _ = std::fs::create_dir_all(dir);
                                                    open_folder_in_file_manager(dir);
                                                }
                                            });
                                        });
                                        let cnt = self.session.connected_count();
                                        ui.label(
                                            RichText::new(format!("{cnt} connected"))
                                                .size(12.0)
                                                .color(if cnt > 0 {
                                                    theme.green
                                                } else {
                                                    theme.muted
                                                }),
                                        );
                                    },
                                );
                            });
                        ui.add_space(6.0);

                        ui.columns(2, |cols| {
                            if cols[0]
                                .add_enabled(
                                    !self.session.scanning,
                                    egui::Button::new(if self.session.scanning {
                                        "Scanning..."
                                    } else {
                                        "Scan (S)"
                                    })
                                    .min_size(egui::vec2(cols[0].available_width(), 28.0)),
                                )
                                .clicked()
                            {
                                self.trigger_scan();
                            }
                            if cols[1]
                                .add(
                                    egui::Button::new("By ID (I)")
                                        .min_size(egui::vec2(cols[1].available_width(), 28.0)),
                                )
                                .clicked()
                            {
                                self.dialogs.show_by_id = true;
                            }
                        });
                        ui.add_space(4.0);

                        if ui
                            .add(
                                egui::Button::new("+ Simulate / Function (M)")
                                    .min_size(egui::vec2(ui.available_width(), 28.0)),
                            )
                            .clicked()
                        {
                            self.dialogs.show_sim = true;
                        }

                        // Inline error banner (wrapped strictly inside sidebar width)
                        if let Some(err) = self.session.error_message.clone() {
                            let danger = theme.danger_color();
                            ui.add_space(6.0);
                            egui::Frame::NONE
                                .fill(danger.linear_multiply(0.18))
                                .stroke(egui::Stroke::new(1.0_f32, danger))
                                .corner_radius(egui::CornerRadius::same(4))
                                .inner_margin(egui::Margin::same(8))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new("Error")
                                                .strong()
                                                .size(12.0)
                                                .color(danger),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if ui.small_button("×").clicked() {
                                                    self.session.error_message = None;
                                                }
                                            },
                                        );
                                    });
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(err)
                                                .size(12.0)
                                                .color(theme.foreground),
                                        )
                                        .wrap(),
                                    );
                                });
                        }
                        ui.add_space(8.0);
                    });

                // Pinned bottom recording & file controls (always visible!)
                TopBottomPanel::bottom("sidebar_bottom")
                    .frame(egui::Frame::NONE)
                    .show_separator_line(false)
                    .show_inside(ui, |ui| {
                        ui.add_space(6.0);
                        ui.separator();
                        ui.add_space(6.0);

                        // Sample rate selector (5 / 10 / 20 / 50 / 100 / 200 / 250 / 500 Hz)
                        let ble_bw = self.estimate_ble_bandwidth();
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Sample rate").size(11.5).color(theme.muted));
                            if let Some(bw) = &ble_bw {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        let kb = bw.max_sensor_bps as f64 / 1000.0;
                                        let mode = if bw.all_periodic { "BLE" } else { "Poll" };
                                        let (lbl, col) = match bw.risk {
                                            BleBandwidthRisk::High => (
                                                format!("! {kb:.1} KB/s ({}ch)", bw.active_channels),
                                                theme.danger_color(),
                                            ),
                                            BleBandwidthRisk::Caution => (
                                                format!("! {kb:.1} KB/s ({}ch)", bw.active_channels),
                                                theme.warning_color(),
                                            ),
                                            BleBandwidthRisk::Normal => (
                                                format!(
                                                    "{mode} {kb:.1} KB/s ({}ch)",
                                                    bw.active_channels
                                                ),
                                                theme.muted,
                                            ),
                                        };
                                        ui.label(RichText::new(lbl).size(10.5).color(col));
                                    },
                                );
                            }
                        });
                        ui.add_space(2.0);
                        for row in SAMPLE_RATE_PRESETS.chunks(4) {
                            ui.columns(4, |cols| {
                                for (col, &hz) in cols.iter_mut().zip(row.iter()) {
                                    col.vertical_centered_justified(|ui| {
                                        if toggle_button(
                                            ui,
                                            &theme,
                                            &format!("{hz}Hz"),
                                            self.session.sample_rate_hz == hz,
                                        )
                                        .clicked()
                                        {
                                            self.session.sample_rate_hz = hz;
                                        }
                                    });
                                }
                            });
                            ui.add_space(2.0);
                        }
                        if let Some(bw) = &ble_bw
                            && let Some(warning) = bw.warning_text()
                        {
                            let (prefix, warn_col) = match bw.risk {
                                BleBandwidthRisk::High => ("High BLE load: ", theme.danger_color()),
                                BleBandwidthRisk::Caution | BleBandwidthRisk::Normal => {
                                    ("Near BLE limit: ", theme.warning_color())
                                }
                            };
                            let body = warning
                                .strip_prefix("High BLE load — ")
                                .or_else(|| warning.strip_prefix("Near BLE limit — "))
                                .unwrap_or(warning);
                            let box_fill =
                                blend(theme.card, warn_col, if theme.is_light { 0.10 } else { 0.15 });
                            ui.add_space(2.0);
                            egui::Frame::NONE
                                .fill(box_fill)
                                .stroke(egui::Stroke::new(1.0_f32, warn_col))
                                .corner_radius(egui::CornerRadius::same(4))
                                .inner_margin(egui::Margin::symmetric(8, 5))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    let mut job = egui::text::LayoutJob::default();
                                    job.append(
                                        prefix,
                                        0.0,
                                        egui::TextFormat {
                                            font_id: egui::FontId::proportional(11.0),
                                            color: warn_col,
                                            ..Default::default()
                                        },
                                    );
                                    job.append(
                                        body,
                                        0.0,
                                        egui::TextFormat {
                                            font_id: egui::FontId::proportional(10.5),
                                            color: theme.foreground,
                                            ..Default::default()
                                        },
                                    );
                                    ui.add(egui::Label::new(job).wrap());
                                });
                        }
                        ui.add_space(6.0);

                        // Primary Record / Stop button
                        let rec_label = if self.session.recording {
                            if self.session.trigger.waiting_for_trigger {
                                "Armed — Stop (Space)"
                            } else {
                                "Stop Recording (Space)"
                            }
                        } else {
                            "Record (Space)"
                        };
                        if primary_action_button(ui, &theme, rec_label, self.session.recording)
                            .clicked()
                        {
                            self.toggle_recording();
                        }
                        ui.add_space(6.0);

                        // Simulation burst (only when a simulated sensor is connected), Clear, Trigger
                        let trigger_label = if self.session.trigger.is_any_enabled() {
                            "Trigger *"
                        } else {
                            "Trigger"
                        };
                        if self.session.simulated_count() > 0 {
                            ui.columns(3, |cols| {
                                if cols[0]
                                    .add(
                                        egui::Button::new("+5 s (F)")
                                            .min_size(egui::vec2(cols[0].available_width(), 28.0)),
                                    )
                                    .clicked()
                                {
                                    self.session.fast_forward_simulation(5.0);
                                }
                                if cols[1]
                                    .add(
                                        egui::Button::new("Clear (C)")
                                            .min_size(egui::vec2(cols[1].available_width(), 28.0)),
                                    )
                                    .clicked()
                                {
                                    self.session.clear_active_run();
                                }
                                if cols[2]
                                    .add(
                                        egui::Button::new(trigger_label)
                                            .min_size(egui::vec2(cols[2].available_width(), 28.0)),
                                    )
                                    .clicked()
                                {
                                    self.open_trigger_dialog();
                                }
                            });
                        } else {
                            ui.columns(2, |cols| {
                                if cols[0]
                                    .add(
                                        egui::Button::new("Clear (C)")
                                            .min_size(egui::vec2(cols[0].available_width(), 28.0)),
                                    )
                                    .clicked()
                                {
                                    self.session.clear_active_run();
                                }
                                if cols[1]
                                    .add(
                                        egui::Button::new(trigger_label)
                                            .min_size(egui::vec2(cols[1].available_width(), 28.0)),
                                    )
                                    .clicked()
                                {
                                    self.open_trigger_dialog();
                                }
                            });
                        }
                        ui.add_space(4.0);

                        // Open, Save project, Export CSV
                        ui.columns(3, |cols| {
                            if cols[0]
                                .add(
                                    egui::Button::new("Open")
                                        .min_size(egui::vec2(cols[0].available_width(), 28.0)),
                                )
                                .clicked()
                            {
                                self.import_file_dialog();
                            }
                            if cols[1]
                                .add(
                                    egui::Button::new("Save")
                                        .min_size(egui::vec2(cols[1].available_width(), 28.0)),
                                )
                                .clicked()
                            {
                                self.save_project_dialog();
                            }
                            if cols[2]
                                .add(
                                    egui::Button::new("CSV (E)")
                                        .min_size(egui::vec2(cols[2].available_width(), 28.0)),
                                )
                                .clicked()
                            {
                                self.export_csv_dialog();
                            }
                        });
                    });

                // Scrollable middle sensor card list filling exact remaining height
                CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show_inside(ui, |ui| {
                        ScrollArea::vertical()
                            .id_salt("sensors_scroll")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                if self.session.sensors.is_empty() {
                                    ui.add_space(24.0);
                                    ui.centered_and_justified(|ui| {
                                        ui.label(
                                            RichText::new(
                                                "No sensors yet.\nClick Scan (S), By ID (I),\nor + Simulate (M).",
                                            )
                                            .color(theme.muted)
                                            .size(12.5),
                                        );
                                    });
                                }

                                let snapshot = self.session.sensors.clone();
                                for s in snapshot {
                                    let accent =
                                        theme.series_color(s.color_index, s.custom_color.as_deref());
                                    sensor_card_frame(&theme, accent, s.connected).show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    let has_recorded = self
                                                        .session
                                                        .sensor_has_recorded_data(&s.id);
                                                    if s.connected {
                                                        let lbl = if s.simulated {
                                                            "Remove"
                                                        } else {
                                                            "Disconnect"
                                                        };
                                                        if ui.small_button(lbl).clicked() {
                                                            if !s.simulated {
                                                                self.send_ble(
                                                                    BleCommand::Disconnect {
                                                                        sensor_id: Some(
                                                                            s.id.clone(),
                                                                        ),
                                                                    },
                                                                );
                                                                self.session
                                                                    .mark_sensor_disconnected(
                                                                        &s.id,
                                                                    );
                                                            } else {
                                                                self.session.remove_sensor(&s.id);
                                                            }
                                                        }
                                                    } else if s.connecting {
                                                        ui.label(
                                                            RichText::new("Connecting...")
                                                                .size(11.0)
                                                                .color(theme.muted),
                                                        );
                                                    } else {
                                                        if has_recorded
                                                            && ui
                                                                .small_button("×")
                                                                .on_hover_text(
                                                                    "Remove offline sensor",
                                                                )
                                                                .clicked()
                                                        {
                                                            self.session.remove_sensor(&s.id);
                                                        }
                                                        if ui.small_button("Connect").clicked() {
                                                            if let Some(entry) = self
                                                                .session
                                                                .sensors
                                                                .iter_mut()
                                                                .find(|x| x.id == s.id)
                                                            {
                                                                entry.connecting = true;
                                                            }
                                                            self.session.status_message = format!(
                                                                "Connecting to {}...",
                                                                s.name
                                                            );
                                                            self.send_ble(BleCommand::Connect {
                                                                address: s.address.clone(),
                                                                name: s.name.clone(),
                                                            });
                                                        }
                                                    }

                                                    if let Some(batt) = s.battery_level {
                                                        let bcol = if batt <= 20 {
                                                            theme.danger_color()
                                                        } else {
                                                            theme.green
                                                        };
                                                        badge_pill(
                                                            ui,
                                                            &format!("{batt}%"),
                                                            bcol,
                                                            bcol.linear_multiply(0.15),
                                                            theme.corner_radius,
                                                        );
                                                    }
                                                    let tag = match (
                                                        s.simulated,
                                                        s.connected,
                                                        has_recorded,
                                                        s.node_kind,
                                                    ) {
                                                        (true, _, _, _) => "Sim",
                                                        (false, false, true, _) => "Offline",
                                                        (false, _, _, NodeKind::CodeNode) => {
                                                            "code.Node"
                                                        }
                                                        (false, _, _, NodeKind::ControlNode) => {
                                                            "control.Node"
                                                        }
                                                        (false, _, _, NodeKind::Standard) => "BLE",
                                                    };
                                                    badge_pill(
                                                        ui,
                                                        tag,
                                                        theme.muted,
                                                        theme.background,
                                                        theme.corner_radius,
                                                    );

                                                    ui.with_layout(
                                                        egui::Layout::left_to_right(
                                                            egui::Align::Center,
                                                        ),
                                                        |ui| {
                                                            ui.add(
                                                                egui::Label::new(
                                                                    RichText::new(format!(
                                                                        "● {}",
                                                                        s.name
                                                                    ))
                                                                    .strong()
                                                                    .size(13.0)
                                                                    .color(if s.connected {
                                                                        theme.foreground
                                                                    } else {
                                                                        theme.muted
                                                                    }),
                                                                )
                                                                .truncate(),
                                                            );
                                                        },
                                                    );
                                                },
                                            );
                                        });

                                        if !s.measurements.is_empty() {
                                            let desc: Vec<String> = s
                                                .measurements
                                                .iter()
                                                .map(|m| format_quantity_label(&m.name, &m.unit))
                                                .collect();
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(desc.join(", "))
                                                        .size(11.5)
                                                        .color(theme.muted),
                                                )
                                                .wrap(),
                                            );
                                        }

                                        if s.connected {
                                            ui.add_space(4.0);
                                            ui.horizontal(|ui| {
                                                let zero_active =
                                                    !s.zero_offsets.is_empty() || s.pending_zero;
                                                if toggle_button(
                                                    ui,
                                                    &theme,
                                                    if s.pending_zero {
                                                        "Zero*"
                                                    } else {
                                                        "Zero"
                                                    },
                                                    zero_active,
                                                )
                                                .clicked()
                                                {
                                                    if zero_active {
                                                        self.session.clear_sensor_zero(&s.id);
                                                    } else {
                                                        self.session.zero_sensor(&s.id);
                                                    }
                                                }
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(
                                                        egui::Align::Center,
                                                    ),
                                                    |ui| {
                                                        if ui.small_button("Options").clicked() {
                                                            self.dialogs.open_sensor_options(
                                                                &self.session,
                                                                &s.id,
                                                            );
                                                        }
                                                    },
                                                );
                                            });
                                        }
                                    });
                                    ui.add_space(6.0);
                                }
                            });
                    });
                });
        }

        // Main Workspace: Top Toolbar, Multi-Run Bar, Node Drawer, Dynamic Tiling Workspace
        CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(theme.background)
                    .inner_margin(egui::Margin::same(10)),
            )
            .show(ctx, |ui| {
                // Top toolbar
                ui.horizontal_wrapped(|ui| {
                    // When Sensors sidebar is hidden, surface compact Sensors + Record/Clear/Trigger (+5s) right here.
                    if !self.settings.show_sidebar {
                        if ui
                            .button("» Sensors (B)")
                            .on_hover_text("Show Sensors sidebar (B)")
                            .clicked()
                        {
                            self.toggle_sidebar();
                        }

                        let (rec_lbl, rec_fill, rec_fg) = if self.session.recording {
                            let lbl = if self.session.trigger.waiting_for_trigger {
                                "Armed — Stop"
                            } else {
                                "Stop"
                            };
                            (lbl, theme.red, contrast_fg(theme.red))
                        } else {
                            ("Record", theme.accent, theme.accent_fg)
                        };
                        let rec_btn = egui::Button::new(
                            RichText::new(rec_lbl).strong().size(12.5).color(rec_fg),
                        )
                        .fill(rec_fill)
                        .stroke(egui::Stroke::NONE);
                        if ui.add(rec_btn).clicked() {
                            self.toggle_recording();
                        }

                        let compact_bw = self.estimate_ble_bandwidth();
                        let rate_text = match compact_bw.as_ref().map(|b| b.risk) {
                            Some(BleBandwidthRisk::High) => {
                                RichText::new(format!("! {} Hz", self.session.sample_rate_hz))
                                    .color(theme.danger_color())
                            }
                            Some(BleBandwidthRisk::Caution) => {
                                RichText::new(format!("! {} Hz", self.session.sample_rate_hz))
                                    .color(theme.warning_color())
                            }
                            Some(BleBandwidthRisk::Normal) | None => {
                                RichText::new(format!("{} Hz", self.session.sample_rate_hz))
                            }
                        };
                        let rate_resp = egui::ComboBox::from_id_salt("compact_sample_rate")
                            .width(74.0)
                            .selected_text(rate_text)
                            .show_ui(ui, |ui| {
                                for hz in SAMPLE_RATE_PRESETS {
                                    ui.selectable_value(
                                        &mut self.session.sample_rate_hz,
                                        hz,
                                        format!("{hz} Hz"),
                                    );
                                }
                            });
                        if let Some(warning) =
                            compact_bw.as_ref().and_then(BleBandwidthEstimate::warning_text)
                        {
                            rate_resp.response.on_hover_text(warning);
                        }

                        if self.session.simulated_count() > 0 && ui.button("+5 s").clicked() {
                            self.session.fast_forward_simulation(5.0);
                        }
                        if ui.button("Clear").clicked() {
                            self.session.clear_active_run();
                        }
                        let trig_lbl = if self.session.trigger.is_any_enabled() {
                            "Trigger *"
                        } else {
                            "Trigger"
                        };
                        if ui.button(trig_lbl).clicked() {
                            self.open_trigger_dialog();
                        }
                        ui.separator();
                    }

                    let g_cnt = self.session.graphs.len();
                    ui.label(
                        RichText::new(format!(
                            "{g_cnt} {}",
                            if g_cnt == 1 { "graph" } else { "graphs" }
                        ))
                        .size(15.0)
                        .strong()
                        .color(theme.foreground),
                    );
                    if ui
                        .add_enabled(g_cnt < MAX_GRAPHS, egui::Button::new("+ Add Graph (G)"))
                        .clicked()
                        && let Some(gid) = self.session.add_graph()
                    {
                        self.workspace.add_pane(WorkspacePane::Graph(gid));
                        self.workspace.maximized = None;
                    }

                    ui.separator();
                    // One-click tiling layout presets
                    for preset in LayoutPreset::ALL {
                        if toggle_button(
                            ui,
                            &theme,
                            preset.label(),
                            self.workspace.maximized.is_none()
                                && self.workspace.active_preset == preset,
                        )
                        .clicked()
                        {
                            self.workspace.apply_preset(&self.session, preset);
                        }
                    }

                    ui.separator();
                    if toggle_button(
                        ui,
                        &theme,
                        "Pan (P)",
                        self.session.interaction_mode == InteractionMode::Pan,
                    )
                    .clicked()
                    {
                        self.session.interaction_mode = InteractionMode::Pan;
                    }
                    if toggle_button(
                        ui,
                        &theme,
                        "Range (R)",
                        self.session.interaction_mode == InteractionMode::Range,
                    )
                    .clicked()
                    {
                        self.session.interaction_mode = InteractionMode::Range;
                    }

                    ui.separator();
                    if toggle_button(ui, &theme, "Lock X", self.session.lock_x_axes).clicked() {
                        self.session.lock_x_axes = !self.session.lock_x_axes;
                    }
                    if toggle_button(ui, &theme, "Lock Y", self.session.lock_y_axes).clicked() {
                        self.session.lock_y_axes = !self.session.lock_y_axes;
                    }
                    if ui.button("Fit (0)").clicked() {
                        self.session.reset_all_views();
                    }

                    ui.separator();
                    if ui.button("ƒ(x) Calc (K)").clicked() {
                        self.dialogs.show_calc_col = true;
                    }
                    let table_open = self.workspace.has_pane(WorkspacePane::DataTable);
                    if toggle_button(ui, &theme, "Table (T)", table_open).clicked() {
                        self.workspace.toggle_data_table();
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .button("?")
                            .on_hover_text("Keyboard shortcuts (?)")
                            .clicked()
                        {
                            self.dialogs.show_shortcuts = !self.dialogs.show_shortcuts;
                        }
                        if toggle_button(ui, &theme, "Manual", self.manual.open)
                            .on_hover_text("Open User Manual in a separate window (F1)")
                            .clicked()
                        {
                            self.manual.toggle();
                        }
                        let plot_pct = (self.settings.plot_font_scale * 100.0).round() as i32;
                        let font_btn_label = if plot_pct == 100 {
                            "Aa".to_string()
                        } else {
                            format!("Aa {plot_pct}%")
                        };
                        ui.menu_button(font_btn_label, |ui| {
                            ui.set_min_width(240.0);
                            ui.label(
                                RichText::new("Data Text Size (Projector)")
                                    .strong()
                                    .size(12.5)
                                    .color(theme.foreground),
                            );
                            ui.label(
                                RichText::new(
                                    "Scales graph axes, readouts, calculations, data table & exports without enlarging UI controls.",
                                )
                                .size(11.0)
                                .color(theme.muted),
                            );
                            ui.add_space(4.0);
                            let mut scale_changed = false;
                            ui.horizontal(|ui| {
                                for preset in [1.0_f32, 1.25, 1.5, 1.75, 2.0] {
                                    let active =
                                        (self.settings.plot_font_scale - preset).abs() < 0.02;
                                    let lbl = format!("{}%", (preset * 100.0).round() as i32);
                                    if toggle_button(ui, &theme, &lbl, active).clicked() {
                                        self.settings.plot_font_scale = preset;
                                        scale_changed = true;
                                    }
                                }
                            });
                            let mut pct = (self.settings.plot_font_scale * 100.0).round();
                            if ui
                                .add(
                                    egui::Slider::new(
                                        &mut pct,
                                        (MIN_PLOT_FONT_SCALE * 100.0)
                                            ..=(MAX_PLOT_FONT_SCALE * 100.0),
                                    )
                                    .step_by(5.0)
                                    .suffix("%"),
                                )
                                .changed()
                            {
                                self.settings.plot_font_scale = pct / 100.0;
                                scale_changed = true;
                            }
                            if scale_changed {
                                self.settings = self.settings.clone().sanitized();
                                self.settings.save();
                            }

                            ui.separator();
                            ui.label(
                                RichText::new("Whole-UI Scale (Ctrl + / - / 0)")
                                    .strong()
                                    .size(12.5)
                                    .color(theme.foreground),
                            );
                            let cur_ui_pct = (ctx.zoom_factor() * 100.0).round() as i32;
                            ui.horizontal(|ui| {
                                if ui.button("−").clicked() {
                                    egui::gui_zoom::zoom_out(ctx);
                                }
                                if ui.button(format!("{cur_ui_pct}%")).clicked() {
                                    ctx.set_zoom_factor(1.0);
                                }
                                if ui.button("+").clicked() {
                                    egui::gui_zoom::zoom_in(ctx);
                                }
                            });
                        });
                        for pref in [
                            ThemePreference::Light,
                            ThemePreference::Dark,
                            ThemePreference::Auto,
                        ] {
                            if toggle_button(ui, &theme, pref.label(), self.theme_pref == pref)
                                .clicked()
                            {
                                self.theme_pref = pref;
                            }
                        }
                    });
                });

                // Inline error banner when the Sensors sidebar is hidden so errors remain visible
                if !self.settings.show_sidebar
                    && let Some(err) = self.session.error_message.clone()
                {
                    let danger = theme.danger_color();
                    ui.add_space(6.0);
                    egui::Frame::NONE
                        .fill(danger.linear_multiply(0.18))
                        .stroke(egui::Stroke::new(1.0_f32, danger))
                        .corner_radius(egui::CornerRadius::same(4))
                        .inner_margin(egui::Margin::symmetric(10, 6))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button("×").clicked() {
                                            self.session.error_message = None;
                                        }
                                        ui.with_layout(
                                            egui::Layout::left_to_right(egui::Align::Center),
                                            |ui| {
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(err)
                                                            .size(12.0)
                                                            .color(theme.foreground),
                                                    )
                                                    .wrap(),
                                                );
                                            },
                                        );
                                    },
                                );
                            });
                        });
                }

                // Multi-Run Comparison Bar (shown whenever multiple runs exist or data recorded)
                if self.session.runs.len() > 1 || self.session.has_data() {
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Runs:").size(12.0).color(theme.muted));
                        let run_ids: Vec<(usize, String, bool, usize)> = self
                            .session
                            .runs
                            .iter()
                            .map(|r| (r.id, r.name.clone(), r.visible, r.samples.len()))
                            .collect();
                        for (rid, rname, vis, len) in run_ids {
                            let is_active = rid == self.session.active_run_id;
                            let dot = if is_active { theme.accent } else { theme.muted };
                            let label = format!("{rname} ({len})");
                            let resp = color_chip(ui, &theme, &label, dot, vis);
                            if resp.clicked() {
                                if is_active {
                                    self.session.toggle_run_visibility(rid);
                                } else {
                                    self.session.active_run_id = rid;
                                    if let Some(r) =
                                        self.session.runs.iter_mut().find(|r| r.id == rid)
                                    {
                                        r.visible = true;
                                    }
                                }
                            }
                            if resp.secondary_clicked() {
                                self.session.toggle_run_visibility(rid);
                            }
                        }
                        if ui.small_button("+ New Run").clicked() {
                            self.session.start_new_run();
                        }
                        if self.session.runs.len() > 1 && ui.small_button("Delete Active").clicked()
                        {
                            let id = self.session.active_run_id;
                            self.session.delete_run(id);
                        }
                    });
                }

                ui.add_space(6.0);

                // Contextual //code.Node / //control.Node Drawer
                let has_node = self
                    .session
                    .sensors
                    .iter()
                    .any(|s| s.connected && s.node_kind != NodeKind::Standard);
                if has_node && self.show_node_drawer {
                    card_frame(&theme).show(ui, |ui| {
                        let ble_ref = &self.ble;
                        show_node_drawer(ui, &theme, &self.session, &mut self.node_drawer, |cmd| {
                            if let Some(b) = ble_ref {
                                b.send(cmd);
                            }
                        });
                    });
                    ui.add_space(6.0);
                }

                // Dynamic Tiling & Tabbed Workspace (or single Maximized pane)
                let workspace_rect = ui.available_rect_before_wrap();
                let actions = if let Some(max_pane) = self.workspace.maximized {
                    let mut acts = WorkspaceActions::default();
                    render_pane_contents(
                        ui,
                        &theme,
                        &mut self.session,
                        &mut self.drag_states,
                        max_pane,
                        true,
                        self.settings.plot_font_scale,
                        &mut acts,
                    );
                    acts
                } else {
                    let mut behavior = WorkspaceBehavior {
                        theme: &theme,
                        session: &mut self.session,
                        drag_states: &mut self.drag_states,
                        maximized: self.workspace.maximized,
                        plot_font_scale: self.settings.plot_font_scale,
                        actions: WorkspaceActions::default(),
                    };
                    self.workspace.tree.ui(&mut behavior, ui);
                    behavior.actions
                };

                // Large projector-friendly countdown / armed trigger overlay centered over the
                // graphs area. Disappears immediately when recording starts or stops.
                if self.session.recording && self.session.trigger.waiting_for_trigger {
                    show_armed_trigger_overlay(
                        ctx,
                        workspace_rect,
                        &theme,
                        &self.session,
                        self.settings.plot_font_scale,
                    );
                }

                if let Some(gid) = actions.remove_graph {
                    self.session.remove_graph(gid);
                    self.workspace.remove_pane(WorkspacePane::Graph(gid));
                }
                if let Some((gid, as_png)) = actions.export_image {
                    self.export_graph_image(gid, as_png);
                }
                if let Some(pane) = actions.toggle_maximize {
                    if self.workspace.maximized == Some(pane) {
                        self.workspace.maximized = None;
                    } else {
                        self.workspace.maximized = Some(pane);
                    }
                }
            });

        // Modals
        let dlg_actions = show_dialogs(ctx, &theme, &mut self.session, &mut self.dialogs);
        if let Some(serial) = dlg_actions.connect_by_id {
            self.session.status_message = format!("Connecting to {serial}...");
            self.send_ble(BleCommand::ConnectById { serial });
        }
        if dlg_actions.export_before_quit {
            self.export_csv_dialog();
        }
        if dlg_actions.open_manual {
            self.manual.open_window(None);
        }
        if dlg_actions.confirm_quit {
            self.session.dirty = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }

        // Separate OS Window: Built-in User Manual (`F1` / `Manual` button)
        show_manual_window(ctx, &theme, &mut self.manual, self.window_icon.clone());
    }
}

fn show_armed_trigger_overlay(
    ctx: &Context,
    workspace_rect: egui::Rect,
    theme: &AppTheme,
    session: &Session,
    plot_font_scale: f32,
) {
    let scale = plot_font_scale.clamp(1.0, 1.8);
    let trig = &session.trigger;
    let meas_name = format_quantity_name(&trig.measurement);
    let unit = session
        .find_quantity(&trig.measurement)
        .map(|q| q.unit.as_str())
        .unwrap_or("");
    let unit_suffix = if unit.is_empty() {
        String::new()
    } else {
        format!(" {unit}")
    };
    let edge_sym = match trig.edge {
        TriggerEdge::Rising => "≥",
        TriggerEdge::Falling => "≤",
    };

    egui::Area::new(egui::Id::new("armed_trigger_overlay"))
        .order(egui::Order::Foreground)
        .interactable(false)
        .fixed_pos(workspace_rect.center())
        .pivot(egui::Align2::CENTER_CENTER)
        .show(ctx, |ui| {
            egui::Frame::NONE
                .fill(theme.card)
                .stroke(egui::Stroke::new(2.0_f32, theme.accent))
                .corner_radius(egui::CornerRadius::same(
                    (theme.corner_radius.round() as u8).max(8),
                ))
                .inner_margin(egui::Margin::symmetric(34, 22))
                .shadow(egui::Shadow {
                    offset: [0, 6],
                    blur: 20,
                    spread: 0,
                    color: egui::Color32::from_black_alpha(if theme.is_light { 45 } else { 130 }),
                })
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        if let Some(rem) = trig.delay_remaining_secs {
                            ui.label(
                                RichText::new("STARTING IN")
                                    .size(14.0 * scale)
                                    .strong()
                                    .color(theme.muted),
                            );
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(format!("{rem:.1} s"))
                                    .monospace()
                                    .strong()
                                    .size(54.0 * scale)
                                    .color(theme.accent),
                            );
                            if trig.start_trigger_enabled {
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new(format!(
                                        "Then waiting for {meas_name} {edge_sym} {:.2}{unit_suffix}",
                                        trig.threshold
                                    ))
                                    .size(14.0 * scale)
                                    .color(theme.foreground),
                                );
                            }
                        } else if trig.start_trigger_enabled {
                            ui.label(
                                RichText::new("ARMED — WAITING FOR")
                                    .size(14.0 * scale)
                                    .strong()
                                    .color(theme.muted),
                            );
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new(format!(
                                    "{meas_name} {edge_sym} {:.2}{unit_suffix}",
                                    trig.threshold
                                ))
                                .monospace()
                                .strong()
                                .size(30.0 * scale)
                                .color(theme.accent),
                            );
                            if let Some(cur) = trig.prev_value {
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new(format!("Current: {cur:.2}{unit_suffix}"))
                                        .monospace()
                                        .size(16.0 * scale)
                                        .color(theme.foreground),
                                );
                            }
                        }
                    });
                });
        });
}

fn open_folder_in_file_manager(dir: &std::path::Path) {
    #[cfg(target_os = "windows")]
    let mut cmd = std::process::Command::new("explorer");
    #[cfg(target_os = "macos")]
    let mut cmd = std::process::Command::new("open");
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    let mut cmd = std::process::Command::new("xdg-open");

    let _ = cmd
        .arg(dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

#[cfg(test)]
mod tests {
    use super::{BleBandwidthRisk, classify_ble_bandwidth};

    #[test]
    fn ble_bandwidth_two_tier_thresholds() {
        // 500 Hz Force-only (1.0 KB/s) and 250 Hz 3-axis gyro/accel (1.5 KB/s)
        assert_eq!(classify_ble_bandwidth(1_000), BleBandwidthRisk::Normal);
        assert_eq!(classify_ble_bandwidth(2_500), BleBandwidthRisk::Normal);
        // 500 Hz 3-axis gyro/accel (3.0 KB/s) and 250 Hz all 3 channels (3.5 KB/s)
        assert_eq!(classify_ble_bandwidth(3_000), BleBandwidthRisk::Caution);
        assert_eq!(classify_ble_bandwidth(3_500), BleBandwidthRisk::Caution);
        // 500 Hz multi-channel (4.0–7.0 KB/s)
        assert_eq!(classify_ble_bandwidth(3_501), BleBandwidthRisk::High);
        assert_eq!(classify_ble_bandwidth(7_000), BleBandwidthRisk::High);
    }
}
