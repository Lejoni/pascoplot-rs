//! Toggleable, immediately-flushed BLE diagnostic file logger for troubleshooting real PASCO
//! wireless hardware in the field (GATT dumps, battery probes, notification traces, latency/Hz
//! telemetry, keepalives, and disconnect errors).

use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

struct InnerState {
    file: Option<File>,
    path: Option<PathBuf>,
    started: Instant,
}

/// Thread-safe, zero-overhead-when-disabled BLE diagnostic logger.
pub struct BleDiagLogger {
    enabled: AtomicBool,
    inner: Mutex<InnerState>,
}

impl Default for BleDiagLogger {
    fn default() -> Self {
        Self::new()
    }
}

impl BleDiagLogger {
    /// Create a new logger (disabled by default).
    #[must_use]
    pub fn new() -> Self {
        Self {
            enabled: AtomicBool::new(false),
            inner: Mutex::new(InnerState {
                file: None,
                path: None,
                started: Instant::now(),
            }),
        }
    }

    /// Resolve the standard cross-platform directory for BLE diagnostic logs:
    /// - Linux: `$XDG_DATA_HOME/pascoplot/logs` or `~/.local/share/pascoplot/logs`
    /// - macOS: `~/Library/Application Support/PascoPlot/logs`
    /// - Windows: `%LOCALAPPDATA%\PascoPlot\logs` (fallback `%APPDATA%\PascoPlot\logs`)
    #[must_use]
    pub fn default_log_dir() -> Option<PathBuf> {
        #[cfg(target_os = "windows")]
        {
            std::env::var_os("LOCALAPPDATA")
                .filter(|v| !v.is_empty())
                .or_else(|| std::env::var_os("APPDATA").filter(|v| !v.is_empty()))
                .map(PathBuf::from)
                .map(|p| p.join("PascoPlot").join("logs"))
        }
        #[cfg(target_os = "macos")]
        {
            std::env::var_os("HOME").map(PathBuf::from).map(|p| {
                p.join("Library")
                    .join("Application Support")
                    .join("PascoPlot")
                    .join("logs")
            })
        }
        #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
        {
            let base = std::env::var_os("XDG_DATA_HOME")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .or_else(|| {
                    std::env::var_os("HOME")
                        .map(PathBuf::from)
                        .map(|h| h.join(".local").join("share"))
                })?;
            Some(base.join("pascoplot").join("logs"))
        }
    }

    /// Returns whether diagnostic logging is currently enabled.
    #[must_use]
    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    /// Return the currently open log file path, if logging is active.
    #[must_use]
    pub fn current_path(&self) -> Option<PathBuf> {
        self.inner.lock().ok().and_then(|guard| guard.path.clone())
    }

    /// Enable or disable file logging. When enabled, opens a fresh timestamped `.log` file and
    /// writes a session header; returns the active log path (or `None` when disabled).
    pub fn set_enabled(&self, enable: bool) -> Result<Option<PathBuf>, String> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| "BLE logger mutex poisoned".to_string())?;

        if !enable {
            if let Some(file) = guard.file.as_mut() {
                let ts = format_utc_hms_ms();
                let _ = writeln!(file, "[{ts}] [LOG] --- BLE diagnostic logging disabled ---");
                let _ = file.flush();
            }
            guard.file = None;
            guard.path = None;
            self.enabled.store(false, Ordering::SeqCst);
            return Ok(None);
        }

        if self.enabled.load(Ordering::SeqCst)
            && let Some(existing) = guard.path.clone()
        {
            return Ok(Some(existing));
        }

        let dir = Self::default_log_dir()
            .ok_or_else(|| "Could not resolve OS log directory".to_string())?;
        fs::create_dir_all(&dir)
            .map_err(|e| format!("Failed to create log directory {}: {e}", dir.display()))?;

        let filename = format!("ble-{}.log", format_utc_filename_stamp());
        let path = dir.join(filename);
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|e| format!("Failed to open BLE log file {}: {e}", path.display()))?;

        let now_str = format_utc_iso();
        let _ = writeln!(
            file,
            "============================================================"
        );
        let _ = writeln!(file, "PascoPlot BLE Diagnostic Log");
        let _ = writeln!(file, "Started (UTC): {now_str}");
        let _ = writeln!(
            file,
            "Platform: {} / {}",
            std::env::consts::OS,
            std::env::consts::ARCH
        );
        let _ = writeln!(file, "Log file: {}", path.display());
        let _ = writeln!(
            file,
            "============================================================"
        );
        let _ = file.flush();

        guard.file = Some(file);
        guard.path = Some(path.clone());
        guard.started = Instant::now();
        self.enabled.store(true, Ordering::SeqCst);

        Ok(Some(path))
    }

    /// Write one timestamped line to the active BLE diagnostic log and flush immediately.
    /// Does nothing when logging is disabled.
    pub fn log(&self, category: &str, message: &str) {
        if !self.enabled.load(Ordering::Relaxed) {
            return;
        }
        let Ok(mut guard) = self.inner.lock() else {
            return;
        };
        let elapsed = guard.started.elapsed().as_secs_f64();
        let ts = format_utc_hms_ms();
        if let Some(file) = guard.file.as_mut() {
            let _ = writeln!(file, "[{ts}] [+{elapsed:8.3}s] [{category}] {message}");
            let _ = file.flush();
        }
    }
}

