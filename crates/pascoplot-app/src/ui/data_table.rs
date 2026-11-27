//! Collapsible virtualized live data table with one-click TSV copy to clipboard.

use egui::{RichText, ScrollArea, Ui};
use pascoplot_core::{Session, format_quantity_label};

use crate::theme::AppTheme;

/// Render the active run's recorded data in a fast virtualized table.
/// Returns `true` if the user clicked the Maximize/Restore button in the header.
pub fn show_data_table(
    ui: &mut Ui,
    theme: &AppTheme,
    session: &Session,
    is_maximized: bool,
    data_font_scale: f32,
) -> bool {
    let mut toggle_maximize = false;
    let fs = data_font_scale.clamp(0.8, 2.2);
    let header_font = 12.0 * fs;
    let cell_font = 11.5 * fs;
    let header_height = (20.0 * fs).max(18.0);
    let row_height = (20.0 * fs).max(18.0);
    let time_col_w = 82.0 * fs;
    let data_col_w = 155.0 * fs;

    let run = session.active_run();
    let multi_sensor = session
        .sensors
        .iter()
        .filter(|s| session.sensor_is_plottable(s))
        .count()
        > 1;
    let all_cols: Vec<(String, String)> = session
        .sensors
        .iter()
        .filter(|s| session.sensor_is_plottable(s))
        .flat_map(|s| {
            s.measurements.iter().map(move |m| {
                let qty_lbl = format_quantity_label(&m.name, &m.unit);
                let header = if multi_sensor {
                    format!("{} · {qty_lbl}", s.name)
                } else {
                    qty_lbl
                };
                (header, format!("{}:{}", s.id, m.name))
            })
        })
        .collect();
    // Show only columns that actually have recorded values in the active run (so unpolled
    // multi-channel measurements don't fill the table with blank "—" columns).
    let recorded_cols: Vec<(String, String)> = all_cols
        .iter()
        .filter(|(_, key)| run.samples.iter().any(|smp| smp.values.contains_key(key)))
        .cloned()
        .collect();
    let cols = if recorded_cols.is_empty() {
        all_cols
    } else {
        recorded_cols
    };

    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!(
                "Data Table — {} ({} rows)",
                run.name,
                run.samples.len()
            ))
            .strong()
            .size(13.0)
            .color(theme.foreground),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let max_lbl = if is_maximized { "Restore" } else { "Max" };
            if ui.small_button(max_lbl).clicked() {
                toggle_maximize = true;
            }
            if ui.small_button("Copy TSV").clicked() {
                let mut tsv = String::from("Time (s)");
                for (h, _) in &cols {
                    tsv.push('\t');
                    tsv.push_str(h);
                }
                tsv.push('\n');
                for s in &run.samples {
                    tsv.push_str(&format!("{:.4}", s.t));
                    for (_, key) in &cols {
                        tsv.push('\t');
                        if let Some(&v) = s.values.get(key) {
                            tsv.push_str(&format!("{v:.4}"));
                        }
                    }
                    tsv.push('\n');
                }
                ui.ctx().copy_text(tsv);
            }
        });
    });
    ui.separator();

    if run.samples.is_empty() {
        ui.label(
            RichText::new("No recorded samples in active run.")
                .size(header_font)
                .color(theme.muted),
        );
        return toggle_maximize;
    }

    let total_rows = run.samples.len();
    ScrollArea::horizontal()
        .id_salt("data_table_hscroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // Sticky column header row (scrolls horizontally in lockstep with data rows)
            ui.horizontal(|ui| {
                ui.add_sized(
                    [time_col_w, header_height],
                    egui::Label::new(
                        RichText::new("Time (s)")
                            .strong()
                            .size(header_font)
                            .color(theme.foreground),
                    ),
                );
                for (header, _) in &cols {
                    ui.add_sized(
                        [data_col_w, header_height],
                        egui::Label::new(
                            RichText::new(header)
                                .strong()
                                .size(header_font)
                                .color(theme.foreground),
                        )
                        .truncate(),
                    );
                }
            });
            ui.separator();

            let table_h = ui.available_height().max(120.0);
            ScrollArea::vertical()
                .id_salt("data_table_vscroll")
                .auto_shrink([false, false])
                .max_height(table_h)
                .show_rows(ui, row_height, total_rows, |ui, range| {
                    for idx in range {
                        let s = &run.samples[idx];
                        let highlighted = session.hover_index == Some(idx);
                        ui.horizontal(|ui| {
                            let t_text = RichText::new(format!("{:.3}", s.t))
                                .monospace()
                                .size(cell_font);
                            let t_text = if highlighted {
                                t_text.color(theme.accent).strong()
                            } else {
                                t_text.color(theme.muted)
                            };
                            ui.add_sized([time_col_w, row_height], egui::Label::new(t_text));

                            for (_, key) in &cols {
                                let val_str = s
                                    .values
                                    .get(key)
                                    .map_or_else(|| "—".into(), |v| format!("{v:.4}"));
                                let vt = RichText::new(val_str).monospace().size(cell_font).color(
                                    if highlighted {
                                        theme.accent
                                    } else {
                                        theme.foreground
                                    },
                                );
                                ui.add_sized([data_col_w, row_height], egui::Label::new(vt));
                            }
                        });
                    }
                });
        });

    toggle_maximize
}
