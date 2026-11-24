#!/bin/sh
# Builds a release Parley for Linux into target/release/parley-linux-<arch>.tar.gz: the stripped
# binary, a .desktop file (so the dock, the tray and notifications show "Parley" and its icon)
# and the icon. Inside, ./install.sh copies them under ~/.local (no root); ./uninstall.sh
# removes them. Build dependencies: README › Linux.
set -eu

cd "$(dirname "$0")/.."
export OPUS_LIB_DIR="${OPUS_LIB_DIR:-/usr/lib/$(uname -m)-linux-gnu}"
cargo build -q --release -p parley

arch="$(uname -m)"
name="parley-linux-$arch"
out="target/release/$name"
mkdir -p "$out/bin" "$out/share/applications" "$out/share/icons/hicolor/scalable/apps"
# Symbols only add size (release builds carry no debug info).
strip -o "$out/bin/parley" target/release/parley
cp app/assets/parley-icon.svg "$out/share/icons/hicolor/scalable/apps/rs.parley.app.svg"

# StartupWMClass is the windows' class (main.rs APP_ID): it ties them to this entry.
cat > "$out/share/applications/rs.parley.app.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=Parley
Comment=A fast, native client for Microsoft Teams
Exec=parley
Icon=rs.parley.app
Terminal=false
Categories=Network;Chat;InstantMessaging;
StartupWMClass=rs.parley.app
EOF

cat > "$out/install.sh" <<'EOF'
#!/bin/sh
# Installs Parley for this user: ~/.local/bin/parley, its menu entry and icon.
set -eu
cd "$(dirname "$0")"
mkdir -p ~/.local/bin ~/.local/share/applications ~/.local/share/icons/hicolor/scalable/apps
install -m 755 bin/parley ~/.local/bin/parley
install -m 644 share/applications/rs.parley.app.desktop ~/.local/share/applications/
install -m 644 share/icons/hicolor/scalable/apps/rs.parley.app.svg ~/.local/share/icons/hicolor/scalable/apps/
sed -i "s|^Exec=parley|Exec=$HOME/.local/bin/parley|" ~/.local/share/applications/rs.parley.app.desktop
command -v update-desktop-database >/dev/null && update-desktop-database ~/.local/share/applications || true
echo "Parley installed: find it in the app grid, or run ~/.local/bin/parley"
EOF

cat > "$out/uninstall.sh" <<'EOF'
#!/bin/sh
# Removes what install.sh copied (your session stays in the keyring and ~/.local/share/Parley).
rm -f ~/.local/bin/parley ~/.local/share/applications/rs.parley.app.desktop ~/.local/share/icons/hicolor/scalable/apps/rs.parley.app.svg
EOF
chmod +x "$out/install.sh" "$out/uninstall.sh"

tar -czf "$out.tar.gz" -C target/release "$name"
ls -l "$out/bin/parley" "$out.tar.gz"
