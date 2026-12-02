# PascoPlot (`pascoplot-rs`)

A standalone, pure-Rust, cross-platform wireless sensor plotter for **PASCO Scientific** BLE sensors — targeting **Modern Linux (Wayland), Windows, and macOS** with **zero Python or Qt dependencies**.

Powered directly by [`pascorust`](https://crates.io/crates/pascorust) ([GitHub](https://github.com/Lejoni/pascorust)) for native BLE communication and built with the **ArtCraft UI pattern** (`egui` + `eframe` + `wgpu` + custom GPU-accelerated `PlotCanvas`).

> New to PascoPlot? Read the **[User Manual](MANUAL.md)** (also built directly into the app via **Manual** or **`F1`** in a separate window).

## Features

- **Native Cross-Platform PASCO BLE**: Direct in-process BLE scanning and high-rate native periodic push streaming (`5`–`500 Hz`, verified up to `250 Hz` across 3 channels simultaneously and `500 Hz` single-channel), automatic on-chip factory calibration loading, transient drop recovery, and battery display via `pascorust` + `btleplug`.
- **Synchronized Multi-Graph Plotting (1–4 Graphs)**:
  - Arbitrary X and Y quantities, same-type multi-sensor overlay toggle chips, live top-right readouts, synchronized crosshairs.
  - **Pan (`P`)** & **Range Select (`R` / `Shift`+drag)** tools, pointer-centered scroll zoom (`Shift` X-only, `Ctrl` Y-only), **direct drag on X/Y axis scale numbers**, `Lock X` / `Lock Y`, **`Follow`** live-scrolling window, per-graph **`± Flip`**, and `0` / double-click auto-fit.
- **Multi-Run Recording & Comparison**: Starting a new recording preserves previous runs (`Run 1`, `Run 2`, ...) so trials can be toggled and compared directly on the same graphs.
- **Built-in Simulation & TI-84 Custom Functions (`M` / `Y`)**: 5 simulated PASCO sensors (`motion`, `smart_cart`, `force`, `temperature`, `voltage`) plus TI-84 expressions (`5e^(-0.3x)cos(3x)`, implicit multiplication) and `+5 s` burst generation (`F`).
- **Live Calculated Columns (`K`)**: Define derived formulas referencing real sensor quantities (e.g. `0.5 * 0.25 * Velocity^2`, `Voltage * Current`).
- **Start & Stop Triggers (Time & Value)**: Configure start delays, rising/falling start thresholds, fixed-duration auto-stop, and rising/falling stop thresholds—with a large projector-friendly centered countdown / armed readout overlay.
- **Built-in User Manual (`F1`)**: Opens the embedded [User Manual](MANUAL.md) in an independent OS window so teachers and students can keep it on another monitor or workspace, complete with category navigation and `Ctrl+F` search.
- **Curve Analysis, Kinematics & Signal Processing**:
  - Exact 3-point Lagrange 1st & 2nd derivatives for non-uniform BLE timestamps.
  - Optional Moving Average (3/5) and Savitzky–Golay (5/7) smoothing.
  - **Stats**, **LinReg**, **QuadReg**, **ExpReg**, **PowerReg**, **SineReg** ($a\sin(bx+c)+d$), **Inverse** ($a/x+b$), **Inverse²** ($a/x^2+b$), **Integral** ($\int y\,dx$ shaded), **Instantaneous Tangent Slope**, and **FFT Frequency Spectrum**.
- **Dynamic Tiling & Tabbed Workspace**: One-click layout presets (**Stack**, **Columns**, **Grid**, **Tabs**), drag-and-drop pane splitting/tabbing, resizable dividers, per-pane **Max / Restore** (`Esc`), hideable Sensors sidebar (`B`) with projector font scaling (`Aa`), and a dockable virtualized **Data Table (`T`)** with one-click TSV copy.
- **Project Save & Lab-Report Export**: Atomic CSV import/export (backwards-compatible with C++ `pascoplot`), versioned `.pascoplot` session save/load (remembering your last folder and preserving sensors, runs, graphs, and tiling layout), and standalone vector **SVG** + high-DPI **PNG** graph exports via native `rfd` dialogs (Wayland XDG portal, macOS, Windows).
- **Contextual `//code.Node` & `//control.Node` Drawer**: Automatically reveals interactive 5×5 LED matrix, icon presets, RGB LED, speaker, stepper, servo, power output board, and greenhouse light controls when connected.
- **Cross-Platform Theming + Gated Omarchy Live-Sync**: Follows OS Dark/Light mode on Wayland/Windows/macOS (with `Auto`/`Dark`/`Light` override), and automatically matches Omarchy `colors.toml` + Hyprland corner rounding live when running on Omarchy Linux — with zero background threads or sockets spawned on other systems.

## Download Pre-Built Releases

Pre-built binaries for **Linux (`x86_64`)**, **Windows (`x86_64`)**, and **macOS (Apple Silicon `arm64`)** are attached to every tag on the [GitHub Releases](https://github.com/Lejoni/pascoplot-rs/releases) page:

- **Linux:** extract `pascoplot-v*-linux-x86_64.tar.gz` and run `./scripts/install-linux.sh --no-build` (or run `./pascoplot` directly).
- **Windows:** extract `pascoplot-v*-windows-x86_64.zip` and run `.\scripts\install-windows.ps1 -NoBuild` in PowerShell (or run `pascoplot.exe` directly).
  - *First run (unsigned binary):* If Windows Defender SmartScreen shows **"Windows protected your PC"**, click **More info → Run anyway**.
- **macOS:** extract `pascoplot-v*-macos-arm64.zip` and drag `PascoPlot.app` into **Applications**.
  - *First run (unsigned binary):* Right-click `PascoPlot.app` → **Open** → **Open** (or remove the quarantine flag via `xattr -dr com.apple.quarantine /Applications/PascoPlot.app`).

## Build from Source

> **Prerequisite**: Rust `1.85+` (`rustup`). `pascorust` is fetched automatically from `crates.io`.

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

## Hardware Compatibility & Feedback

PascoPlot supports the full PASCO wireless BLE sensor catalog via `pascorust`, but I do not have physical access to every PASCO sensor model to test them all myself.

If you try PascoPlot with a sensor — whether it **works great**, **partially works**, or **runs into issues** — your feedback is very welcome! Please use the issue forms on GitHub:

- **[Submit a Sensor Compatibility Report](https://github.com/Lejoni/pascoplot-rs/issues/new?template=sensor_report.yml)** — share which sensor you tested, sample rates, and (if possible) a log captured with the built-in **BLE Log** toggle.
- **[Report a Bug](https://github.com/Lejoni/pascoplot-rs/issues/new?template=bug_report.yml)** or **[Request a Feature](https://github.com/Lejoni/pascoplot-rs/issues/new?template=feature_request.yml)** via the [Issues page](https://github.com/Lejoni/pascoplot-rs/issues/new/choose).

## Workspace Structure

- `crates/pascoplot-core` — Headless engine (math, kinematics, smoothing, regressions, FFT, simulator, multi-run session, CSV/JSON/SVG/PNG I/O)
- `crates/pascoplot-ble` — Async `tokio` actor wrapping `pascorust`
- `crates/pascoplot-app` — `egui` + `wgpu` desktop GUI, custom `PlotCanvas`, theming, dialogs, and CLI

## License

MIT
