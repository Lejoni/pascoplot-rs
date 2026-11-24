//! Contextual control drawer for connected PASCO `//code.Node` and `//control.Node` devices.

use egui::{Color32, CornerRadius, RichText, Sense, Stroke, Ui, Vec2};
use pascoplot_ble::{BleCommand, CodeNodeAction, ControlNodeAction};
use pascoplot_core::{NodeKind, Session};
use pascorust::{
    ControlPort, Icon, LedMatrix, PowerOutChannel, PowerOutMode, ServoCommand, ServoPort,
};

use crate::theme::AppTheme;

/// Persistent UI state for the interactive `//code.Node` & `//control.Node` controls.
#[derive(Debug, Clone)]
pub struct NodeDrawerState {
    /// Editable 5×5 LED matrix state for `//code.Node`.
    pub matrix: LedMatrix,
    /// LED brightness (`0..=255`).
    pub led_intensity: u8,
    /// RGB LED color.
    pub rgb: [u8; 3],
    /// Speaker frequency (Hz).
    pub speaker_hz: u16,
    /// Text to scroll on the 5×5 display.
    pub scroll_text: String,

    /// ControlNode stepper A speed (deg/s).
    pub stepper_a_speed: f64,
    /// ControlNode stepper B speed (deg/s).
    pub stepper_b_speed: f64,
    /// ControlNode stepper acceleration (deg/s²).
    pub stepper_accel: f64,
    /// Servo 1 target angle (-90..=90 deg).
    pub servo1_angle: f64,
    /// Servo 2 target angle (-90..=90 deg).
    pub servo2_angle: f64,
    /// Power out USB A1 on/off.
    pub usb_a1: bool,
    /// Power out terminal A2 percent (-100..=100).
    pub term_a2_pct: f64,
    /// Greenhouse red % (0..=100).
    pub greenhouse_red: f64,
    /// Greenhouse blue % (0..=100).
    pub greenhouse_blue: f64,
}

impl Default for NodeDrawerState {
    fn default() -> Self {
        Self {
            matrix: LedMatrix::EMPTY,
            led_intensity: 128,
            rgb: [0, 120, 220],
            speaker_hz: 440,
            scroll_text: "HELLO".into(),
            stepper_a_speed: 360.0,
            stepper_b_speed: 360.0,
            stepper_accel: 360.0,
            servo1_angle: 0.0,
            servo2_angle: 0.0,
            usb_a1: false,
            term_a2_pct: 0.0,
            greenhouse_red: 50.0,
            greenhouse_blue: 50.0,
        }
    }
}

