//! Strictly-gated Omarchy Linux theme & Hyprland corner-rounding live watcher.
//!
//! Only activates when `~/.local/state/omarchy/current/theme/colors.toml` actually exists on disk.
//! On non-Omarchy Linux/Wayland desktops (GNOME, KDE, COSMIC, Sway, Niri, etc.), [`OmarchyWatcher::try_start`]
//! returns `None` immediately without spawning any background threads, watchers, or sockets.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use egui::Color32;
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::UnixStream;
use tracing::debug;

use crate::theme::{AppTheme, blend, contrast_fg, parse_hex_color};

/// Live theme update pushed from the Omarchy/Hyprland background listeners.
pub struct OmarchyWatcher {
    rx: Receiver<AppTheme>,
    _watcher: Option<RecommendedWatcher>,
    _hypr_runtime: Option<tokio::runtime::Runtime>,
}

impl OmarchyWatcher {
    /// Probe for an Omarchy theme installation; if present, load the current palette and start
    /// watching for live theme & Hyprland rounding changes.
    ///
    /// Returns `None` on non-Omarchy Linux systems (zero overhead).
    pub fn try_start(wakeup: Arc<dyn Fn() + Send + Sync>) -> Option<(AppTheme, Self)> {
        let home = std::env::var_os("HOME")?;
        let current_dir = PathBuf::from(home).join(".local/state/omarchy/current");
        let colors_path = current_dir.join("theme/colors.toml");
        if !colors_path.exists() {
            return None;
        }

        let initial_radius = query_hyprland_rounding().unwrap_or(6.0);
        let initial_theme = read_omarchy_theme(&colors_path, initial_radius)?;
        debug!("Omarchy theme detected at {}", colors_path.display());

        let (tx, rx) = mpsc::channel();
        let shared_radius = Arc::new(std::sync::Mutex::new(initial_radius));

        // 1. Watch `~/.local/state/omarchy/current` for theme switches via inotify.
        let tx_fs = tx.clone();
        let colors_fs = colors_path.clone();
        let radius_fs = Arc::clone(&shared_radius);
        let wake_fs = Arc::clone(&wakeup);

        let watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
            if res.is_ok() {
                // Brief settle delay while Omarchy swaps symlinks/files.
                std::thread::sleep(Duration::from_millis(80));
                let r = *radius_fs.lock().expect("lock poisoned");
                if let Some(theme) = read_omarchy_theme(&colors_fs, r) {
                    let _ = tx_fs.send(theme);
                    wake_fs();
                }
            }
        })
        .ok()
        .and_then(|mut w| {
            let watch_target = current_dir.parent().unwrap_or(&current_dir);
            w.watch(watch_target, RecursiveMode::Recursive).ok()?;
            Some(w)
        });

        // 2. Only if running inside Hyprland, listen on `.socket2.sock` for `configreloaded>>`.
        let hypr_runtime = if let (Ok(sig), Ok(runtime_dir)) = (
            std::env::var("HYPRLAND_INSTANCE_SIGNATURE"),
            std::env::var("XDG_RUNTIME_DIR"),
        ) && !sig.is_empty()
        {
            let sock_path = PathBuf::from(runtime_dir)
                .join("hypr")
                .join(sig)
                .join(".socket2.sock");
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .ok()
                .inspect(|rt| {
                    let tx_h = tx.clone();
                    let colors_h = colors_path.clone();
                    let radius_h = Arc::clone(&shared_radius);
                    let wake_h = Arc::clone(&wakeup);
                    rt.spawn(async move {
                        let mut backoff = Duration::from_secs(1);
                        loop {
                            match UnixStream::connect(&sock_path).await {
                                Ok(stream) => {
                                    backoff = Duration::from_secs(1);
                                    let mut lines = BufReader::new(stream).lines();
                                    while let Ok(Some(line)) = lines.next_line().await {
                                        if line.starts_with("configreloaded>>")
                                            && let Some(new_r) = query_hyprland_rounding()
                                        {
                                            *radius_h.lock().expect("lock poisoned") = new_r;
                                            if let Some(theme) =
                                                read_omarchy_theme(&colors_h, new_r)
                                            {
                                                let _ = tx_h.send(theme);
                                                wake_h();
                                            }
                                        }
                                    }
                                }
                                Err(_) => {
                                    tokio::time::sleep(backoff).await;
                                    backoff = (backoff * 2).min(Duration::from_secs(60));
                                }
                            }
                        }
                    });
                })
        } else {
            None
        };

        Some((
            initial_theme,
            Self {
                rx,
                _watcher: watcher,
                _hypr_runtime: hypr_runtime,
            },
        ))
    }

    /// Non-blocking poll for the newest theme pushed by Omarchy/Hyprland.
    pub fn poll_latest(&self) -> Option<AppTheme> {
        let mut latest = None;
        while let Ok(t) = self.rx.try_recv() {
            latest = Some(t);
        }
        latest
    }
}

