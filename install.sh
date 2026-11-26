#!/usr/bin/env bash
# Install Vexana from source (macOS / Linux).
#   ./install.sh                       # inside a checkout
#   curl -fsSL https://raw.githubusercontent.com/wahyuakbarwibowo/vexana/main/install.sh | bash
# Env: VEXANA_REF (git branch/tag, default main)
set -euo pipefail

REPO=https://github.com/wahyuakbarwibowo/vexana.git
REF=${VEXANA_REF:-main}
say() { printf '\033[1;34m==>\033[0m %s\n' "$*"; }
die() { printf '\033[1;31merror:\033[0m %s\n' "$*" >&2; exit 1; }

command -v cargo >/dev/null || die "Rust not found. Install it: curl https://sh.rustup.rs -sSf | sh"

WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT   # build output (~1.4 GB) never stays on disk

if [ -f Cargo.toml ] && grep -q '^name = "vexana"' Cargo.toml; then
  SRC=$PWD
else
  command -v git >/dev/null || die "git not found"
  say "Downloading source ($REF)"
  git clone -q --depth 1 --branch "$REF" "$REPO" "$WORK/src"
  SRC=$WORK/src
fi

if [ "$(uname)" = Linux ] && ! pkg-config --exists webkit2gtk-4.1 2>/dev/null; then
  die "Missing system libs. Debian/Ubuntu: sudo apt install libwebkit2gtk-4.1-dev libayatana-appindicator3-dev build-essential pkg-config"
fi

say "Building (a few minutes)"
CARGO_TARGET_DIR="$WORK/target" cargo build --release --quiet \
  --manifest-path "$SRC/Cargo.toml" --features tauri/custom-protocol
BIN=$WORK/target/release/vexana

case "$(uname)" in
Darwin)
  APP=/Applications/Vexana.app
  [ -w /Applications ] || APP=$HOME/Applications/Vexana.app
  say "Installing $APP"
  rm -rf "$APP"
  mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
  cp "$BIN" "$APP/Contents/MacOS/vexana"
  sips -s format icns "$SRC/icons/icon.png" --out "$APP/Contents/Resources/icon.icns" >/dev/null 2>&1 || true
  cat > "$APP/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>Vexana</string>
  <key>CFBundleIdentifier</key><string>dev.vexana.app</string>
  <key>CFBundleExecutable</key><string>vexana</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>0.1.0</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSMicrophoneUsageDescription</key><string>Record your voice with screen recordings.</string>
</dict></plist>
PLIST
  codesign --force --deep -s - "$APP" >/dev/null 2>&1 || true
  say "Done. Open Vexana from Launchpad/Spotlight."
  say "First capture: allow it in System Settings > Privacy & Security > Screen Recording."
  ;;
Linux)
  mkdir -p "$HOME/.local/bin" "$HOME/.local/share/applications" "$HOME/.local/share/icons/hicolor/64x64/apps"
  install -m 755 "$BIN" "$HOME/.local/bin/vexana"
  cp "$SRC/icons/icon.png" "$HOME/.local/share/icons/hicolor/64x64/apps/vexana.png"
  cat > "$HOME/.local/share/applications/vexana.desktop" <<DESK
[Desktop Entry]
Name=Vexana
Comment=Screen capture and annotation for QA
Exec=$HOME/.local/bin/vexana
Icon=vexana
Type=Application
Categories=Utility;Graphics;
DESK
  say "Installed ~/.local/bin/vexana (+ app menu entry)."
  if [ -n "${WAYLAND_DISPLAY:-}" ]; then tools="grim slurp wf-recorder wl-clipboard"; else tools="maim slop ffmpeg xclip"; fi
  say "Capture tools needed (if not installed): $tools"
  ;;
*) die "Unsupported OS: $(uname)" ;;
esac
