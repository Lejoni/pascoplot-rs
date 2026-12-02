//! Cross-platform ArtCraft-style design-token theming (`AppTheme`) with strictly-gated Omarchy
//! and Hyprland live synchronization on Linux.

use egui::{Color32, CornerRadius, Stroke, Visuals};
use pascoplot_core::io::ExportStyle;
use serde::{Deserialize, Serialize};

#[cfg(target_os = "linux")]
pub mod omarchy;

/// User theme selection mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ThemePreference {
    /// Follow Omarchy live theme when present on Linux; otherwise follow OS Dark/Light mode.
    #[default]
    Auto,
    /// Built-in dark laboratory theme.
    Dark,
    /// Built-in light theme (great for classroom projectors and screenshots).
    Light,
}

impl ThemePreference {
    /// Short label for UI segmented toggle.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }
}

/// Complete design-token palette consumed by `egui` visuals, custom widgets, and `PlotCanvas`.
#[derive(Debug, Clone, PartialEq)]
pub struct AppTheme {
    /// Primary canvas / window background.
    pub background: Color32,
    /// Left sidebar surface.
    pub sidebar: Color32,
    /// Elevated graph/sensor card surface.
    pub card: Color32,
    /// Subtle hairline border color.
    pub border: Color32,
    /// Primary readable foreground text.
    pub foreground: Color32,
    /// Muted secondary text / tick labels.
    pub muted: Color32,
    /// Subtle plot gridlines.
    pub grid: Color32,
    /// Primary highlight accent.
    pub accent: Color32,
    /// Contrast-checked foreground on top of `accent` (black or white).
    pub accent_fg: Color32,
    /// Semantic status colors.
    pub red: Color32,
    /// Green status / connected indicator.
    pub green: Color32,
    /// Yellow highlight.
    pub yellow: Color32,
    /// Orange accent.
    pub orange: Color32,
    /// Blue accent.
    pub blue: Color32,
    /// Magenta accent.
    pub magenta: Color32,
    /// Cyan accent.
    pub cyan: Color32,
    /// Ordered 6-color series palette.
    pub series_palette: [Color32; 6],
    /// Whether this theme is light mode.
    pub is_light: bool,
    /// Corner radius in logical pixels (defaults to `6.0`; follows Hyprland rounding when active).
    pub corner_radius: f32,
}

impl AppTheme {
    /// Built-in modern dark laboratory theme (inspired by Tokyo Night / PascoPlot).
    #[must_use]
    pub fn built_in_dark() -> Self {
        let accent = Color32::from_rgb(0x7A, 0xA2, 0xF7);
        let cyan = Color32::from_rgb(0x7D, 0xCF, 0xFF);
        let red = Color32::from_rgb(0xF7, 0x76, 0x8E);
        let green = Color32::from_rgb(0x9E, 0xCE, 0x6A);
        let magenta = Color32::from_rgb(0xBB, 0x9A, 0xF7);
        let orange = Color32::from_rgb(0xFF, 0x9E, 0x64);
        let yellow = Color32::from_rgb(0xE0, 0xAF, 0x68);
        let bg = Color32::from_rgb(0x13, 0x15, 0x1F);
        let fg = Color32::from_rgb(0xE4, 0xE7, 0xF0);
        Self {
            background: bg,
            sidebar: Color32::from_rgb(0x18, 0x1B, 0x28),
            card: Color32::from_rgb(0x1C, 0x20, 0x30),
            border: Color32::from_rgb(0x32, 0x38, 0x52),
            foreground: fg,
            muted: Color32::from_rgba_unmultiplied(fg.r(), fg.g(), fg.b(), 160),
            grid: Color32::from_rgba_unmultiplied(fg.r(), fg.g(), fg.b(), 36),
            accent,
            accent_fg: contrast_fg(accent),
            red,
            green,
            yellow,
            orange,
            blue: accent,
            magenta,
            cyan,
            series_palette: [accent, cyan, red, green, magenta, orange],
            is_light: false,
            corner_radius: 6.0,
        }
    }

    /// Built-in crisp light theme (ideal for projectors & lab reports).
    #[must_use]
    pub fn built_in_light() -> Self {
        let accent = Color32::from_rgb(0x25, 0x63, 0xEB);
        let cyan = Color32::from_rgb(0x08, 0x91, 0xB2);
        let red = Color32::from_rgb(0xDC, 0x26, 0x26);
        let green = Color32::from_rgb(0x16, 0xA3, 0x4A);
        let magenta = Color32::from_rgb(0x93, 0x33, 0xEA);
        let orange = Color32::from_rgb(0xEA, 0x58, 0x0C);
        let yellow = Color32::from_rgb(0xCA, 0x8A, 0x04);
        let bg = Color32::from_rgb(0xF6, 0xF7, 0xFA);
        let fg = Color32::from_rgb(0x18, 0x1A, 0x24);
        Self {
            background: bg,
            sidebar: Color32::from_rgb(0xEC, 0xEF, 0xF5),
            card: Color32::from_rgb(0xFF, 0xFF, 0xFF),
            border: Color32::from_rgb(0xD2, 0xD7, 0xE5),
            foreground: fg,
            muted: Color32::from_rgba_unmultiplied(fg.r(), fg.g(), fg.b(), 165),
            grid: Color32::from_rgba_unmultiplied(fg.r(), fg.g(), fg.b(), 32),
            accent,
            accent_fg: contrast_fg(accent),
            red,
            green,
            yellow,
            orange,
            blue: accent,
            magenta,
            cyan,
            series_palette: [accent, cyan, red, green, magenta, orange],
            is_light: true,
            corner_radius: 6.0,
        }
    }

