# AGENTS.md — `pascoplot-rs`

Pure-Rust, cross-platform PASCO wireless BLE sensor plotter targeting **Modern Linux (Wayland), Windows, and macOS**, with zero Python or Qt dependencies.

## Workspace Layout

- `crates/pascoplot-core` — Headless engine (no `egui`/`eframe` dependency):
  - `mathexpr.rs`: TI-84 expression parser (implicit multiplication, Unicode `π`, `√`, `²`, `³`, multi-var calculated columns).
  - `kinematics.rs`: Exact 3-point Lagrange 1st/2nd derivatives for non-uniform timestamps, Moving Average / Savitzky–Golay smoothing, instantaneous tangent slope.
  - `analysis.rs`: `Stats`, `LinReg`, `QuadReg`, `ExpReg`, `PowerReg`, `SineReg`, `InverseReg`, `InverseSquareReg`, `Integral`, Hann-windowed `rustfft` spectrum.
  - `simulator.rs` & `session.rs`: 5 simulated PASCO sensors, TI-84 custom functions, multi-run recording/comparison, live calculated columns, start/stop time & value triggers (with Zero & per-graph `± Flip` parity), live `Follow` mode, 1–4 synchronized graphs.
  - `io.rs`: Atomic CSV import/export (backwards-compatible with C++ `pascoplot`), versioned `.pascoplot` JSON project save/load (including opaque `workspace_layout: Option<serde_json::Value>`), SVG & `resvg` PNG export, and SVG-to-RGBA/PNG icon rasterization.
