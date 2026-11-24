//! Collapsible virtualized live data table with one-click TSV copy to clipboard.

use egui::{RichText, ScrollArea, Ui};
use pascoplot_core::Session;

use crate::theme::AppTheme;

/// Render the active run's recorded data in a fast virtualized table.
/// Returns `true` if the user clicked the Maximize/Restore button in the header.
pub fn show_data_table(
    ui: &mut Ui,
    theme: &AppTheme,
    session: &Session,
    is_maximized: bool,
) -> bool {
    let mut toggle_maximize = false;
    let run = session.active_run();
    let cols: Vec<(String, String)> = session
        .sensors
        .iter()
        .filter(|s| s.connected)
        .flat_map(|s| {
            s.measurements.iter().map(move |m| {
                let header = if m.unit.is_empty() {
                    format!("{} · {}", s.name, m.name)
                } else {
                    format!("{} · {} ({})", s.name, m.name, m.unit)
                };
                (header, format!("{}:{}", s.id, m.name))
            })
        })
        .collect();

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
        ui.label(RichText::new("No recorded samples in active run.").color(theme.muted));
        return toggle_maximize;
    }

    // Header row
    ui.horizontal(|ui| {
        ui.add_sized(
            [82.0, 20.0],
            egui::Label::new(
                RichText::new("Time (s)")
                    .strong()
                    .size(12.0)
                    .color(theme.foreground),
            ),
        );
        for (header, _) in &cols {
            ui.add_sized(
                [140.0, 20.0],
                egui::Label::new(
                    RichText::new(header)
                        .strong()
                        .size(12.0)
                        .color(theme.foreground),
                )
                .truncate(),
            );
        }
    });
    ui.separator();

    let row_height = 20.0;
    let total_rows = run.samples.len();
    let table_h = ui.available_height().max(120.0);
    ScrollArea::both()
        .id_salt("data_table_scroll")
        .auto_shrink([false, false])
        .max_height(table_h)
        .show_rows(ui, row_height, total_rows, |ui, range| {
            for idx in range {
                let s = &run.samples[idx];
                let highlighted = session.hover_index == Some(idx);
                ui.horizontal(|ui| {
                    let t_text = RichText::new(format!("{:.3}", s.t)).monospace().size(11.5);
                    let t_text = if highlighted {
                        t_text.color(theme.accent).strong()
                    } else {
                        t_text.color(theme.muted)
                    };
                    ui.add_sized([82.0, row_height], egui::Label::new(t_text));

                    for (_, key) in &cols {
                        let val_str = s
                            .values
                            .get(key)
                            .map_or_else(|| "—".into(), |v| format!("{v:.4}"));
                        let vt =
                            RichText::new(val_str)
                                .monospace()
                                .size(11.5)
                                .color(if highlighted {
                                    theme.accent
                                } else {
                                    theme.foreground
                                });
                        ui.add_sized([140.0, row_height], egui::Label::new(vt));
                    }
                });
            }
        });

    toggle_maximize
}
