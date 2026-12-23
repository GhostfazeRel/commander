#!/bin/sh
# Installs Commander for this user and adds it to the app launcher.
# In a source folder with Rust it builds Commander; otherwise it downloads the newest release.
set -e
command -v curl >/dev/null || { echo "Please install curl first."; exit 1; }
here="$(dirname "$0")"
bin="$HOME/.local/bin"
apps="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
mkdir -p "$bin" "$apps"
if [ -f "$here/Cargo.toml" ] && command -v cargo >/dev/null; then
    (cd "$here" && cargo build --release)
    install -m 755 "$here/target/release/commander" "$bin/commander"
else
    curl -fL --proto '=https' -o "$bin/commander.new" \
        "https://github.com/GhostfazeRel/commander/releases/latest/download/commander-linux-$(uname -m)"
    chmod 755 "$bin/commander.new"
    mv "$bin/commander.new" "$bin/commander"
fi
cat > "$apps/commander.desktop" <<D
[Desktop Entry]
Type=Application
Name=Commander
Comment=Start and stop the server, manage mods, see errors, undo config changes
Exec="$bin/commander" --open
Icon=applications-games
Terminal=false
Categories=Game;
Keywords=arma;reforger;server;mods;
D
echo "Done. Open \"Commander\" from your app launcher, or run: $bin/commander --open"
