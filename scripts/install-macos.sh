#!/usr/bin/env bash
set -euo pipefail

# Build and install PascoPlot.app on macOS (Apple Silicon & Intel).
# Bundles Info.plist (with NSBluetoothAlwaysUsageDescription required for CoreBluetooth BLE),
# generates PascoPlot.icns from the embedded vector icon, ad-hoc signs the bundle, and links
# the `pascoplot` CLI binary.

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "error: scripts/install-macos.sh is intended for macOS (Darwin)." >&2
  exit 1
fi

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP_DIR="/Applications"
CLI_DIR="/usr/local/bin"
USER_ONLY=0
INSTALL_CLI=1
DO_BUILD=1
UNINSTALL=0

usage() {
  cat <<'EOF'
Usage: scripts/install-macos.sh [OPTIONS]

Build and install PascoPlot.app on macOS.

Options:
  --user         Install into ~/Applications and symlink CLI into ~/.local/bin (no sudo)
  --system       Install into /Applications and symlink CLI into /usr/local/bin
  --no-cli       Do not create a `pascoplot` CLI symlink
  --no-build     Skip `cargo build --release` and package existing binary
  --uninstall    Remove PascoPlot.app and the CLI symlink
  -h, --help     Show this help message

Examples:
  ./scripts/install-macos.sh           # Install to /Applications (or ~/Applications if not writable)
  ./scripts/install-macos.sh --user    # User-only install in ~/Applications
  ./scripts/install-macos.sh --uninstall
EOF
}

EXPLICIT_SCOPE=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --user)
      USER_ONLY=1
      EXPLICIT_SCOPE=1
      APP_DIR="${HOME}/Applications"
      CLI_DIR="${HOME}/.local/bin"
      shift
      ;;
    --system)
      USER_ONLY=0
      EXPLICIT_SCOPE=1
      APP_DIR="/Applications"
      CLI_DIR="/usr/local/bin"
      shift
      ;;
    --no-cli)
      INSTALL_CLI=0
      shift
      ;;
    --no-build)
      DO_BUILD=0
      shift
      ;;
    --uninstall)
      UNINSTALL=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "error: unknown option '$1'" >&2
      usage >&2
      exit 1
      ;;
  esac
done

# Default smoothly to ~/Applications if /Applications is not writable and --system wasn't forced.
if [[ "$EXPLICIT_SCOPE" -eq 0 && ! -w "$APP_DIR" ]]; then
  USER_ONLY=1
  APP_DIR="${HOME}/Applications"
  CLI_DIR="${HOME}/.local/bin"
fi

APP_DEST="${APP_DIR}/PascoPlot.app"
CLI_DEST="${CLI_DIR}/pascoplot"

if [[ "$UNINSTALL" -eq 1 ]]; then
  echo "Removing PascoPlot from ${APP_DEST}..."
  rm -rf "$APP_DEST"
  if [[ -L "$CLI_DEST" ]]; then
    rm -f "$CLI_DEST"
  fi
  echo "PascoPlot uninstalled."
  exit 0
fi

if [[ "$DO_BUILD" -eq 1 ]]; then
  if ! command -v cargo >/dev/null 2>&1; then
    echo "error: Rust toolchain (cargo/rustc 1.85+) not found." >&2
    echo "       Install via: curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh" >&2
    exit 1
  fi
  if ! xcode-select -p >/dev/null 2>&1; then
    echo "error: Xcode Command Line Tools not found. Install via: xcode-select --install" >&2
    exit 1
  fi
  if [[ ! -d "$ROOT/../pascorust" ]]; then
    echo "error: sibling crate '../pascorust' not found next to '$ROOT'." >&2
    exit 1
  fi

  echo "Building PascoPlot (release)..."
  (cd "$ROOT" && cargo build --release --bin pascoplot)
fi

BIN_PATH="$ROOT/target/release/pascoplot"
if [[ ! -x "$BIN_PATH" ]]; then
  echo "error: release binary not found at '$BIN_PATH'." >&2
  exit 1
fi

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

STAGE_APP="${TMP_DIR}/PascoPlot.app"
mkdir -p "${STAGE_APP}/Contents/MacOS" "${STAGE_APP}/Contents/Resources"

cp "$BIN_PATH" "${STAGE_APP}/Contents/MacOS/pascoplot"
chmod 755 "${STAGE_APP}/Contents/MacOS/pascoplot"
cp "$ROOT/share/macos/Info.plist" "${STAGE_APP}/Contents/Info.plist"
cp "$ROOT/LICENSE" "${STAGE_APP}/Contents/Resources/LICENSE"

# Generate multi-resolution PascoPlot.icns using the binary's built-in SVG rasterizer + sips/iconutil
if command -v sips >/dev/null 2>&1 && command -v iconutil >/dev/null 2>&1; then
  echo "Generating PascoPlot.icns..."
  BASE_PNG="${TMP_DIR}/icon_1024.png"
  ICONSET="${TMP_DIR}/PascoPlot.iconset"
  mkdir -p "$ICONSET"
  "$BIN_PATH" --render-icon "$BASE_PNG" --render-icon-size 1024
  for sz in 16 32 128 256 512; do
    sips -z "$sz" "$sz" "$BASE_PNG" --out "${ICONSET}/icon_${sz}x${sz}.png" >/dev/null
    sz2=$((sz * 2))
    sips -z "$sz2" "$sz2" "$BASE_PNG" --out "${ICONSET}/icon_${sz}x${sz}@2x.png" >/dev/null
  done
  iconutil -c icns "$ICONSET" -o "${STAGE_APP}/Contents/Resources/PascoPlot.icns"
fi

# Ad-hoc sign so Apple Silicon macOS launches cleanly and permits CoreBluetooth prompts
if command -v codesign >/dev/null 2>&1; then
  codesign --force --deep --sign - "$STAGE_APP" >/dev/null 2>&1 || true
fi

mkdir -p "$APP_DIR"
rm -rf "$APP_DEST"
mv "$STAGE_APP" "$APP_DEST"

# Register bundle with Launch Services so .pascoplot files open in PascoPlot
LSREGISTER="/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
if [[ -x "$LSREGISTER" ]]; then
  "$LSREGISTER" -f "$APP_DEST" >/dev/null 2>&1 || true
fi

if [[ "$INSTALL_CLI" -eq 1 ]]; then
  if mkdir -p "$CLI_DIR" 2>/dev/null && [[ -w "$CLI_DIR" ]]; then
    ln -sf "${APP_DEST}/Contents/MacOS/pascoplot" "$CLI_DEST"
    echo "Linked CLI: $CLI_DEST -> ${APP_DEST}/Contents/MacOS/pascoplot"
  else
    echo "Note: could not write CLI symlink to '$CLI_DIR' (re-run with --user or sudo, or pass --no-cli)."
  fi
fi

echo ""
echo "Installed PascoPlot.app to ${APP_DEST}."
echo "Open it from Spotlight / Applications, or run 'pascoplot --simulate motion,motion' from Terminal."
if [[ "$USER_ONLY" -eq 1 && ":$PATH:" != *":${CLI_DIR}:"* ]]; then
  echo "Note: add 'export PATH=\"${CLI_DIR}:\$PATH\"' to ~/.zshrc to use the 'pascoplot' CLI."
fi
