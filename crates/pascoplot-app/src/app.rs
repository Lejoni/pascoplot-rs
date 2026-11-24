//! Main `eframe::App` controller wiring `pascoplot-core`, `pascoplot-ble`, cross-platform +
//! gated Omarchy theming, and the ArtCraft-style `egui` UI.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::Instant;

use egui::{CentralPanel, Context, Key, RichText, ScrollArea, SidePanel, TopBottomPanel};
use pascoplot_ble::{BleCommand, BleEvent, BleService};
use pascoplot_core::io::{
    export_csv, export_graph_png, export_graph_svg, import_csv, load_project, save_project,
};
use pascoplot_core::{InteractionMode, MAX_GRAPHS, NodeKind, SensorState, Session, SimSensorKind};

use crate::theme::{AppTheme, ThemePreference};
use crate::ui::dialogs::{DialogState, show_dialogs};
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

/// Top-level `pascoplot-rs` desktop application.
pub struct PascoPlotApp {
    session: Session,
    ble: Option<BleService>,
    wakeup: Arc<dyn Fn() + Send + Sync>,
    file_tx: mpsc::Sender<FileDialogResult>,
    file_rx: mpsc::Receiver<FileDialogResult>,

    theme_pref: ThemePreference,
    theme: AppTheme,
    omarchy_theme: Option<AppTheme>,
    #[cfg(target_os = "linux")]
    omarchy_watcher: Option<OmarchyWatcher>,

    dialogs: DialogState,
    node_drawer: NodeDrawerState,
    drag_states: HashMap<usize, PlotDragState>,
    workspace: WorkspaceLayout,
    show_node_drawer: bool,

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

        let initial_theme = omarchy_theme.clone().unwrap_or_else(|| {
            if cc.egui_ctx.style().visuals.dark_mode {
                AppTheme::built_in_dark()
            } else {
                AppTheme::built_in_light()
            }
        });
        initial_theme.apply_to_egui(&cc.egui_ctx);

        let ble = match BleService::start(Arc::clone(&wakeup)) {
            Ok(svc) => Some(svc),
            Err(e) => {
                tracing::warn!("BLE runtime unavailable: {e}");
                None
            }
        };
        let (file_tx, file_rx) = mpsc::channel();

