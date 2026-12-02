//! Modal dialogs for sensor connection, simulation, TI-84 custom functions, live calculated
//! columns, triggers/auto-stop, sensor options, shortcuts overlay, and quit confirmation.

use egui::{Align2, Context, RichText, Stroke, Vec2, Window};
use pascoplot_core::{MathExpr, Session, SimSensorKind, TriggerEdge, format_quantity_name};

use crate::theme::{AppTheme, parse_hex_color, to_hex};

/// Active modal dialog state owned by [`crate::app::PascoPlotApp`].
#[derive(Debug, Default)]
pub struct DialogState {
    pub show_by_id: bool,
    pub serial_input: String,

    pub show_sim: bool,
    /// Suppresses modal keybindings on the exact frame `M` opened `show_sim`.
    pub sim_just_opened: bool,

    pub show_custom_func: bool,
    pub custom_formula: String,
    pub custom_qty: String,
    pub custom_unit: String,

    pub show_calc_col: bool,
    pub calc_name: String,
    pub calc_unit: String,
    pub calc_formula: String,

    pub show_trigger: bool,
    pub start_delay_enabled: bool,
    pub start_delay_secs: f64,
    pub auto_stop_enabled: bool,
    pub auto_stop_secs: f64,

    pub options_sensor_id: Option<String>,
    pub options_name: String,
    pub options_hex: String,

    pub show_shortcuts: bool,
    pub show_quit_confirm: bool,

    // Previous-frame open flags so text-input modals auto-focus their first field cleanly on open
    // without capturing the opening shortcut keystroke (`I`, `Y`, `K`, `C`).
    was_by_id_open: bool,
    was_custom_func_open: bool,
    was_calc_col_open: bool,
    was_options_open: bool,
}

impl DialogState {
    /// Returns `true` when any modal dialog is open (used to disable single-key shortcuts).
    #[must_use]
    pub fn any_open(&self) -> bool {
        self.show_by_id
            || self.show_sim
            || self.show_custom_func
            || self.show_calc_col
            || self.show_trigger
            || self.options_sensor_id.is_some()
            || self.show_shortcuts
            || self.show_quit_confirm
    }

    /// Open the Sensor Options modal prefilled for `sensor_id`.
    pub fn open_sensor_options(&mut self, session: &Session, sensor_id: &str) {
        if let Some(s) = session.sensors.iter().find(|s| s.id == sensor_id) {
            self.options_sensor_id = Some(s.id.clone());
            self.options_name = s.name.clone();
            self.options_hex = s.custom_color.clone().unwrap_or_default();
        }
    }
}

/// Actions returned by modal dialogs to the main app controller.
#[derive(Debug, Default)]
pub struct DialogActions {
    pub connect_by_id: Option<String>,
    pub confirm_quit: bool,
    pub export_before_quit: bool,
    pub open_manual: bool,
}

