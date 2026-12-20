#!/bin/bash
# Installs rsaber on the Steam Frame. Runs on the headset; started by
# windows/install-on-frame.cmd (or the commands in the README), which upload the folder
# frame-data via SSH (user steamos, Developer Mode).
set -euo pipefail

SRC="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DEST="$HOME/Applications/rsaber"
APPS="$HOME/.local/share/applications"

echo "Installing rsaber to $DEST ..."
mkdir -p "$DEST/maps" "$DEST/environments" "$DEST/playlists" "$APPS"

install -m 755 "$SRC/rsaber_pcvr_linux_arm64" "$DEST/rsaber_pcvr_linux_arm64"

# Maps: uploaded ones are added, existing ones are kept.
if compgen -G "$SRC/maps/*" > /dev/null; then
    cp -rf "$SRC"/maps/* "$DEST/maps/"
fi

# Beat Saber environments, models, sounds and custom sabers, imported from your own
# Beat Saber installation on the PC. Uploaded ones replace older imports.
if [ -d "$SRC/environments" ] && compgen -G "$SRC/environments/*" > /dev/null; then
    cp -rf "$SRC"/environments/* "$DEST/environments/"
fi

# Start script: writes the output into rsaber.log (useful for bug reports).
cat > "$DEST/rsaber.sh" << 'END_OF_SCRIPT'
#!/bin/bash
cd "$(dirname "$(readlink -f "$0")")"
exec ./rsaber_pcvr_linux_arm64 "$@" > rsaber.log 2>&1
END_OF_SCRIPT
chmod 755 "$DEST/rsaber.sh"

cat > "$APPS/rsaber.desktop" << END_OF_DESKTOP
[Desktop Entry]
Type=Application
Name=rsaber
Comment=Beat Saber clone (Steam Frame build)
Exec=$DEST/rsaber.sh
Path=$DEST
Terminal=false
Categories=Game;
END_OF_DESKTOP

echo
missing="$(ldd "$DEST/rsaber_pcvr_linux_arm64" 2> /dev/null | grep 'not found' || true)"
if [ -n "$missing" ]; then
    echo "WARNING - missing libraries:"
    echo "$missing"
else
    echo "All required libraries are present."
fi

echo
if command -v steamos-add-to-steam > /dev/null 2>&1 && timeout 20 env DISPLAY="${DISPLAY:-:0}" steamos-add-to-steam "$APPS/rsaber.desktop" > /dev/null 2>&1; then
    echo "rsaber was added to the Steam library."
else
    echo "Add rsaber to Steam once yourself: Steam > Add a Game > Add a Non-Steam Game > rsaber"
    echo "(in desktop mode rsaber is also in the application menu)."
fi
