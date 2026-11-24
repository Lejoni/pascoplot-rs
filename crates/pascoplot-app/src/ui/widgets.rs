//! ArtCraft-inspired bespoke UI primitives (styled cards, toggle chips, badges, segmented buttons).

use egui::{Color32, CornerRadius, Frame, Margin, RichText, Stroke, Ui, Vec2};

use crate::theme::{AppTheme, blend};

/// Render a subtle elevated card container following [`AppTheme`].
pub fn card_frame(theme: &AppTheme) -> Frame {
    Frame::NONE
        .fill(theme.card)
        .stroke(Stroke::new(1.0_f32, theme.border))
        .corner_radius(CornerRadius::same(
            theme.corner_radius.round().clamp(0.0, 10.0) as u8,
        ))
        .inner_margin(Margin::same(10))
}

/// Render a sensor card with a colored tint & border when connected.
pub fn sensor_card_frame(theme: &AppTheme, accent: Color32, connected: bool) -> Frame {
    let fill = if connected {
        blend(
            theme.background,
            accent,
            if theme.is_light { 0.08 } else { 0.12 },
        )
    } else {
        theme.card
    };
    let border = if connected { accent } else { theme.border };
    Frame::NONE
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(CornerRadius::same(
            (theme.corner_radius * 0.8).round().clamp(0.0, 8.0) as u8,
        ))
        .inner_margin(Margin::symmetric(10, 8))
}

/// Small colored badge pill (e.g. `Sim`, `BLE`, `Derived`, `85%`, `//code.Node`).
pub fn badge_pill(ui: &mut Ui, label: &str, fg: Color32, bg: Color32, radius: f32) {
    Frame::NONE
        .fill(bg)
        .corner_radius(CornerRadius::same(
            (radius * 0.6).round().clamp(2.0, 6.0) as u8
        ))
        .inner_margin(Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(label).size(11.0).color(fg));
        });
}

/// Color-coded toggle chip (used for multi-sensor graph overlays & multi-run visibility pills).
pub fn color_chip(
    ui: &mut Ui,
    theme: &AppTheme,
    label: &str,
    dot_color: Color32,
    selected: bool,
) -> egui::Response {
    let fill = if selected {
        blend(
            theme.card,
            dot_color,
            if theme.is_light { 0.16 } else { 0.22 },
        )
    } else {
        theme.card
    };
    let stroke = if selected {
        Stroke::new(1.0_f32, dot_color)
    } else {
        Stroke::new(1.0_f32, theme.border)
    };
    let text_col = if selected {
        theme.foreground
    } else {
        theme.muted
    };

    let btn = egui::Button::new(
        RichText::new(format!("● {label}"))
            .size(12.0)
            .color(text_col),
    )
    .fill(fill)
    .stroke(stroke)
    .corner_radius(CornerRadius::same(
        (theme.corner_radius * 0.7).round().clamp(2.0, 6.0) as u8,
    ));
    ui.add(btn)
}

/// Highlighted segmented toggle button (`Pan` / `Range`, `Lock X`, sample rate options).
pub fn toggle_button(ui: &mut Ui, theme: &AppTheme, label: &str, active: bool) -> egui::Response {
    let (fill, fg, stroke) = if active {
        (
            theme.accent,
            theme.accent_fg,
            Stroke::new(1.0_f32, theme.accent),
        )
    } else {
        (
            theme.card,
            theme.foreground,
            Stroke::new(1.0_f32, theme.border),
        )
    };
    let btn = egui::Button::new(RichText::new(label).size(12.5).color(fg))
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(
            theme.corner_radius.round().clamp(0.0, 8.0) as u8,
        ));
    ui.add(btn)
}

/// Primary wide action button (e.g. `Record` / `Stop`).
pub fn primary_action_button(
    ui: &mut Ui,
    theme: &AppTheme,
    label: &str,
    danger: bool,
) -> egui::Response {
    let bg = if danger { theme.red } else { theme.accent };
    let fg = crate::theme::contrast_fg(bg);
    let btn = egui::Button::new(RichText::new(label).size(14.0).strong().color(fg))
        .fill(bg)
        .stroke(Stroke::NONE)
        .min_size(Vec2::new(ui.available_width(), 36.0))
        .corner_radius(CornerRadius::same(
            theme.corner_radius.round().clamp(0.0, 8.0) as u8,
        ));
    ui.add(btn)
}