/// Query Hyprland's effective `decoration:rounding` via `hyprctl -j`.
fn query_hyprland_rounding() -> Option<f32> {
    std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?;
    let output = Command::new("hyprctl")
        .args(["-j", "getoption", "decoration:rounding"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let val: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    let int_val = val.get("int")?.as_i64()?;
    if int_val >= 0 {
        Some(int_val as f32)
    } else {
        None
    }
}

/// Parse an Omarchy `colors.toml` file into an [`AppTheme`] (matching `pascoplot/src/theme.cpp`).
#[must_use]
pub fn read_omarchy_theme(path: &Path, corner_radius: f32) -> Option<AppTheme> {
    let raw = std::fs::read_to_string(path).ok()?;
    let has_light_mode_file = path.parent().is_some_and(|p| p.join("light.mode").exists());
    parse_omarchy_colors_toml(&raw, has_light_mode_file, corner_radius)
}

/// Pure parser for Omarchy `colors.toml` text (unit-testable without filesystem setup).
#[must_use]
pub fn parse_omarchy_colors_toml(
    raw: &str,
    has_light_mode_file: bool,
    corner_radius: f32,
) -> Option<AppTheme> {
    let mut colors: HashMap<String, Color32> = HashMap::new();
    let mut modes: HashMap<String, String> = HashMap::new();

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((lhs, rhs)) = trimmed.split_once('=') else {
            continue;
        };
        let key = lhs.trim().to_ascii_lowercase();
        let val_part = rhs.trim();
        // Strip quotes and trailing comments cleanly.
        let cleaned = if let Some(rest) = val_part.strip_prefix('"') {
            rest.split('"').next().unwrap_or("")
        } else if let Some(rest) = val_part.strip_prefix('\'') {
            rest.split('\'').next().unwrap_or("")
        } else {
            val_part.split('#').next().unwrap_or(val_part).trim()
        };

        if let Some(c) = parse_hex_color(cleaned) {
            colors.insert(key, c);
        } else if cleaned.eq_ignore_ascii_case("light") || cleaned.eq_ignore_ascii_case("dark") {
            modes.insert(key, cleaned.to_ascii_lowercase());
        }
    }

    if colors.is_empty() {
        return None;
    }

    // Apply Omarchy color alias fallback order.
    let aliases: &[&[&str]] = &[
        &["background", "bg", "color0"],
        &["foreground", "fg", "color7"],
        &["red", "color1"],
        &["green", "color2"],
        &["yellow", "color3"],
        &["blue", "color4"],
        &["magenta", "color5", "purple"],
        &["cyan", "color6"],
        &["muted", "color8", "dark_foreground"],
        &["selection", "selection_background", "color8", "background"],
        &["orange", "yellow"],
    ];
    for group in aliases {
        let primary = group[0];
        if !colors.contains_key(primary) {
            for &alt in &group[1..] {
                if let Some(&c) = colors.get(alt) {
                    colors.insert(primary.to_string(), c);
                    break;
                }
            }
        }
    }

    let bg = colors
        .get("background")
        .copied()
        .unwrap_or(Color32::from_rgb(0x0E, 0x0E, 0x10));
    let fg = colors
        .get("foreground")
        .copied()
        .unwrap_or(Color32::from_rgb(0xE6, 0xE6, 0xE9));

    let is_light = if let Some(m) = modes.get("mode").or_else(|| modes.get("theme_type")) {
        m == "light"
    } else if has_light_mode_file {
        true
    } else {
        (u16::from(bg.r()) + u16::from(bg.g()) + u16::from(bg.b())) > 382
    };

    let accent = colors
        .get("accent")
        .copied()
        .unwrap_or(Color32::from_rgb(0xFF, 0xD6, 0x0A));
    let red = colors
        .get("red")
        .copied()
        .unwrap_or(Color32::from_rgb(0xF7, 0x76, 0x8E));
    let green = colors
        .get("green")
        .copied()
        .unwrap_or(Color32::from_rgb(0x9E, 0xCE, 0x6A));
    let yellow = colors
        .get("yellow")
        .copied()
        .unwrap_or(Color32::from_rgb(0xE0, 0xAF, 0x68));
    let orange = colors
        .get("orange")
        .copied()
        .unwrap_or(Color32::from_rgb(0xFF, 0x9E, 0x64));
    let blue = colors
        .get("blue")
        .copied()
        .unwrap_or(Color32::from_rgb(0x7A, 0xA2, 0xF7));
    let magenta = colors
        .get("magenta")
        .copied()
        .unwrap_or(Color32::from_rgb(0xBB, 0x9A, 0xF7));
    let cyan = colors
        .get("cyan")
        .copied()
        .unwrap_or(Color32::from_rgb(0x7D, 0xCF, 0xFF));
    let border = colors
        .get("selection")
        .copied()
        .unwrap_or_else(|| blend(bg, fg, 0.2));

    let sidebar = if is_light {
        blend(bg, Color32::BLACK, 0.04)
    } else {
        blend(bg, Color32::WHITE, 0.045)
    };
    let card = if is_light {
        blend(bg, Color32::WHITE, 0.45)
    } else {
        blend(bg, Color32::WHITE, 0.075)
    };

    Some(AppTheme {
        background: bg,
        sidebar,
        card,
        border,
        foreground: fg,
        muted: Color32::from_rgba_unmultiplied(fg.r(), fg.g(), fg.b(), 160),
        grid: Color32::from_rgba_unmultiplied(fg.r(), fg.g(), fg.b(), 38),
        accent,
        accent_fg: contrast_fg(accent),
        red,
        green,
        yellow,
        orange,
        blue,
        magenta,
        cyan,
        series_palette: [accent, cyan, red, green, magenta, orange],
        is_light,
        corner_radius,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_omarchy_colors_with_aliases_and_light_detection() {
        let toml = r##"
            accent = "#7aa2f7"
            color0 = "#1a1b26"
            color7 = "#c0caf5"
            color1 = "#f7768e"
            color2 = "#9ece6a"
            color6 = "#7dcfff"
            selection_background = "#33467c"
        "##;
        let theme = parse_omarchy_colors_toml(toml, false, 8.0).unwrap();
        assert!(!theme.is_light);
        assert_eq!(theme.background, Color32::from_rgb(0x1A, 0x1B, 0x26));
        assert_eq!(theme.accent, Color32::from_rgb(0x7A, 0xA2, 0xF7));
        assert_eq!(theme.corner_radius, 8.0);

        let light = parse_omarchy_colors_toml(
            "background = \"#f5f5f5\"\nforeground = \"#111111\"",
            false,
            4.0,
        )
        .unwrap();
        assert!(light.is_light);
    }
}