        let mut session = Session::new();
        if let Some(hz) = startup.rate_hz {
            session.sample_rate_hz = hz.clamp(1, 100);
        }
        if let Some(path) = startup.file {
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
            wakeup,
            file_tx,
            file_rx,
            theme_pref: ThemePreference::Auto,
            theme: initial_theme,
            omarchy_theme,
            #[cfg(target_os = "linux")]
            omarchy_watcher,
            dialogs: DialogState::default(),
            node_drawer: NodeDrawerState::default(),
            drag_states: HashMap::new(),
            workspace,
            show_node_drawer: true,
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

    fn drain_ble_events(&mut self) {
        let events = match &mut self.ble {
            Some(ble) => ble.drain_events(),
            None => return,
        };

        for evt in events {
            match evt {
                BleEvent::ScanFinished(found) => {
                    self.session.scanning = false;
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
                        inverted: false,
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
                    self.session.remove_sensor(&id);
                    if self.session.connected_count() == 0 && self.session.recording {
                        self.stop_recording();
                    }
                }
                BleEvent::SampleBatch { elapsed_s, values } => {
                    if self.session.recording && self.session.ingest_sample(elapsed_s, values) {
                        self.send_ble(BleCommand::StopRecording);
                        self.sim_clock_start = None;
                    }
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
        let interval = std::time::Duration::from_secs_f64(
            1.0 / f64::from(self.session.sample_rate_hz.clamp(1, 100)),
        );
        let now = Instant::now();
        let should_sample = self
            .sim_last_tick
            .is_none_or(|last| now.duration_since(last) >= interval);
        if should_sample {
            self.sim_last_tick = Some(now);
            let start = *self.sim_clock_start.get_or_insert(now);
            let t = self.sim_time_offset + now.duration_since(start).as_secs_f64();
            let vals = self.session.evaluate_simulation_at(t);
            if self.session.ingest_sample(t, vals) {
                self.send_ble(BleCommand::StopRecording);
                self.sim_clock_start = None;
                self.sim_last_tick = None;
            }
        }
        ctx.request_repaint_after(interval);
    }

    fn toggle_recording(&mut self) {
        if self.session.recording {
            self.stop_recording();
        } else if self.session.begin_recording().is_ok() {
            self.sim_time_offset = 0.0;
            self.sim_clock_start = Some(Instant::now());
            self.sim_last_tick = None;
            if self.session.real_ble_count() > 0 {
                self.send_ble(BleCommand::StartRecording {
                    rate_hz: self.session.sample_rate_hz,
                });
            }
        }
    }

    fn stop_recording(&mut self) {
        self.session.stop_recording();
        self.sim_clock_start = None;
        self.sim_last_tick = None;
        self.send_ble(BleCommand::StopRecording);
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

    fn drain_file_dialogs(&mut self) {
        while let Ok(res) = self.file_rx.try_recv() {
            match res {
                FileDialogResult::ExportCsv(path) => match export_csv(&self.session, &path) {
                    Ok(()) => {
                        self.session.dirty = false;
                        self.session.status_message = format!(
                            "Exported {}",
                            path.file_name().and_then(|s| s.to_str()).unwrap_or("CSV")
                        );
                    }
                    Err(e) => self.session.error_message = Some(e),
                },
                FileDialogResult::ImportFile(path) => {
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
                    let ext = if as_png { "png" } else { "svg" };
                    let style = self.theme.to_export_style();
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
        tokio::spawn(async move {
            if let Some(handle) = rfd::AsyncFileDialog::new()
                .set_title("Export CSV")
                .set_file_name("pascoplot_run.csv")
                .add_filter("CSV", &["csv"])
                .save_file()
                .await
            {
                let _ = tx.send(FileDialogResult::ExportCsv(handle.path().to_path_buf()));
                wakeup();
            }
        });
    }

    fn import_file_dialog(&mut self) {
        let tx = self.file_tx.clone();
        let wakeup = Arc::clone(&self.wakeup);
        tokio::spawn(async move {
            if let Some(handle) = rfd::AsyncFileDialog::new()
                .set_title("Open CSV or PascoPlot Session")
                .add_filter("PascoPlot / CSV", &["pascoplot", "csv", "json"])
                .pick_file()
                .await
            {
                let _ = tx.send(FileDialogResult::ImportFile(handle.path().to_path_buf()));
                wakeup();
            }
        });
    }

    fn save_project_dialog(&mut self) {
        let tx = self.file_tx.clone();
        let wakeup = Arc::clone(&self.wakeup);
        tokio::spawn(async move {
            if let Some(handle) = rfd::AsyncFileDialog::new()
                .set_title("Save PascoPlot Session")
                .set_file_name("experiment.pascoplot")
                .add_filter("PascoPlot Session", &["pascoplot"])
                .save_file()
                .await
            {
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
        tokio::spawn(async move {
            if let Some(handle) = rfd::AsyncFileDialog::new()
                .set_title(title)
                .set_file_name(format!("graph_{graph_id}.{ext}"))
                .add_filter(ext.to_uppercase(), &[ext])
                .save_file()
                .await
            {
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
        if self.dialogs.any_open() || ctx.wants_keyboard_input() {
            return;
        }
        ctx.input(|i| {
            if i.key_pressed(Key::Space) {
                self.toggle_recording();
            } else if i.key_pressed(Key::S) && !i.modifiers.ctrl {
                self.trigger_scan();
            } else if i.key_pressed(Key::I) {
                self.dialogs.show_by_id = true;
            } else if i.key_pressed(Key::M) {
                self.dialogs.show_sim = true;
                self.dialogs.sim_just_opened = true;
            } else if i.key_pressed(Key::Y) {
                self.dialogs.show_custom_func = true;
                if self.dialogs.custom_formula.is_empty() {
                    self.dialogs.custom_formula = "0.2 + 2.4x - 0.4x^2".into();
                    self.dialogs.custom_qty = "Distance".into();
                    self.dialogs.custom_unit = "m".into();
                }
            } else if i.key_pressed(Key::K) {
                self.dialogs.show_calc_col = true;
            } else if i.key_pressed(Key::T) {
                self.workspace.toggle_data_table();
            } else if i.key_pressed(Key::G) && self.session.graphs.len() < MAX_GRAPHS {
                if let Some(gid) = self.session.add_graph() {
                    self.workspace.add_pane(WorkspacePane::Graph(gid));
                    self.workspace.maximized = None;
                }
            } else if i.key_pressed(Key::Escape) && self.workspace.maximized.is_some() {
                self.workspace.maximized = None;
            } else if i.key_pressed(Key::P) {
                self.session.interaction_mode = InteractionMode::Pan;
            } else if i.key_pressed(Key::R) {
                self.session.interaction_mode = InteractionMode::Range;
            } else if i.key_pressed(Key::Num0) {
                self.session.reset_all_views();
            } else if i.key_pressed(Key::F) {
                self.session.fast_forward_simulation(5.0);
            } else if i.key_pressed(Key::C) {
                self.session.clear_active_run();
            } else if i.key_pressed(Key::E) {
                self.export_csv_dialog();
            } else if i.key_pressed(Key::Questionmark)
                || (i.key_pressed(Key::Slash) && i.modifiers.shift)
            {
                self.dialogs.show_shortcuts = !self.dialogs.show_shortcuts;
            } else if i.key_pressed(Key::Q) {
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
        SidePanel::left("sidebar")
            .exact_width(296.0)
            .frame(
                egui::Frame::NONE
                    .fill(theme.sidebar)
                    .stroke(egui::Stroke::new(1.0_f32, theme.border))
                    .inner_margin(egui::Margin::same(12)),
            )
            .show(ctx, |ui| {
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
                                    let cnt = self.session.connected_count();
                                    ui.label(
                                        RichText::new(format!("{cnt} connected")).size(12.0).color(
                                            if cnt > 0 { theme.green } else { theme.muted },
                                        ),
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

                        // Inline error banner
                        if let Some(err) = self.session.error_message.clone() {
                            ui.add_space(6.0);
                            egui::Frame::NONE
                                .fill(theme.red.linear_multiply(0.18))
                                .stroke(egui::Stroke::new(1.0_f32, theme.red))
                                .corner_radius(egui::CornerRadius::same(4))
                                .inner_margin(egui::Margin::same(8))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(err)
                                                .size(12.0)
                                                .color(theme.foreground),
                                        );
                                        if ui.small_button("×").clicked() {
                                            self.session.error_message = None;
                                        }
                                    });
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

                        // Sample rate selector (5 / 10 / 20 / 50 / 100 Hz)
                        ui.label(RichText::new("Sample rate").size(11.5).color(theme.muted));
                        ui.add_space(2.0);
                        ui.horizontal(|ui| {
                            for hz in [5u32, 10, 20, 50, 100] {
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
                            }
                        });
                        ui.add_space(8.0);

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

                        // Simulation burst, Clear, Trigger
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
                                    egui::Button::new(
                                        if self.session.trigger.start_trigger_enabled
                                            || self.session.trigger.auto_stop_secs.is_some()
                                        {
                                            "Trigger *"
                                        } else {
                                            "Trigger"
                                        },
                                    )
                                    .min_size(egui::vec2(cols[2].available_width(), 28.0)),
                                )
                                .clicked()
                            {
                                self.dialogs.auto_stop_enabled =
                                    self.session.trigger.auto_stop_secs.is_some();
                                self.dialogs.auto_stop_secs =
                                    self.session.trigger.auto_stop_secs.unwrap_or(5.0);
                                self.dialogs.show_trigger = true;
                            }
                        });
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
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(format!("● {}", s.name))
                                                    .strong()
                                                    .size(13.0)
                                                    .color(if s.connected {
                                                        theme.foreground
                                                    } else {
                                                        theme.muted
                                                    }),
                                            );
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    if s.connected {
                                                        if ui.small_button("Remove").clicked() {
                                                            if !s.simulated {
                                                                self.send_ble(
                                                                    BleCommand::Disconnect {
                                                                        sensor_id: Some(
                                                                            s.id.clone(),
                                                                        ),
                                                                    },
                                                                );
                                                            }
                                                            self.session.remove_sensor(&s.id);
                                                        }
                                                    } else if s.connecting {
                                                        ui.label(
                                                            RichText::new("Connecting...")
                                                                .size(11.0)
                                                                .color(theme.muted),
                                                        );
                                                    } else if ui.small_button("Connect").clicked() {
                                                        if let Some(entry) = self
                                                            .session
                                                            .sensors
                                                            .iter_mut()
                                                            .find(|x| x.id == s.id)
                                                        {
                                                            entry.connecting = true;
                                                        }
                                                        self.session.status_message =
                                                            format!("Connecting to {}...", s.name);
                                                        self.send_ble(BleCommand::Connect {
                                                            address: s.address.clone(),
                                                            name: s.name.clone(),
                                                        });
                                                    }

                                                    if let Some(batt) = s.battery_level {
                                                        let bcol = if batt <= 20 {
                                                            theme.red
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
                                                    let tag = match (s.simulated, s.node_kind) {
                                                        (true, _) => "Sim",
                                                        (false, NodeKind::CodeNode) => "code.Node",
                                                        (false, NodeKind::ControlNode) => {
                                                            "control.Node"
                                                        }
                                                        (false, NodeKind::Standard) => "BLE",
                                                    };
                                                    badge_pill(
                                                        ui,
                                                        tag,
                                                        theme.muted,
                                                        theme.background,
                                                        theme.corner_radius,
                                                    );
                                                },
                                            );
                                        });

                                        if !s.measurements.is_empty() {
                                            let desc: Vec<String> = s
                                                .measurements
                                                .iter()
                                                .map(|m| {
                                                    if m.unit.is_empty() {
                                                        m.name.clone()
                                                    } else {
                                                        format!("{} ({})", m.name, m.unit)
                                                    }
                                                })
                                                .collect();
                                            ui.label(
                                                RichText::new(desc.join(", "))
                                                    .size(11.5)
                                                    .color(theme.muted),
                                            );
                                        }

                                        if s.connected {
                                            ui.add_space(4.0);
                                            ui.horizontal(|ui| {
                                                if toggle_button(
                                                    ui,
                                                    &theme,
                                                    "± Flip",
                                                    s.inverted,
                                                )
                                                .clicked()
                                                {
                                                    self.session.toggle_sensor_inverted(&s.id);
                                                }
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
                        if ui.button("?").clicked() {
                            self.dialogs.show_shortcuts = !self.dialogs.show_shortcuts;
                        }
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
                let actions = if let Some(max_pane) = self.workspace.maximized {
                    let mut acts = WorkspaceActions::default();
                    render_pane_contents(
                        ui,
                        &theme,
                        &mut self.session,
                        &mut self.drag_states,
                        max_pane,
                        true,
                        &mut acts,
                    );
                    acts
                } else {
                    let mut behavior = WorkspaceBehavior {
                        theme: &theme,
                        session: &mut self.session,
                        drag_states: &mut self.drag_states,
                        maximized: self.workspace.maximized,
                        actions: WorkspaceActions::default(),
                    };
                    self.workspace.tree.ui(&mut behavior, ui);
                    behavior.actions
                };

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
        if dlg_actions.confirm_quit {
            self.session.dirty = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}