/// Show contextual actuator controls for any connected `//code.Node` or `//control.Node`.
pub fn show_node_drawer(
    ui: &mut Ui,
    theme: &AppTheme,
    session: &Session,
    state: &mut NodeDrawerState,
    mut send_ble: impl FnMut(BleCommand),
) {
    let nodes: Vec<(&str, &str, NodeKind)> = session
        .sensors
        .iter()
        .filter(|s| s.connected && s.node_kind != NodeKind::Standard)
        .map(|s| (s.id.as_str(), s.name.as_str(), s.node_kind))
        .collect();

    if nodes.is_empty() {
        return;
    }

    for (sensor_id, name, kind) in nodes {
        match kind {
            NodeKind::CodeNode => {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("//code.Node Controls — {name}"))
                            .strong()
                            .size(13.0),
                    );
                    if ui.button("Reset Outputs").clicked() {
                        state.matrix = LedMatrix::EMPTY;
                        send_ble(BleCommand::CodeNode {
                            sensor_id: sensor_id.into(),
                            action: CodeNodeAction::Reset,
                        });
                    }
                });
                ui.add_space(4.0);

                ui.horizontal_top(|ui| {
                    // Clickable 5x5 LED matrix
                    ui.vertical(|ui| {
                        ui.label(RichText::new("5×5 LED Array").size(11.5).color(theme.muted));
                        let cell = 18.0;
                        let gap = 3.0;
                        let total = cell * 5.0 + gap * 4.0;
                        let (rect, resp) =
                            ui.allocate_exact_size(Vec2::splat(total), Sense::click());
                        let painter = ui.painter_at(rect);

                        for y in 0..5u8 {
                            for x in 0..5u8 {
                                let cell_rect = egui::Rect::from_min_size(
                                    egui::pos2(
                                        rect.left() + f32::from(x) * (cell + gap),
                                        rect.top() + f32::from(y) * (cell + gap),
                                    ),
                                    Vec2::splat(cell),
                                );
                                let on = state.matrix.is_set(x, y);
                                let fill = if on { theme.red } else { theme.background };
                                painter.rect_filled(cell_rect, CornerRadius::same(3), fill);
                                painter.rect_stroke(
                                    cell_rect,
                                    CornerRadius::same(3),
                                    Stroke::new(1.0_f32, theme.border),
                                    egui::StrokeKind::Inside,
                                );
                                if resp.clicked()
                                    && resp
                                        .interact_pointer_pos()
                                        .is_some_and(|p| cell_rect.contains(p))
                                {
                                    if on {
                                        let _ = state.matrix.clear(x, y);
                                    } else {
                                        let _ = state.matrix.set(x, y);
                                    }
                                    send_ble(BleCommand::CodeNode {
                                        sensor_id: sensor_id.into(),
                                        action: CodeNodeAction::SetMatrix {
                                            matrix: state.matrix,
                                            intensity: state.led_intensity,
                                        },
                                    });
                                }
                            }
                        }
                    });

                    ui.add_space(12.0);

                    // Icons, RGB LED, Speaker, Scroll Text
                    ui.vertical(|ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new("Icons:").size(11.5).color(theme.muted));
                            for (label, icon) in [
                                ("Smile", Icon::Smile),
                                ("Heart", Icon::Heart),
                                ("Star", Icon::Star),
                                ("Alien", Icon::Alien),
                                ("↑", Icon::ArrowTop),
                                ("→", Icon::ArrowRight),
                            ] {
                                if ui.small_button(label).clicked() {
                                    state.matrix = icon.matrix();
                                    send_ble(BleCommand::CodeNode {
                                        sensor_id: sensor_id.into(),
                                        action: CodeNodeAction::ShowIcon {
                                            icon,
                                            intensity: state.led_intensity,
                                        },
                                    });
                                }
                            }
                        });

                        ui.horizontal(|ui| {
                            ui.label(RichText::new("RGB LED:").size(11.5).color(theme.muted));
                            let mut c = Color32::from_rgb(state.rgb[0], state.rgb[1], state.rgb[2]);
                            if ui.color_edit_button_srgba(&mut c).changed() {
                                state.rgb = [c.r(), c.g(), c.b()];
                            }
                            if ui.small_button("Apply RGB").clicked() {
                                send_ble(BleCommand::CodeNode {
                                    sensor_id: sensor_id.into(),
                                    action: CodeNodeAction::SetRgb {
                                        r: state.rgb[0],
                                        g: state.rgb[1],
                                        b: state.rgb[2],
                                    },
                                });
                            }
                            if ui.small_button("RGB Off").clicked() {
                                send_ble(BleCommand::CodeNode {
                                    sensor_id: sensor_id.into(),
                                    action: CodeNodeAction::SetRgb { r: 0, g: 0, b: 0 },
                                });
                            }
                        });

                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Speaker (Hz):").size(11.5).color(theme.muted));
                            ui.add(egui::Slider::new(&mut state.speaker_hz, 0..=4000));
                            if ui.small_button("Tone").clicked() {
                                send_ble(BleCommand::CodeNode {
                                    sensor_id: sensor_id.into(),
                                    action: CodeNodeAction::SetSound {
                                        frequency_hz: state.speaker_hz,
                                    },
                                });
                            }
                            if ui.small_button("Mute").clicked() {
                                send_ble(BleCommand::CodeNode {
                                    sensor_id: sensor_id.into(),
                                    action: CodeNodeAction::SetSound { frequency_hz: 0 },
                                });
                            }
                        });

                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Scroll:").size(11.5).color(theme.muted));
                            ui.add(
                                egui::TextEdit::singleline(&mut state.scroll_text)
                                    .desired_width(120.0),
                            );
                            if ui.small_button("Send").clicked() {
                                send_ble(BleCommand::CodeNode {
                                    sensor_id: sensor_id.into(),
                                    action: CodeNodeAction::ScrollText {
                                        text: state.scroll_text.clone(),
                                        intensity: state.led_intensity,
                                    },
                                });
                            }
                        });
                    });
                });
            }

            NodeKind::ControlNode => {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("//control.Node Controls — {name}"))
                            .strong()
                            .size(13.0),
                    );
                    if ui.button("Stop All Accessories").clicked() {
                        send_ble(BleCommand::ControlNode {
                            sensor_id: sensor_id.into(),
                            action: ControlNodeAction::Reset,
                        });
                    }
                });
                ui.add_space(4.0);

                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("Steppers (deg/s):")
                            .size(11.5)
                            .color(theme.muted),
                    );
                    ui.add(
                        egui::DragValue::new(&mut state.stepper_a_speed)
                            .prefix("A: ")
                            .range(-720.0..=720.0),
                    );
                    ui.add(
                        egui::DragValue::new(&mut state.stepper_b_speed)
                            .prefix("B: ")
                            .range(-720.0..=720.0),
                    );
                    if ui.small_button("Run Steppers").clicked() {
                        send_ble(BleCommand::ControlNode {
                            sensor_id: sensor_id.into(),
                            action: ControlNodeAction::RotateSteppers {
                                speed_a: state.stepper_a_speed,
                                accel_a: state.stepper_accel,
                                speed_b: state.stepper_b_speed,
                                accel_b: state.stepper_accel,
                            },
                        });
                    }
                    if ui.small_button("Stop Steppers").clicked() {
                        send_ble(BleCommand::ControlNode {
                            sensor_id: sensor_id.into(),
                            action: ControlNodeAction::StopSteppers {
                                accel: state.stepper_accel,
                            },
                        });
                    }
                });

                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Servos (°):").size(11.5).color(theme.muted));
                    if ui
                        .add(egui::Slider::new(&mut state.servo1_angle, -90.0..=90.0).text("S1"))
                        .drag_stopped()
                    {
                        send_ble(BleCommand::ControlNode {
                            sensor_id: sensor_id.into(),
                            action: ControlNodeAction::SetServo {
                                port: ServoPort::One,
                                command: ServoCommand::StandardAngle(state.servo1_angle),
                            },
                        });
                    }
                    if ui
                        .add(egui::Slider::new(&mut state.servo2_angle, -90.0..=90.0).text("S2"))
                        .drag_stopped()
                    {
                        send_ble(BleCommand::ControlNode {
                            sensor_id: sensor_id.into(),
                            action: ControlNodeAction::SetServo {
                                port: ServoPort::Two,
                                command: ServoCommand::StandardAngle(state.servo2_angle),
                            },
                        });
                    }
                });

                ui.horizontal_wrapped(|ui| {
                    if ui.checkbox(&mut state.usb_a1, "Power Out A1 USB").changed() {
                        send_ble(BleCommand::ControlNode {
                            sensor_id: sensor_id.into(),
                            action: ControlNodeAction::SetPowerOut {
                                port: ControlPort::A,
                                channel: PowerOutChannel::One,
                                mode: PowerOutMode::Usb(state.usb_a1),
                            },
                        });
                    }
                    if ui
                        .add(
                            egui::Slider::new(&mut state.term_a2_pct, -100.0..=100.0)
                                .text("A2 PWM %"),
                        )
                        .drag_stopped()
                    {
                        send_ble(BleCommand::ControlNode {
                            sensor_id: sensor_id.into(),
                            action: ControlNodeAction::SetPowerOut {
                                port: ControlPort::A,
                                channel: PowerOutChannel::Two,
                                mode: PowerOutMode::Terminal(state.term_a2_pct),
                            },
                        });
                    }
                    if ui.small_button("Greenhouse Light").clicked() {
                        send_ble(BleCommand::ControlNode {
                            sensor_id: sensor_id.into(),
                            action: ControlNodeAction::SetGreenhouse {
                                port: ControlPort::A,
                                red_percent: state.greenhouse_red,
                                blue_percent: state.greenhouse_blue,
                            },
                        });
                    }
                    if ui.small_button("Beep 500 Hz").clicked() {
                        send_ble(BleCommand::ControlNode {
                            sensor_id: sensor_id.into(),
                            action: ControlNodeAction::SetSound { frequency_hz: 500 },
                        });
                    }
                });
            }

            NodeKind::Standard => {}
        }
    }
}