    /// Resolve series color from optional `#RRGGBB` override or default palette index.
    #[must_use]
    pub fn series_color(&self, color_index: usize, custom_hex: Option<&str>) -> Color32 {
        if let Some(hex) = custom_hex
            && let Some(c) = parse_hex_color(hex)
        {
            return c;
        }
        self.series_palette[color_index % self.series_palette.len()]
    }

    /// Semantic amber/yellow caution color for status warnings (e.g. near BLE bandwidth limit).
    ///
    /// Preserves `self.yellow` when it genuinely has a yellow/amber hue (matching normal Omarchy
    /// palettes like Catppuccin, Nord, or Gruvbox), and falls back to a contrast-appropriate amber
    /// when a stylized theme remaps `yellow` to another hue (e.g. `matte-black` crimson or
    /// `hackerman` cyan).
    #[must_use]
    pub fn warning_color(&self) -> Color32 {
        let (h, s, _) = rgb_to_hsl(self.yellow);
        if s >= 0.25 && (25.0..=72.0).contains(&h) {
            self.yellow
        } else if self.is_light {
            Color32::from_rgb(0xB4, 0x69, 0x0E)
        } else {
            Color32::from_rgb(0xE8, 0xB8, 0x38)
        }
    }

    /// Semantic red danger/error color for high-risk warnings and error banners.
    ///
    /// Preserves `self.red` when it genuinely has a red hue, and falls back to a contrast-appropriate
    /// red when a stylized theme remaps `red` to another hue (e.g. green or blue).
    #[must_use]
    pub fn danger_color(&self) -> Color32 {
        let (h, s, _) = rgb_to_hsl(self.red);
        if s >= 0.25 && !(20.0..=335.0).contains(&h) {
            self.red
        } else if self.is_light {
            Color32::from_rgb(0xC9, 0x2A, 0x2A)
        } else {
            Color32::from_rgb(0xF0, 0x60, 0x60)
        }
    }

    /// Curated color swatches for the Sensor Options picker.
    #[must_use]
    pub fn swatches(&self) -> Vec<Color32> {
        vec![
            self.accent,
            self.cyan,
            self.red,
            self.green,
            self.magenta,
            self.orange,
            self.blue,
            self.yellow,
            Color32::from_rgb(0xFF, 0x5D, 0xA2),
            Color32::from_rgb(0x00, 0xE5, 0xFF),
            Color32::from_rgb(0x76, 0xFF, 0x03),
            if self.is_light {
                Color32::from_rgb(0x1F, 0x29, 0x37)
            } else {
                Color32::WHITE
            },
        ]
    }

    /// Convert to [`ExportStyle`] for SVG/PNG lab-report figure export.
    #[must_use]
    pub fn to_export_style(&self, plot_font_scale: f32) -> ExportStyle {
        ExportStyle {
            bg: to_hex(self.card),
            grid: to_hex(blend(self.card, self.foreground, 0.16)),
            text: to_hex(self.foreground),
            muted: to_hex(blend(self.card, self.foreground, 0.58)),
            palette: self.series_palette.iter().map(|&c| to_hex(c)).collect(),
            font_scale: plot_font_scale.clamp(0.8, 2.2),
        }
    }

