#!/usr/bin/env bash
set -euo pipefail

# Build and install PascoPlot (`pascoplot-rs`) on Linux (Omarchy, Arch, Debian/Ubuntu, Fedora, etc.).
# Default prefix is ~/.local (no sudo required) so the app appears immediately in Wayland launchers
# including Omarchy's Super+Space launcher, GNOME, KDE, Fuzzel, Walker, and Rofi.

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PREFIX="${HOME}/.local"
DO_BUILD=1
UNINSTALL=0

usage() {
  cat <<'EOF'
Usage: scripts/install-linux.sh [OPTIONS]

Build and install PascoPlot on Linux (Wayland / X11, including Omarchy).

Options:
  --prefix DIR   Install prefix (default: ~/.local)
  --system       Shorthand for --prefix /usr/local (usually run with sudo)
  --no-build     Skip `cargo build --release` and install existing binary
  --uninstall    Remove installed PascoPlot files from PREFIX
  -h, --help     Show this help message

Examples:
  ./scripts/install-linux.sh                  # User install to ~/.local (recommended on Omarchy)
  sudo ./scripts/install-linux.sh --system    # System-wide install to /usr/local
  ./scripts/install-linux.sh --uninstall      # Remove user install from ~/.local
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --prefix)
      [[ $# -ge 2 ]] || { echo "error: --prefix requires a directory argument" >&2; exit 1; }
      PREFIX="$2"
      shift 2
      ;;
    --system)
      PREFIX="/usr/local"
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

# Normalize trailing slash
PREFIX="${PREFIX%/}"

is_omarchy() {
  [[ -d /usr/share/omarchy || -d "${HOME}/.local/state/omarchy" ]]
}

refresh_desktop_caches() {
  local share_dir="$PREFIX/share"
  if command -v update-desktop-database >/dev/null 2>&1 && [[ -d "$share_dir/applications" ]]; then
    update-desktop-database "$share_dir/applications" >/dev/null 2>&1 || true
  fi
  if command -v update-mime-database >/dev/null 2>&1 && [[ -d "$share_dir/mime" ]]; then
    update-mime-database "$share_dir/mime" >/dev/null 2>&1 || true
  fi
  if command -v gtk-update-icon-cache >/dev/null 2>&1 && [[ -d "$share_dir/icons/hicolor" ]]; then
    gtk-update-icon-cache -f -t "$share_dir/icons/hicolor" >/dev/null 2>&1 || true
  fi
}

if [[ "$UNINSTALL" -eq 1 ]]; then
  echo "Removing PascoPlot from $PREFIX..."
  rm -f \
    "$PREFIX/bin/pascoplot" \
    "$PREFIX/share/applications/pascoplot.desktop" \
    "$PREFIX/share/icons/hicolor/scalable/apps/pascoplot.svg" \
    "$PREFIX/share/mime/packages/pascoplot.xml" \
    "$PREFIX/share/licenses/pascoplot/LICENSE"
  rmdir "$PREFIX/share/licenses/pascoplot" 2>/dev/null || true
  refresh_desktop_caches
  echo "PascoPlot uninstalled from $PREFIX."
  exit 0
fi

print_linux_dep_hint() {
  echo "" >&2
  echo "Install the required build dependencies for your distribution:" >&2
  if is_omarchy; then
    echo "  Omarchy:       omarchy-pkg-add rust base-devel pkgconf dbus" >&2
  fi
  echo "  Arch Linux:    sudo pacman -S --needed rust base-devel pkgconf dbus" >&2
  echo "  Debian/Ubuntu: sudo apt install build-essential pkg-config libdbus-1-dev" >&2
  echo "  Fedora:        sudo dnf install gcc pkgconf-pkg-config dbus-devel" >&2
  echo "  openSUSE:      sudo zypper install gcc pkg-config dbus-1-devel" >&2
  echo "  Rustup (any):  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh" >&2
}

check_prereqs() {
  local missing=0
  if ! command -v cargo >/dev/null 2>&1 || ! command -v rustc >/dev/null 2>&1; then
    echo "error: Rust toolchain (cargo/rustc 1.85+) not found in PATH." >&2
    missing=1
  fi
  if ! command -v cc >/dev/null 2>&1; then
    echo "error: C linker (cc/gcc/clang) not found." >&2
    missing=1
  fi
  if ! command -v pkg-config >/dev/null 2>&1; then
    echo "error: pkg-config not found (needed to locate libdbus-1 for BlueZ BLE)." >&2
    missing=1
  elif ! pkg-config --exists dbus-1; then
    echo "error: libdbus-1 development files not found (pkg-config --exists dbus-1 failed)." >&2
    missing=1
  fi

  if [[ "$missing" -ne 0 ]]; then
    print_linux_dep_hint
    exit 1
  fi

  if [[ ! -d "$ROOT/../pascorust" ]]; then
    echo "error: sibling crate '../pascorust' not found next to '$ROOT'." >&2
    echo "       Clone or place 'pascorust' beside 'pascoplot-rs' before building." >&2
    exit 1
  fi
}

BIN_PATH="$ROOT/target/release/pascoplot"

if [[ "$DO_BUILD" -eq 1 ]]; then
  check_prereqs
  echo "Building PascoPlot (release)..."
  (cd "$ROOT" && cargo build --release --bin pascoplot)
else
  if [[ ! -x "$BIN_PATH" ]]; then
    echo "error: --no-build was set, but '$BIN_PATH' does not exist." >&2
    exit 1
  fi
fi

echo "Installing PascoPlot to $PREFIX..."
install -Dm755 "$BIN_PATH" "$PREFIX/bin/pascoplot"
install -Dm644 "$ROOT/share/pascoplot.svg" "$PREFIX/share/icons/hicolor/scalable/apps/pascoplot.svg"
install -Dm644 "$ROOT/share/pascoplot-mime.xml" "$PREFIX/share/mime/packages/pascoplot.xml"
install -Dm644 "$ROOT/LICENSE" "$PREFIX/share/licenses/pascoplot/LICENSE"

# Install .desktop entry; if $PREFIX/bin isn't in PATH, use an absolute Exec path so launchers work.
DESKTOP_DEST="$PREFIX/share/applications/pascoplot.desktop"
install -d "$(dirname "$DESKTOP_DEST")"
if [[ ":$PATH:" == *":$PREFIX/bin:"* ]]; then
  install -m644 "$ROOT/share/pascoplot.desktop" "$DESKTOP_DEST"
else
  sed "s|^Exec=pascoplot |Exec=$PREFIX/bin/pascoplot |" "$ROOT/share/pascoplot.desktop" > "$DESKTOP_DEST"
  chmod 644 "$DESKTOP_DEST"
fi

refresh_desktop_caches

echo ""
echo "Installed PascoPlot to $PREFIX:"
echo "  Binary:  $PREFIX/bin/pascoplot"
echo "  Desktop: $DESKTOP_DEST"
echo "  Icon:    $PREFIX/share/icons/hicolor/scalable/apps/pascoplot.svg"
echo "  MIME:    $PREFIX/share/mime/packages/pascoplot.xml"

if [[ ":$PATH:" != *":$PREFIX/bin:"* ]]; then
  echo ""
  echo "Note: $PREFIX/bin is not currently in your PATH."
  echo "      Add 'export PATH=\"$PREFIX/bin:\$PATH\"' to your shell profile to run 'pascoplot' from any terminal."
fi

if is_omarchy; then
  echo ""
  echo "Omarchy detected:"
  echo "  - Launch PascoPlot anytime from the app launcher (Super + Space) or 'pascoplot'."
  echo "  - Live Omarchy theme colors and Hyprland corner rounding are active automatically."
fi

if command -v systemctl >/dev/null 2>&1; then
  if ! systemctl is-active --quiet bluetooth 2>/dev/null; then
    echo ""
    echo "Note: Bluetooth service (bluetoothd) does not appear to be active."
    echo "      Start it with 'sudo systemctl enable --now bluetooth' when using real PASCO BLE sensors."
  fi
fi