/// Render any open modals and apply edits directly to `session`.
pub fn show_dialogs(
    ctx: &Context,
    theme: &AppTheme,
    session: &mut Session,
    state: &mut DialogState,
) -> DialogActions {
    let mut actions = DialogActions::default();

    // Escape closes any open modal dialog cleanly.
    if state.any_open() && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        state.show_by_id = false;
        state.show_sim = false;
        state.sim_just_opened = false;
        state.show_custom_func = false;
        state.show_calc_col = false;
        state.show_trigger = false;
        state.options_sensor_id = None;
        state.show_shortcuts = false;
        state.show_quit_confirm = false;
        state.was_by_id_open = false;
        state.was_custom_func_open = false;
        state.was_calc_col_open = false;
        state.was_options_open = false;
        return actions;
    }

    let by_id_just_opened = state.show_by_id && !state.was_by_id_open;
    let calc_col_just_opened = state.show_calc_col && !state.was_calc_col_open;
    let options_just_opened = state.options_sensor_id.is_some() && !state.was_options_open;

    // 1. Connect by 6-digit ID
    if state.show_by_id {
        let mut open = true;
        Window::new("Connect PASCO Sensor by ID")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label("Enter the 6-digit ID printed on the sensor (e.g. 055-808):");
                ui.add_space(6.0);
                let resp = ui.text_edit_singleline(&mut state.serial_input);
                if by_id_just_opened {
                    resp.request_focus();
                    ctx.request_repaint();
                }
                let submit = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if (ui.button("Connect").clicked() || submit)
                        && !state.serial_input.trim().is_empty()
                    {
                        actions.connect_by_id = Some(state.serial_input.trim().to_string());
                        state.serial_input.clear();
                        state.show_by_id = false;
                    }
                    if ui.button("Cancel").clicked() {
                        state.show_by_id = false;
                    }
                });
            });
        if !open {
            state.show_by_id = false;
        }
    }

    // 2. Add Simulated Sensor (keyboard-driven: M/S/F/T/V/C, Esc to cancel)
    if state.show_sim {
        // Handle single-letter shortcuts matching the C++ PascoPlot submenu (skip opening frame).
        let mut chosen_sim: Option<SimSensorKind> = None;
        let mut open_custom = false;
        if state.sim_just_opened {
            state.sim_just_opened = false;
        } else if !ctx.wants_keyboard_input() {
            ctx.input(|i| {
                if !i.modifiers.ctrl && !i.modifiers.alt && !i.modifiers.mac_cmd {
                    if i.key_pressed(egui::Key::M) {
                        chosen_sim = Some(SimSensorKind::Motion);
                    } else if i.key_pressed(egui::Key::S) {
                        chosen_sim = Some(SimSensorKind::SmartCart);
                    } else if i.key_pressed(egui::Key::F) {
                        chosen_sim = Some(SimSensorKind::Force);
                    } else if i.key_pressed(egui::Key::T) {
                        chosen_sim = Some(SimSensorKind::Temperature);
                    } else if i.key_pressed(egui::Key::V) {
                        chosen_sim = Some(SimSensorKind::Voltage);
                    } else if i.key_pressed(egui::Key::C) {
                        open_custom = true;
                    }
                }
            });
        }

        let mut open = true;
        Window::new("Add Simulated PASCO Sensor")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label("Choose a simulated sensor preset (or press its highlighted key):");
                ui.add_space(8.0);
                for (key_hint, kind) in [
                    ("M", SimSensorKind::Motion),
                    ("S", SimSensorKind::SmartCart),
                    ("F", SimSensorKind::Force),
                    ("T", SimSensorKind::Temperature),
                    ("V", SimSensorKind::Voltage),
                ] {
                    if ui
                        .add_sized(
                            [310.0, 30.0],
                            egui::Button::new(format!("[{key_hint}]  {}", kind.label())),
                        )
                        .clicked()
                    {
                        chosen_sim = Some(kind);
                    }
                }
                ui.add_space(6.0);
                if ui
                    .add_sized(
                        [310.0, 30.0],
                        egui::Button::new("[C]  Custom Function (TI-84 style)..."),
                    )
                    .clicked()
                {
                    open_custom = true;
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Keys: M, S, F, T, V, C  ·  Esc to cancel")
                            .size(11.5)
                            .color(theme.muted),
                    );
                });
            });

        if let Some(kind) = chosen_sim {
            session.add_simulated_sensor(kind);
            state.show_sim = false;
        } else if open_custom {
            state.show_sim = false;
            state.show_custom_func = true;
            if state.custom_formula.is_empty() {
                state.custom_formula = "0.2 + 2.4x - 0.4x^2".into();
                state.custom_qty = "Distance".into();
                state.custom_unit = "m".into();
            }
        } else if !open {
            state.show_sim = false;
        }
    }

    // 3. TI-84 Custom Function Sensor (computed after `show_sim` so `M` -> `C` also auto-focuses)
    let custom_func_just_opened = state.show_custom_func && !state.was_custom_func_open;
    if state.show_custom_func {
        let mut open = true;
        Window::new("Add TI-84 Custom Function Sensor")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label(
                    "Formula in x or t (supports implicit multiplication, e.g. 5e^(-0.3x)cos(3x)):",
                );
                let formula_resp = ui.add(
                    egui::TextEdit::singleline(&mut state.custom_formula)
                        .desired_width(320.0)
                        .font(egui::TextStyle::Monospace),
                );
                if custom_func_just_opened {
                    formula_resp.request_focus();
                    ctx.request_repaint();
                }
                ui.horizontal(|ui| {
                    ui.label("Quantity:");
                    ui.add(egui::TextEdit::singleline(&mut state.custom_qty).desired_width(110.0));
                    ui.label("Unit:");
                    ui.add(egui::TextEdit::singleline(&mut state.custom_unit).desired_width(60.0));
                });

                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Presets:").size(11.5).color(theme.muted));
                    for (lbl, expr) in [
                        ("Parabola", "0.2 + 2.4x - 0.4x^2"),
                        ("Sine", "2sin(1.5x)"),
                        ("Damped", "5e^(-0.3x)cos(3x)"),
                    ] {
                        if ui.small_button(lbl).clicked() {
                            state.custom_formula = expr.into();
                        }
                    }
                });

                let validation = MathExpr::compile(&state.custom_formula);
                match &validation {
                    Ok(_) => {
                        ui.label(
                            RichText::new("✓ Valid expression")
                                .color(theme.green)
                                .size(12.0),
                        );
                    }
                    Err(e) => {
                        ui.label(RichText::new(e).color(theme.danger_color()).size(12.0));
                    }
                }

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(validation.is_ok(), egui::Button::new("Add Sensor"))
                        .clicked()
                        && session
                            .add_custom_function_sensor(
                                &state.custom_formula,
                                &state.custom_qty,
                                &state.custom_unit,
                            )
                            .is_ok()
                    {
                        state.show_custom_func = false;
                    }
                    if ui.button("Cancel").clicked() {
                        state.show_custom_func = false;
                    }
                });
            });
        if !open {
            state.show_custom_func = false;
        }
    }

    // 4. Live Calculated Columns (multi-variable sensor math)
    if state.show_calc_col {
        let mut open = true;
        Window::new("Calculated Columns (Sensor Math)")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut open)
            .show(ctx, |ui| {
                let avail: Vec<String> = session
                    .quantities
                    .iter()
                    .filter(|q| !q.is_calculated)
                    .map(|q| q.key.clone())
                    .collect();
                ui.label(
                    RichText::new(format!("Available variables: {}", avail.join(", ")))
                        .size(11.5)
                        .color(theme.muted),
                );
                ui.add_space(4.0);

                ui.horizontal(|ui| {
                    ui.label("Name:");
                    let name_resp = ui
                        .add(egui::TextEdit::singleline(&mut state.calc_name).desired_width(130.0));
                    if calc_col_just_opened {
                        name_resp.request_focus();
                        ctx.request_repaint();
                    }
                    ui.label("Unit:");
                    ui.add(egui::TextEdit::singleline(&mut state.calc_unit).desired_width(60.0));
                });
                ui.label("Formula (e.g. 0.5 * 0.25 * Velocity^2 or Voltage * Current):");
                ui.add(
                    egui::TextEdit::singleline(&mut state.calc_formula)
                        .desired_width(340.0)
                        .font(egui::TextStyle::Monospace),
                );

                let valid = MathExpr::compile_multi_var(&state.calc_formula);
                match &valid {
                    Ok(_) if !state.calc_name.trim().is_empty() => {
                        ui.label(
                            RichText::new("✓ Valid formula")
                                .color(theme.green)
                                .size(12.0),
                        );
                    }
                    Ok(_) => {
                        ui.label(
                            RichText::new("Enter a column name")
                                .color(theme.muted)
                                .size(12.0),
                        );
                    }
                    Err(e) => {
                        ui.label(RichText::new(e).color(theme.danger_color()).size(12.0));
                    }
                }

                if ui
                    .add_enabled(
                        valid.is_ok() && !state.calc_name.trim().is_empty(),
                        egui::Button::new("+ Add Calculated Column"),
                    )
                    .clicked()
                {
                    let _ = session.add_calculated_column(
                        &state.calc_name,
                        &state.calc_unit,
                        &state.calc_formula,
                    );
                    state.calc_name.clear();
                    state.calc_unit.clear();
                    state.calc_formula.clear();
                }

                if !session.calculated_columns.is_empty() {
                    ui.separator();
                    ui.label(
                        RichText::new("Active Calculated Columns")
                            .strong()
                            .size(12.0),
                    );
                    let mut to_remove = None;
                    for c in &session.calculated_columns {
                        ui.horizontal(|ui| {
                            ui.label(format!("{} ({}) = {}", c.name, c.unit, c.formula));
                            if ui.small_button("×").clicked() {
                                to_remove = Some(c.id.clone());
                            }
                        });
                    }
                    if let Some(id) = to_remove {
                        session.remove_calculated_column(&id);
                    }
                }
            });
        if !open {
            state.show_calc_col = false;
        }
    }

    // 5. Recording Triggers (Start & Stop — Time and/or Value)
    if state.show_trigger {
        let mut open = true;
        Window::new("Recording Triggers")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_min_width(340.0);

                // --- START CONDITIONS ---
                ui.label(
                    RichText::new("Start Recording")
                        .strong()
                        .size(13.5)
                        .color(theme.accent),
                );
                ui.add_space(4.0);

                ui.horizontal(|ui| {
                    if ui
                        .checkbox(&mut state.start_delay_enabled, "Delay start by:")
                        .changed()
                    {
                        if state.start_delay_enabled && state.start_delay_secs <= 0.0 {
                            state.start_delay_secs = 2.0;
                        }
                        session.trigger.start_delay_secs = if state.start_delay_enabled {
                            Some(state.start_delay_secs)
                        } else {
                            None
                        };
                    }
                    ui.add_enabled_ui(state.start_delay_enabled, |ui| {
                        if ui
                            .add(
                                egui::DragValue::new(&mut state.start_delay_secs)
                                    .range(0.1..=3600.0)
                                    .speed(0.1)
                                    .suffix(" s"),
                            )
                            .changed()
                        {
                            session.trigger.start_delay_secs = Some(state.start_delay_secs);
                        }
                    });
                });

                ui.checkbox(
                    &mut session.trigger.start_trigger_enabled,
                    "Wait for value threshold",
                );
                ui.add_enabled_ui(session.trigger.start_trigger_enabled, |ui| {
                    ui.indent("start_val_trig", |ui| {
                        ui.horizontal(|ui| {
                            ui.label("Measurement:");
                            egui::ComboBox::from_id_salt("trigger_meas")
                                .wrap_mode(egui::TextWrapMode::Extend)
                                .selected_text(format_quantity_name(&session.trigger.measurement))
                                .show_ui(ui, |ui| {
                                    for q in &session.quantities {
                                        if q.key != "time" && !q.is_calculated {
                                            ui.selectable_value(
                                                &mut session.trigger.measurement,
                                                q.key.clone(),
                                                format_quantity_name(&q.key),
                                            );
                                        }
                                    }
                                });
                        });
                        ui.horizontal(|ui| {
                            ui.label("Edge:");
                            ui.radio_value(
                                &mut session.trigger.edge,
                                TriggerEdge::Rising,
                                "Rising (≥)",
                            );
                            ui.radio_value(
                                &mut session.trigger.edge,
                                TriggerEdge::Falling,
                                "Falling (≤)",
                            );
                        });
                        let trigger_unit = session
                            .find_quantity(&session.trigger.measurement)
                            .map(|q| q.unit.clone())
                            .unwrap_or_default();
                        ui.horizontal(|ui| {
                            ui.label("Threshold:");
                            let mut drag =
                                egui::DragValue::new(&mut session.trigger.threshold).speed(0.1);
                            if !trigger_unit.is_empty() {
                                drag = drag.suffix(format!(" {trigger_unit}"));
                            }
                            ui.add(drag);
                        });
                        let (zeroed, inverted) = session.trigger_effective_modifiers();
                        let note = match (zeroed, inverted) {
                            (true, true) => "Matches displayed graph (Zeroed, ± Flipped)",
                            (true, false) => "Matches displayed graph (Zeroed)",
                            (false, true) => "Matches displayed graph (± Flipped)",
                            (false, false) => {
                                "Uses displayed value (click Zero on sensor card if offset at rest)"
                            }
                        };
                        ui.label(RichText::new(note).size(11.0).color(theme.muted));
                    });
                });

                ui.add_space(6.0);
                ui.separator();
                ui.add_space(4.0);

                // --- STOP CONDITIONS ---
                ui.label(
                    RichText::new("Stop Recording")
                        .strong()
                        .size(13.5)
                        .color(theme.accent),
                );
                ui.add_space(4.0);

                ui.horizontal(|ui| {
                    if ui
                        .checkbox(&mut state.auto_stop_enabled, "Stop after duration:")
                        .changed()
                    {
                        if state.auto_stop_enabled && state.auto_stop_secs <= 0.0 {
                            state.auto_stop_secs = 5.0;
                        }
                        session.trigger.auto_stop_secs = if state.auto_stop_enabled {
                            Some(state.auto_stop_secs)
                        } else {
                            None
                        };
                    }
                    ui.add_enabled_ui(state.auto_stop_enabled, |ui| {
                        if ui
                            .add(
                                egui::DragValue::new(&mut state.auto_stop_secs)
                                    .range(0.1..=3600.0)
                                    .speed(0.1)
                                    .suffix(" s"),
                            )
                            .changed()
                        {
                            session.trigger.auto_stop_secs = Some(state.auto_stop_secs);
                        }
                    });
                });

                ui.checkbox(
                    &mut session.trigger.stop_trigger_enabled,
                    "Stop on value threshold",
                );
                ui.add_enabled_ui(session.trigger.stop_trigger_enabled, |ui| {
                    ui.indent("stop_val_trig", |ui| {
                        ui.horizontal(|ui| {
                            ui.label("Measurement:");
                            egui::ComboBox::from_id_salt("stop_trigger_meas")
                                .wrap_mode(egui::TextWrapMode::Extend)
                                .selected_text(format_quantity_name(
                                    &session.trigger.stop_measurement,
                                ))
                                .show_ui(ui, |ui| {
                                    for q in &session.quantities {
                                        if q.key != "time" && !q.is_calculated {
                                            ui.selectable_value(
                                                &mut session.trigger.stop_measurement,
                                                q.key.clone(),
                                                format_quantity_name(&q.key),
                                            );
                                        }
                                    }
                                });
                        });
                        ui.horizontal(|ui| {
                            ui.label("Edge:");
                            ui.radio_value(
                                &mut session.trigger.stop_edge,
                                TriggerEdge::Rising,
                                "Rising (≥)",
                            );
                            ui.radio_value(
                                &mut session.trigger.stop_edge,
                                TriggerEdge::Falling,
                                "Falling (≤)",
                            );
                        });
                        let stop_unit = session
                            .find_quantity(&session.trigger.stop_measurement)
                            .map(|q| q.unit.clone())
                            .unwrap_or_default();
                        ui.horizontal(|ui| {
                            ui.label("Threshold:");
                            let mut drag =
                                egui::DragValue::new(&mut session.trigger.stop_threshold)
                                    .speed(0.1);
                            if !stop_unit.is_empty() {
                                drag = drag.suffix(format!(" {stop_unit}"));
                            }
                            ui.add(drag);
                        });
                        let (zeroed, inverted) = session.stop_trigger_effective_modifiers();
                        let note = match (zeroed, inverted) {
                            (true, true) => "Matches displayed graph (Zeroed, ± Flipped)",
                            (true, false) => "Matches displayed graph (Zeroed)",
                            (false, true) => "Matches displayed graph (± Flipped)",
                            (false, false) => "Stops when the displayed value crosses threshold",
                        };
                        ui.label(RichText::new(note).size(11.0).color(theme.muted));
                    });
                });

                ui.add_space(8.0);
                ui.separator();
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(
                            "Start waits for delay then threshold; Stop fires on whichever happens first.",
                        )
                        .size(11.0)
                        .color(theme.muted),
                    )
                    .wrap(),
                );
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            session.trigger.is_any_enabled(),
                            egui::Button::new("Clear All Triggers"),
                        )
                        .clicked()
                    {
                        session.trigger.clear_all();
                        state.start_delay_enabled = false;
                        state.auto_stop_enabled = false;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Done").clicked() {
                            state.show_trigger = false;
                        }
                    });
                });
            });
        if !open {
            state.show_trigger = false;
        }
    }

    // 6. Sensor Options (Rename, Color Swatches + Hex, Invert, Zero)
    if let Some(sid) = state.options_sensor_id.clone() {
        let mut open = true;
        Window::new("Sensor Options")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Name:");
                    let opt_resp = ui.text_edit_singleline(&mut state.options_name);
                    if options_just_opened {
                        opt_resp.request_focus();
                        ctx.request_repaint();
                    }
                });
                ui.add_space(6.0);
                ui.label("Curve Color:");
                ui.horizontal_wrapped(|ui| {
                    for swatch in theme.swatches() {
                        let (rect, resp) =
                            ui.allocate_exact_size(Vec2::splat(22.0), egui::Sense::click());
                        ui.painter().rect_filled(rect, 4.0, swatch);
                        ui.painter().rect_stroke(
                            rect,
                            4.0,
                            Stroke::new(1.0_f32, theme.border),
                            egui::StrokeKind::Inside,
                        );
                        if resp.clicked() {
                            state.options_hex = to_hex(swatch);
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Hex (#RRGGBB):");
                    ui.add(egui::TextEdit::singleline(&mut state.options_hex).desired_width(90.0));
                    if ui.small_button("Default").clicked() {
                        state.options_hex.clear();
                    }
                });

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Save").clicked() {
                        if let Some(sensor) = session.sensors.iter_mut().find(|s| s.id == sid) {
                            let trimmed = state.options_name.trim();
                            if !trimmed.is_empty() {
                                sensor.name = trimmed.to_string();
                            }
                            if state.options_hex.trim().is_empty() {
                                sensor.custom_color = None;
                            } else if parse_hex_color(&state.options_hex).is_some() {
                                sensor.custom_color = Some(state.options_hex.trim().to_string());
                            }
                        }
                        state.options_sensor_id = None;
                    }
                    if ui.button("Clear Zero Offset").clicked() {
                        session.clear_sensor_zero(&sid);
                    }
                    if ui.button("Cancel").clicked() {
                        state.options_sensor_id = None;
                    }
                });
            });
        if !open {
            state.options_sensor_id = None;
        }
    }

    // 7. Shortcuts Overlay (?)
    if state.show_shortcuts {
        let mut open = true;
        Window::new("Keyboard Shortcuts")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut open)
            .show(ctx, |ui| {
                egui::Grid::new("shortcuts_grid")
                    .num_columns(2)
                    .spacing([18.0, 6.0])
                    .show(ui, |ui| {
                        for (key, desc) in [
                            ("Space", "Start or stop recording (preserves prior runs)"),
                            ("S", "Scan for PASCO Bluetooth sensors"),
                            ("I", "Connect PASCO sensor by 6-digit ID"),
                            ("M", "Add simulated sensor"),
                            ("Y", "Add TI-84 custom function sensor"),
                            ("K", "Open live calculated columns"),
                            ("T", "Toggle data table pane"),
                            ("B / Ctrl+B", "Hide or show the Sensors sidebar"),
                            ("G", "Add synchronized graph (up to 4)"),
                            ("Esc", "Restore maximized pane to tile layout"),
                            ("P / R", "Switch between Pan and Range Select tools"),
                            ("0", "Reset all graph zoom/pan to auto-fit"),
                            (
                                "Ctrl + / - / 0",
                                "Scale entire UI in, out, or reset to 100%",
                            ),
                            ("F", "Generate 5 s of simulated data"),
                            ("C", "Clear active run data"),
                            ("E", "Export CSV"),
                            ("F1", "Open or close the User Manual window"),
                            ("?", "Toggle this shortcuts overlay"),
                            ("Q", "Quit"),
                        ] {
                            ui.label(RichText::new(key).monospace().strong().color(theme.accent));
                            ui.label(desc);
                            ui.end_row();
                        }
                    });
                ui.add_space(10.0);
                ui.separator();
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button("Open User Manual (F1)").clicked() {
                        actions.open_manual = true;
                    }
                });
            });
        if !open || actions.open_manual {
            state.show_shortcuts = false;
        }
    }

    // 8. Unsaved Quit Confirmation
    if state.show_quit_confirm {
        Window::new("Unsaved Data")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.label("You have unexported recorded data. What would you like to do?");
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button("Export CSV").clicked() {
                        actions.export_before_quit = true;
                        state.show_quit_confirm = false;
                    }
                    if ui.button("Discard & Quit").clicked() {
                        actions.confirm_quit = true;
                        state.show_quit_confirm = false;
                    }
                    if ui.button("Cancel").clicked() {
                        state.show_quit_confirm = false;
                    }
                });
            });
    }

    state.was_by_id_open = state.show_by_id;
    state.was_custom_func_open = state.show_custom_func;
    state.was_calc_col_open = state.show_calc_col;
    state.was_options_open = state.options_sensor_id.is_some();

    actions
}
