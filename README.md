# PascoPlot (`pascoplot-rs`)

A standalone, pure-Rust, cross-platform wireless sensor plotter for **PASCO Scientific** BLE sensors — targeting **Modern Linux (Wayland), Windows, and macOS** with **zero Python or Qt dependencies**.

Powered directly by [`pascorust`](../pascorust) for native BLE communication and built with the **ArtCraft UI pattern** (`egui` + `eframe` + `wgpu` + custom GPU-accelerated `PlotCanvas`).

## Features

- **Native Cross-Platform PASCO BLE**: Direct in-process BLE scanning and concurrent multi-sensor streaming (5 / 10 / 20 / 50 / 100 Hz) with GATT Battery Level display via `pascorust` + `btleplug`.
- **Synchronized Multi-Graph Plotting (1–4 Graphs)**:
  - Arbitrary X and Y quantities, same-type multi-sensor overlay toggle chips, live top-right readouts, synchronized crosshairs.
  - **Pan (`P`)** & **Range Select (`R` / `Shift`+drag)** tools, pointer-centered scroll zoom (`Shift` X-only, `Ctrl` Y-only), **direct drag on X/Y axis scale numbers**, `Lock X` / `Lock Y`, and `0` / double-click auto-fit.
- **Multi-Run Recording & Comparison**: Starting a new recording preserves previous runs (`Run 1`, `Run 2`, ...) so trials can be toggled and compared directly on the same graphs.
- **Built-in Simulation & TI-84 Custom Functions (`M` / `Y`)**: 5 simulated PASCO sensors (`motion`, `smart_cart`, `force`, `temperature`, `voltage`) plus TI-84 expressions (`5e^(-0.3x)cos(3x)`, implicit multiplication) and `+5 s` burst generation (`F`).
- **Live Calculated Columns (`K`)**: Define derived formulas referencing real sensor quantities (e.g. `0.5 * 0.25 * Velocity^2`, `Voltage * Current`).
- **Recording Triggers & Auto-Stop**: Arm start triggers on rising/falling threshold crossings and configure automatic stop durations.
- **Curve Analysis, Kinematics & Signal Processing**:
  - Exact 3-point Lagrange 1st & 2nd derivatives for non-uniform BLE timestamps.
  - Optional Moving Average (3/5) and Savitzky–Golay (5/7) smoothing.
  - **Stats**, **LinReg**, **QuadReg**, **ExpReg**, **PowerReg**, **SineReg** ($a\sin(bx+c)+d$), **Inverse** ($a/x+b$), **Inverse²** ($a/x^2+b$), **Integral** ($\int y\,dx$ shaded), **Instantaneous Tangent Slope**, and **FFT Frequency Spectrum**.
- **Dynamic Tiling & Tabbed Workspace**: One-click layout presets (**Stack**, **Columns**, **Grid**, **Tabs**), drag-and-drop pane splitting/tabbing, resizable dividers, per-pane **Max / Restore** (`Esc`), and a dockable virtualized **Data Table (`T`)** with one-click TSV copy.
- **Project Save & Lab-Report Export**: Atomic CSV import/export (backwards-compatible with C++ `pascoplot`), `.pascoplot` session save/load (preserving sensors, runs, graphs, AND your exact tiling/tab layout), and standalone vector **SVG** + high-DPI **PNG** graph exports via native `rfd` dialogs (Wayland XDG portal, macOS, Windows).
- **Contextual `//code.Node` & `//control.Node` Drawer**: Automatically reveals interactive 5×5 LED matrix, icon presets, RGB LED, speaker, stepper, servo, power output board, and greenhouse light controls when connected.
- **Cross-Platform Theming + Gated Omarchy Live-Sync**: Follows OS Dark/Light mode on Wayland/Windows/macOS (with `Auto`/`Dark`/`Light` override), and automatically matches Omarchy `colors.toml` + Hyprland corner rounding live when running on Omarchy Linux — with zero background threads or sockets spawned on other systems.

## Build & Install

> **Prerequisite**: Rust `1.85+` (`rustup`) and the sibling [`pascorust`](../pascorust) crate placed next to `pascoplot-rs`.

### Linux (Omarchy, Arch, Debian/Ubuntu, Fedora, openSUSE)

```bash
# Build release binary and install to ~/.local (no sudo; appears immediately in Super+Space on Omarchy, GNOME, KDE, etc.)
./scripts/install-linux.sh

# Or install system-wide to /usr/local:
sudo ./scripts/install-linux.sh --system

# Uninstall:
./scripts/install-linux.sh --uninstall
```

Installs the `pascoplot` binary, `.desktop` launcher entry (`StartupWMClass=pascoplot`), scalable `.svg` icon, `.pascoplot` MIME type registration, and `LICENSE`, then refreshes desktop/MIME/icon caches.

### macOS (Apple Silicon & Intel)

```bash
# Build release binary, bundle PascoPlot.app (with CoreBluetooth Info.plist + .icns icon), and link CLI:
./scripts/install-macos.sh

# User-only install into ~/Applications (no sudo):
./scripts/install-macos.sh --user

# Uninstall:
./scripts/install-macos.sh --uninstall
```

### Windows 10 / 11 (PowerShell)

```powershell
# Build release binary, generate pascoplot.ico, install to %LOCALAPPDATA%\Programs\PascoPlot,
# add to User PATH, create Start Menu shortcut, and register .pascoplot files:
.\scripts\install-windows.ps1

# Optional: also add a Desktop shortcut:
.\scripts\install-windows.ps1 -DesktopShortcut

# Uninstall:
.\scripts\install-windows.ps1 -Uninstall
```

## Development Run & Tests

```bash
# Run with two simulated Motion Sensors for immediate testing:
cargo run -- --simulate motion,motion

# Open an existing CSV or .pascoplot session:
cargo run -- path/to/run.csv

# Run workspace unit tests & checks:
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

## Workspace Structure

- `crates/pascoplot-core` — Headless engine (math, kinematics, smoothing, regressions, FFT, simulator, multi-run session, CSV/JSON/SVG/PNG I/O)
- `crates/pascoplot-ble` — Async `tokio` actor wrapping `pascorust`
- `crates/pascoplot-app` — `egui` + `wgpu` desktop GUI, custom `PlotCanvas`, theming, dialogs, and CLI

## License

MIT