    /// Apply this `AppTheme` cleanly to `egui::Context`.
    pub fn apply_to_egui(&self, ctx: &egui::Context) {
        let mut visuals = if self.is_light {
            Visuals::light()
        } else {
            Visuals::dark()
        };
        let r = CornerRadius::same(self.corner_radius.round().clamp(0.0, 12.0) as u8);

        visuals.panel_fill = self.background;
        visuals.window_fill = self.card;
        visuals.extreme_bg_color = self.background;
        visuals.faint_bg_color = self.sidebar;
        visuals.override_text_color = Some(self.foreground);
        visuals.selection.bg_fill = self.accent.linear_multiply(0.35);
        visuals.selection.stroke = Stroke::new(1.0_f32, self.accent);
        visuals.window_corner_radius = r;
        visuals.window_stroke = Stroke::new(1.0_f32, self.border);

        visuals.widgets.noninteractive.bg_fill = self.card;
        visuals.widgets.noninteractive.weak_bg_fill = self.sidebar;
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, self.border);
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, self.foreground);
        visuals.widgets.noninteractive.corner_radius = r;

        visuals.widgets.inactive.bg_fill = if self.is_light {
            blend(self.card, self.foreground, 0.06)
        } else {
            blend(self.card, self.foreground, 0.09)
        };
        visuals.widgets.inactive.weak_bg_fill = visuals.widgets.inactive.bg_fill;
        visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, self.border);
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, self.foreground);
        visuals.widgets.inactive.corner_radius = r;

        visuals.widgets.hovered.bg_fill = blend(self.card, self.accent, 0.22);
        visuals.widgets.hovered.weak_bg_fill = visuals.widgets.hovered.bg_fill;
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, self.accent);
        visuals.widgets.hovered.fg_stroke = Stroke::new(1.2_f32, self.foreground);
        visuals.widgets.hovered.corner_radius = r;

        visuals.widgets.active.bg_fill = blend(self.card, self.accent, 0.35);
        visuals.widgets.active.weak_bg_fill = visuals.widgets.active.bg_fill;
        visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, self.accent);
        // NOTE: egui's `RichText::strong()` uses `widgets.active.fg_stroke.color`!
        // Keep it `self.foreground` so bold labels & table headers always have crisp contrast.
        visuals.widgets.active.fg_stroke = Stroke::new(1.5_f32, self.foreground);
        visuals.widgets.active.corner_radius = r;

        visuals.widgets.open.bg_fill = self.card;
        visuals.widgets.open.weak_bg_fill = self.card;
        visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, self.accent);
        visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, self.foreground);
        visuals.widgets.open.corner_radius = r;

        ctx.set_theme(if self.is_light {
            egui::ThemePreference::Light
        } else {
            egui::ThemePreference::Dark
        });
        ctx.set_visuals(visuals);
    }
}

/// Parse `#RRGGBB` hex string into [`Color32`].
#[must_use]
pub fn parse_hex_color(s: &str) -> Option<Color32> {
    let hex = s.trim().strip_prefix('#')?;
    if hex.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some(Color32::from_rgb(r, g, b))
}

/// Format [`Color32`] as `#RRGGBB`.
#[must_use]
pub fn to_hex(c: Color32) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b())
}

/// Linear RGB blend between two opaque colors.
#[must_use]
pub fn blend(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    Color32::from_rgb(
        (f32::from(a.r()) * inv + f32::from(b.r()) * t).round() as u8,
        (f32::from(a.g()) * inv + f32::from(b.g()) * t).round() as u8,
        (f32::from(a.b()) * inv + f32::from(b.b()) * t).round() as u8,
    )
}

/// WCAG relative luminance contrast foreground (black or white).
#[must_use]
pub fn contrast_fg(bg: Color32) -> Color32 {
    let lin = |u: u8| {
        let v = f64::from(u) / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    let lum = 0.2126 * lin(bg.r()) + 0.7152 * lin(bg.g()) + 0.0722 * lin(bg.b());
    if lum > 0.179 {
        Color32::BLACK
    } else {
        Color32::WHITE
    }
}

/// Convert an opaque sRGB [`Color32`] to `(hue_deg [0, 360), sat [0, 1], light [0, 1])`.
fn rgb_to_hsl(c: Color32) -> (f32, f32, f32) {
    let r = f32::from(c.r()) / 255.0;
    let g = f32::from(c.g()) / 255.0;
    let b = f32::from(c.b()) / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) * 0.5;
    let d = max - min;
    if d <= 1e-6 {
        return (0.0, 0.0, l);
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs());
    let mut h = if (max - r).abs() <= 1e-6 {
        ((g - b) / d) % 6.0
    } else if (max - g).abs() <= 1e-6 {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    h *= 60.0;
    if h < 0.0 {
        h += 360.0;
    }
    (h, s, l)
}

#[cfg(test)]
mod tests {
    use super::{AppTheme, Color32, parse_hex_color};

    #[test]
    fn semantic_warning_and_danger_preserve_normal_themes_and_fix_stylized_palettes() {
        let dark = AppTheme::built_in_dark();
        assert_eq!(dark.warning_color(), dark.yellow);
        assert_eq!(dark.danger_color(), dark.red);

        let light = AppTheme::built_in_light();
        assert_eq!(light.warning_color(), light.yellow);
        assert_eq!(light.danger_color(), light.red);

        // Omarchy matte-black remaps yellow to crimson (#b91c1c) while red is coral (#D35F5F).
        let mut matte_black = AppTheme::built_in_dark();
        matte_black.red = parse_hex_color("#D35F5F").unwrap();
        matte_black.yellow = parse_hex_color("#b91c1c").unwrap();
        assert_eq!(matte_black.danger_color(), matte_black.red);
        assert_eq!(
            matte_black.warning_color(),
            Color32::from_rgb(0xE8, 0xB8, 0x38)
        );

        // Omarchy hackerman remaps both red (green) and yellow (cyan).
        let mut hackerman = AppTheme::built_in_dark();
        hackerman.red = parse_hex_color("#50f872").unwrap();
        hackerman.yellow = parse_hex_color("#50f7d4").unwrap();
        assert_eq!(
            hackerman.danger_color(),
            Color32::from_rgb(0xF0, 0x60, 0x60)
        );
        assert_eq!(
            hackerman.warning_color(),
            Color32::from_rgb(0xE8, 0xB8, 0x38)
        );
    }
}