- `crates/pascoplot-ble` — Background `tokio` actor wrapping [`pascorust`](https://crates.io/crates/pascorust) (from `crates.io`; use temporary `[patch.crates-io]` locally when developing unreleased `pascorust` changes) for BLE scanning, native periodic push streaming (5–500 Hz) with one-shot fallback, automatic on-chip factory calibration loading, transient connect-drop auto-retry, GATT/0x85 battery reads, and `//code.Node` / `//control.Node` commands.
- `crates/pascoplot-app` — ArtCraft-pattern `eframe` 0.31 + `egui` 0.31 (`wgpu`) + `egui_tiles` 0.12 desktop UI:
  - `theme/mod.rs` & `theme/omarchy.rs`: `AppTheme` tokens, `Auto`/`Dark`/`Light` mode, and strictly-gated Omarchy live theme + Hyprland corner rounding.
  - `ui/workspace.rs`: `egui_tiles` dynamic tiling/tabbed workspace (`Stack`, `Columns`, `Grid`, `Tabs` presets, drag-and-drop splits/tabs, per-pane `Max`/`Restore`/`Esc`, JSON layout persistence).
  - `ui/plot_canvas.rs`: Custom GPU-accelerated `PlotCanvas` on `egui::Painter` (pan, range selection with draggable resize handles, drag-on-axis scaling, pointer-centered zoom, synchronized crosshairs, fitted curves, shaded integrals, tangent slope, FFT view).
  - `ui/manual.rs`: Embedded `MANUAL.md` parser and searchable User Manual reader in an independent secondary OS window (`F1`).
  - `ui/data_table.rs`, `ui/node_drawer.rs`, `ui/dialogs.rs`, `ui/widgets.rs`, `app.rs`, `main.rs`.
- `share/` & `scripts/`: Desktop metadata (`pascoplot.desktop`, `pascoplot.svg`, `pascoplot-mime.xml`, `macos/Info.plist`) and per-OS build/install scripts (`install-linux.sh`, `install-macos.sh`, `install-windows.ps1`).

## Build, Test & Install Commands

Always run before finishing any change:
```bash
cargo fmt --all
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
cargo build --bin pascoplot
```

Quick manual smoke test (no hardware required):
```bash
cargo run -- --simulate motion,motion
```

Install / update release binary on Linux (default `~/.local`, replaces `pascoplot` in Omarchy's `Super + Space` launcher):
```bash
./scripts/install-linux.sh
```

## Architecture Invariants & Gotchas

1. **Cross-Platform First + Strictly Gated Omarchy Support**:
   - Keep `theme/omarchy.rs` compiled only under `#[cfg(target_os = "linux")]` and activated at runtime ONLY when `~/.local/state/omarchy/current/theme/colors.toml` exists. Never spawn Omarchy/Hyprland threads or sockets on non-Omarchy Linux, Windows, or macOS.
   - Keep `pascoplot-core` 100% UI-agnostic (no `egui`/`egui_tiles` deps). UI layout persists through `Session.workspace_layout: Option<serde_json::Value>`.
   - Per `omarchy-app` conventions, keep `PKGBUILD` out of this repo; use `scripts/install-linux.sh` (`--prefix ~/.local` / `--system`) for local and system installs.
2. **`egui` 0.31 Pitfalls**:
   - **`RichText::strong()` contrast**: `egui` reads bold text color from `visuals.widgets.active.fg_stroke.color`. Always keep `widgets.active.fg_stroke` set to `theme.foreground` (never `accent_fg`), or bold text/table headers become unreadable in dark/light themes.
   - **Persistent widget IDs on `PlotCanvas`**: Always interact using `ui.make_persistent_id(("plot_canvas", cfg.id))` rather than positional `ui.allocate_exact_size(..., Sense::click_and_drag())`. Positional auto-IDs shift whenever sibling widgets appear/disappear (e.g. range pill, analysis readout) and drop active drags mid-stroke.
   - **Use `pointer.press_origin()` on `drag_started()`**: `egui` fires `drag_started()` after pointer movement passes the drag threshold; hit-testing `pointer_pos` instead of `press_origin()` causes range resize handles and axis strips to miss on brisk drags.
   - **Explicit `_f32` suffixes on `Stroke::new(...)`**: Rust 1.98+ emits `float_literal_f32_fallback` warnings on unsuffixed floats in `Stroke::new(1.0, ...)`. Use `1.0_f32`.
   - **Pinned sidebar controls**: Inside `SidePanel::left`, use nested `TopBottomPanel::top` + `TopBottomPanel::bottom` + `CentralPanel` (for the scrollable sensor list) so bottom recording/file buttons never get pushed out of view.
   - **Modal hotkey guard**: Opening a keyboard-driven modal (like `M` -> Add Simulated Sensor with `M/S/F/T/V/C` + `Esc`) must set a one-frame guard (`sim_just_opened`) so the opening keystroke does not also activate a menu item on the same frame.
3. **Wayland / `rfd` Native File Dialogs**:
   - `rfd` uses `features = ["xdg-portal", "tokio"]` (avoiding GTK3 on Wayland). `main()` MUST hold a live `tokio::runtime::Runtime` via `let _rt_guard = rt.enter();` and invoke `rfd::AsyncFileDialog` via `tokio::spawn` + `mpsc` channel, or `zbus` panics with `there is no reactor running`.
   - Keep `.with_app_id("pascoplot")` on `ViewportBuilder` matching `StartupWMClass=pascoplot` in `share/pascoplot.desktop`.
4. **PNG Export Fonts (`resvg`/`usvg`)**:
   - `usvg` defaults `sans-serif` to Arial/Times New Roman (absent on many Linux distros). Always call `configure_export_fonts(&mut opt)` in `io.rs` to map `sans-serif` and `opt.font_family` to an installed system font before parsing SVG for PNG rasterization.
5. **Project Serialization, Versioning & Deserialization IDs**:
   - `.pascoplot` files store both `version: PROJECT_FORMAT_VERSION` and `app_version` (`CARGO_PKG_VERSION`) in `crates/pascoplot-core/src/io.rs`.
   - For **additive** fields, use `#[serde(default)]` (with `skip_serializing_if` where appropriate) and do **not** bump `PROJECT_FORMAT_VERSION`.
   - For **breaking** `.pascoplot` schema changes (removing/renaming required fields, changing field types or semantics), bump `PROJECT_FORMAT_VERSION`, add a migration branch in `load_project` for older versions (or document the clean break pre-1.0), and update/add a round-trip + version-guard test in `io.rs`.
   - After loading a `.pascoplot` file, `Session::recompile_expressions()` must advance `next_graph_id`, `next_run_id`, `next_calc_id`, and `next_color_index` past loaded IDs to prevent collisions when adding new items.
6. **UI & Interaction Consistency Across Modes and Entry Points**:
   - **Plot mode parity**: Every plot view mode (normal time-domain and FFT) must share the same interaction grammar—drag-on-axis scaling, pointer-centered scroll zoom (`Shift` X-only / `Ctrl` Y-only), drag panning, clipped curves, closest-point hover highlight + top-right readout, and double-click / `0` auto-fit reset—with isolated per-mode bounds (`view_x`/`view_y` vs. `fft_view_x`/`fft_view_y`) so toggling modes never disturbs the other view.
   - **Dialog parity across entry points**: Every text-input dialog (`By ID`, `Custom Function`, `Calculated Column`, `Sensor Options`) must auto-focus its primary input on open and close on `Esc` regardless of how it was opened (direct shortcut, button, or submenu like `M → C`).
   - **Shortcut modifier guards**: Bare single-key shortcuts in `handle_shortcuts` must require `!ctrl && !command && !alt` so they never collide with `egui` zoom (`Ctrl+`/`-`/`0`) or OS/window shortcuts.
   - **Sidebar & scale parity**: When the Sensors sidebar is hidden (`B` / `Ctrl+B`), keep `Record`/`Stop`, `+5 s` (when simulated), `Clear`, `Trigger`, and error feedback surfaced in the top toolbar without duplicating them when visible. Keep `plot_font_scale` applied consistently across normal plots, FFT view, analysis readouts, data table, and SVG/PNG exports.
