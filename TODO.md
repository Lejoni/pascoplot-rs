# TODO

- [x] Find a good solution for user adjustable fontsizes.
- [x] Rework Sensors sidebar, to be hideable and maybe resizeable.
- [x] Implement PASCO native periodic push streaming (>20 Hz across all channels simultaneously) — *verified on Force Accel hardware up to 250 Hz × 3 channels (4 graphs) and 500 Hz × 1 channel, plus automatic on-chip factory calibration loading*.
- [x] Publish `pascorust` to GitHub + `crates.io` and switch `pascoplot-rs` from local `path` dependency to `crates.io` version.
- [ ] Publish `pascoplot-rs` to GitHub with automated cross-platform GitHub Actions CI & Releases (Linux, Windows, macOS).

---

## Public Release Plan (After Streaming Mode Is Tested)

### 1. `pascorust` (GitHub + `crates.io`)
- Add `repository`, `homepage`, and `readme` metadata to `pascorust/Cargo.toml`.
- Add `.github/workflows/ci.yml` to run `cargo test`, `cargo clippy -- -D warnings`, and `cargo doc` across Linux, Windows, and macOS.
- Publish `pascorust` to `crates.io` (`docs.rs` builds API documentation automatically).
- Update `pascoplot-rs/Cargo.toml` to depend on `pascorust` from `crates.io` instead of `path = "../pascorust"` (use temporary `[patch.crates-io]` locally whenever developing unreleased `pascorust` changes).

### 2. `pascoplot-rs` (GitHub + Automated Cross-Platform Releases)
- Add `.github/workflows/ci.yml` to run `cargo test --workspace` and `cargo clippy --workspace --all-targets -- -D warnings` on `ubuntu-latest`, `windows-latest`, and `macos-latest`.
- Add `.github/workflows/release.yml` triggered on `v*` git tags (e.g. `v0.3.0`) so GitHub builds native release artifacts in the cloud (no Windows/macOS machine needed locally):
  - **Linux (`ubuntu-latest`)**: `x86_64` tarball with `pascoplot` binary, desktop/MIME/icon assets, and `install-linux.sh` (plus optional AppImage / `.deb`).
  - **Windows (`windows-latest`)**: `.zip` with `pascoplot.exe`, icon, and `install-windows.ps1`.
  - **macOS (`macos-latest`)**: `PascoPlot.app` bundle (with `Info.plist` Bluetooth usage description + `.icns`) packaged as `.zip`/`.dmg`.
  - Automatically attach all artifacts + SHA-256 checksums to the GitHub Release.
- Add brief first-run unsigned-binary instructions (Windows SmartScreen / macOS Gatekeeper) to `README.md`.
- Optional later: publish an AUR `PKGBUILD` (`pascoplot-bin` / `pascoplot`) or package for `omarchy-pkgs` pointing at the GitHub Releases.

---

## Guide: Capturing PASCO Periodic Streaming Commands via SPARKvue 4 (Samsung Galaxy S24 Ultra)

To unlock true 20–100+ Hz streaming on all channels at once, we only need to see the exact **Start Periodic** and **Stop Periodic** command bytes that SPARKvue 4 writes to the sensor. One ~30-second capture from your S24 Ultra gives us everything.

### 1. Enable Bluetooth HCI Snoop Logging (Samsung S24 Ultra Requires a Reboot!)

> **Why toggling Bluetooth OFF → ON isn't enough on the S24 Ultra**: Samsung background BLE services (S Pen Air Command, Beacon Manager, OneConnect, Nearby Scanning) keep `com.android.bluetooth` running in BLE-only mode even when Bluetooth is toggled off in Quick Settings, so the snoop logger never restarts to pick up the setting. A **phone reboot** guarantees it starts fresh in `full` capture mode.

1. Open **Settings → Developer options**.
2. Find **Enable Bluetooth HCI snoop log** and set it to **Enabled** *(this sets `persist.bluetooth.btsnooplogmode=full`, which persists across reboots)*.
3. **Restart (reboot) your phone.**

### 2. Record a Short 3-Run Sequence in SPARKvue 4

A **Smart Cart** or **Force Accel** works great. Keep other Bluetooth devices (watch/earbuds) quiet or disconnected if convenient, though not strictly required.

1. Open **SPARKvue 4** → **Sensor Data**.
2. Connect to **one** PASCO sensor and wait **~5 seconds** after it connects.
3. **Run 1 (20 Hz, 1 channel)**: Enable only one measurement (e.g. **Force** or **Position**), set the sample rate to **20 Hz**, press **Start**, record **~3 seconds**, press **Stop**.
4. **Run 2 (50 Hz, same channel)**: Change the sample rate to **50 Hz**, press **Start**, record **~3 seconds**, press **Stop**. *(Comparing 20 Hz vs 50 Hz makes the sample-period bytes jump right out!)*
5. **Run 3 (100 Hz, 2 channels)**: Enable a second channel (e.g. **Force + Acceleration** or **Position + Force**), set the sample rate to **100 Hz**, press **Start**, record **~2 seconds**, press **Stop**.
6. Disconnect the sensor in SPARKvue.

> **Important**: Leave **Enable Bluetooth HCI snoop log** set to **Enabled** until **after** you take the bug report! Note down the sensor model and the exact rates you used (e.g. `Force Accel, 20 / 50 / 100 Hz`).

### 3. Extract the Log from the S24 Ultra

#### Option A: Directly on the phone (no PC needed at school)
1. Open **Settings → Developer options → Bug report**.
2. Select **Full report** → tap **Report**.
3. Wait 1–3 minutes until the **"Bug report captured"** notification appears.
4. Transfer the `.zip` file to your laptop (USB, Quick Share, email/cloud, etc.) — e.g. save it under `~/Documents/`.

#### Option B: Via USB cable on your laptop (`adb`)
With **USB debugging** enabled on the phone:
```bash
adb bugreport ~/Documents/sparkvue_capture.zip
```

Inside the `.zip`, the Samsung One UI Bluetooth capture lives under:
```text
FS/data/log/bt/btsnoop_hci.log   (or *.cfa / btsnoop_hci.log.last)
```
*(Or on non-Samsung Android: `FS/data/misc/bluetooth/logs/btsnoop_hci.log`.)*

Just place the `.zip` or extracted log in `~/Documents/` and tell Antigravity where it is—we can parse all the BLE writes (`4a5c000x-0002`) and notifications (`4a5c000x-0003` / `0004`) directly.

### 4. Turn Logging Back Off Afterward

1. **Settings → Developer options → Enable Bluetooth HCI snoop log** → **Disabled**.
2. **Restart (reboot) your phone** so `com.android.bluetooth` stops recording Bluetooth traffic in the background.
