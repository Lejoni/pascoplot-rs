//! Persistent per-user UI preferences (UI zoom, independent graph font scale, theme mode).

use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::theme::ThemePreference;

/// Clamped bounds for whole-UI zoom (`egui::Context::zoom_factor`).
pub const MIN_UI_ZOOM: f32 = 0.5;
/// Maximum persisted whole-UI zoom.
pub const MAX_UI_ZOOM: f32 = 3.0;

/// Minimum independent graph/plot text scale multiplier (`80%`).
pub const MIN_PLOT_FONT_SCALE: f32 = 0.8;
/// Maximum independent graph/plot text scale multiplier (`220%`).
pub const MAX_PLOT_FONT_SCALE: f32 = 2.2;

fn default_one() -> f32 {
    1.0
}

fn default_true() -> bool {
    true
}

/// Cross-platform user preferences persisted to the OS config directory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UserSettings {
    /// Whole-UI zoom factor (`Ctrl +` / `Ctrl -` / `Ctrl 0`), default `1.0`.
    #[serde(default = "default_one")]
    pub ui_zoom: f32,
    /// Independent font scale multiplier for plot axes, top-right readout, and calculations
    /// below graphs (ideal for classroom projectors without enlarging buttons/sidebars).
    #[serde(default = "default_one")]
    pub plot_font_scale: f32,
    /// Selected theme mode (`Auto` / `Dark` / `Light`).
    #[serde(default)]
    pub theme_pref: ThemePreference,
    /// Whether the left Sensors sidebar is currently visible (`B` / `Ctrl+B` toggles).
    #[serde(default = "default_true")]
    pub show_sidebar: bool,
    /// Whether BLE diagnostic file logging is enabled (off by default).
    #[serde(default)]
    pub ble_logging: bool,
    /// Last directory used in Save / Open / Export file dialogs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_directory: Option<PathBuf>,
}

impl Default for UserSettings {
    fn default() -> Self {
        Self {
            ui_zoom: 1.0,
            plot_font_scale: 1.0,
            theme_pref: ThemePreference::Auto,
            show_sidebar: true,
            ble_logging: false,
            last_directory: None,
        }
    }
}

impl UserSettings {
    /// Return a sanitized copy with scale values clamped to sensible ranges.
    #[must_use]
    pub fn sanitized(mut self) -> Self {
        self.ui_zoom = if self.ui_zoom.is_finite() {
            self.ui_zoom.clamp(MIN_UI_ZOOM, MAX_UI_ZOOM)
        } else {
            1.0
        };
        self.plot_font_scale = if self.plot_font_scale.is_finite() {
            self.plot_font_scale
                .clamp(MIN_PLOT_FONT_SCALE, MAX_PLOT_FONT_SCALE)
        } else {
            1.0
        };
        self
    }

    /// Resolve the standard per-OS settings file path:
    /// - Linux: `$XDG_CONFIG_HOME/pascoplot/settings.json` or `~/.config/pascoplot/settings.json`
    /// - macOS: `~/Library/Application Support/PascoPlot/settings.json`
    /// - Windows: `%APPDATA%\PascoPlot\settings.json`
    #[must_use]
    pub fn config_path() -> Option<PathBuf> {
        #[cfg(target_os = "windows")]
        {
            std::env::var_os("APPDATA")
                .map(PathBuf::from)
                .map(|p| p.join("PascoPlot").join("settings.json"))
        }
        #[cfg(target_os = "macos")]
        {
            std::env::var_os("HOME").map(PathBuf::from).map(|p| {
                p.join("Library")
                    .join("Application Support")
                    .join("PascoPlot")
                    .join("settings.json")
            })
        }
        #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
        {
            let base = std::env::var_os("XDG_CONFIG_HOME")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .or_else(|| {
                    std::env::var_os("HOME")
                        .map(PathBuf::from)
                        .map(|h| h.join(".config"))
                })?;
            Some(base.join("pascoplot").join("settings.json"))
        }
    }

    /// Load user settings from disk, falling back to defaults if absent or unreadable.
    #[must_use]
    pub fn load() -> Self {
        let Some(path) = Self::config_path() else {
            return Self::default();
        };
        let Ok(raw) = fs::read_to_string(&path) else {
            return Self::default();
        };
        serde_json::from_str::<Self>(&raw)
            .map(Self::sanitized)
            .unwrap_or_default()
    }

    /// Persist settings atomically (best-effort; silently ignores unwritable config dirs).
    pub fn save(&self) {
        let Some(path) = Self::config_path() else {
            return;
        };
        let Some(parent) = path.parent() else {
            return;
        };
        if fs::create_dir_all(parent).is_err() {
            return;
        }
        let Ok(json) = serde_json::to_string_pretty(&self.clone().sanitized()) else {
            return;
        };
        let tmp = parent.join(format!(".settings.json.tmp.{}", std::process::id()));
        if fs::write(&tmp, json.as_bytes()).is_ok() {
            let _ = fs::rename(&tmp, &path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_clamp() {
        let raw = r#"{"ui_zoom": 1.3, "plot_font_scale": 9.9, "theme_pref": "Light"}"#;
        let parsed = serde_json::from_str::<UserSettings>(raw)
            .unwrap()
            .sanitized();
        assert!((parsed.ui_zoom - 1.3).abs() < 1e-6);
        assert!((parsed.plot_font_scale - MAX_PLOT_FONT_SCALE).abs() < 1e-6);
        assert_eq!(parsed.theme_pref, ThemePreference::Light);
        assert!(!parsed.ble_logging);
        assert_eq!(parsed.last_directory, None);

        let with_dir = r#"{"last_directory": "/tmp/labs"}"#;
        let parsed2 = serde_json::from_str::<UserSettings>(with_dir)
            .unwrap()
            .sanitized();
        assert_eq!(parsed2.last_directory, Some(PathBuf::from("/tmp/labs")));
    }
}