/// Format raw bytes as uppercase space-separated hex (e.g. `"C0 00 05 1A FF"`).
#[must_use]
pub fn format_hex(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return "<empty>".into();
    }
    let mut out = String::with_capacity(bytes.len() * 3);
    for (i, b) in bytes.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        let _ = write!(out, "{b:02X}");
    }
    out
}

/// Render printable ASCII preview if all non-zero bytes look like UTF-8 text.
#[must_use]
pub fn printable_utf8_preview(bytes: &[u8]) -> Option<String> {
    let trimmed = bytes
        .iter()
        .copied()
        .take_while(|&b| b != 0)
        .collect::<Vec<u8>>();
    if trimmed.is_empty() {
        return None;
    }
    let s = std::str::from_utf8(&trimmed).ok()?;
    if s.chars()
        .all(|c| c.is_ascii_graphic() || c == ' ' || c == '\t')
    {
        Some(s.to_string())
    } else {
        None
    }
}

fn unix_now_parts() -> (u64, u32) {
    let dur = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    (dur.as_secs(), dur.subsec_millis())
}

/// Convert Unix epoch seconds to `(year, month, day, hour, minute, second)` in UTC.
/// Uses Howard Hinnant's civil-from-days algorithm (zero external dependencies).
fn utc_civil_from_unix(secs: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = (secs / 86_400) as i64;
    let rem = (secs % 86_400) as u32;
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    let second = rem % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);

    (year, m as u32, d as u32, hour, minute, second)
}

fn format_utc_filename_stamp() -> String {
    let (secs, _) = unix_now_parts();
    let (y, mo, d, h, mi, s) = utc_civil_from_unix(secs);
    format!("{y:04}{mo:02}{d:02}-{h:02}{mi:02}{s:02}")
}

fn format_utc_iso() -> String {
    let (secs, _) = unix_now_parts();
    let (y, mo, d, h, mi, s) = utc_civil_from_unix(secs);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
}

fn format_utc_hms_ms() -> String {
    let (secs, ms) = unix_now_parts();
    let (_, _, _, h, mi, s) = utc_civil_from_unix(secs);
    format!("{h:02}:{mi:02}:{s:02}.{ms:03}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_conversion_and_hex_formatting_are_accurate() {
        assert_eq!(utc_civil_from_unix(0), (1970, 1, 1, 0, 0, 0));
        assert_eq!(
            utc_civil_from_unix(1_700_000_000),
            (2023, 11, 14, 22, 13, 20)
        );
        assert_eq!(format_hex(&[0xC0, 0x00, 0x05]), "C0 00 05");
        assert_eq!(printable_utf8_preview(b"PASCO\0"), Some("PASCO".into()));
        assert_eq!(printable_utf8_preview(&[0x01, 0xFF]), None);
    }
}
