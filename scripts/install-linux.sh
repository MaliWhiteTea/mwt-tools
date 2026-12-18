#!/usr/bin/env bash
# Builds MWT Tools and installs it for the current user, with a shortcut
# in the application menu and on the desktop. Re-run it to update.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

npm install
npm run tauri build -- --no-bundle

DEST="$HOME/.local/share/mwt-tools"
APPS="$HOME/.local/share/applications"
DESKTOP_DIR="$(xdg-user-dir DESKTOP 2>/dev/null || echo "$HOME/Desktop")"
mkdir -p "$DEST" "$APPS" "$DESKTOP_DIR"

install -m 755 src-tauri/target/release/mwt-tools "$DEST/mwt-tools"
install -m 644 src-tauri/icons/128x128@2x.png "$DEST/icon.png"

cat > "$APPS/mwt-tools.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=MWT Tools
Comment=Günlük işler için internetsiz araçlar
Exec=$DEST/mwt-tools
Icon=$DEST/icon.png
Terminal=false
Categories=Utility;
StartupWMClass=mwt-tools
DESKTOP

install -m 755 "$APPS/mwt-tools.desktop" "$DESKTOP_DIR/mwt-tools.desktop"
command -v gio >/dev/null && gio set "$DESKTOP_DIR/mwt-tools.desktop" metadata::trusted true 2>/dev/null || true
command -v update-desktop-database >/dev/null && update-desktop-database "$APPS" 2>/dev/null || true

echo "MWT Tools kuruldu: $DEST/mwt-tools"
