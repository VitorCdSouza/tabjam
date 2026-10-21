#!/usr/bin/env bash
# Builds TabJam in release from this checkout and installs it for the current
# user: the binary in ~/.local/lib/tabjam, its icon and a desktop entry, so the
# launcher pinned in the task bar opens the last build. Run it again to update.
#
# The new binary goes in under a side name and is then renamed over the old
# one, so a TabJam left open keeps running on the file it started from. The
# build's target/ is cleaned afterwards; it takes a few GB.
set -euo pipefail

repo=$(cd "$(dirname "$0")/.." && pwd)
data=${XDG_DATA_HOME:-$HOME/.local/share}
dest=$HOME/.local/lib/tabjam

cargo build --release --quiet --manifest-path "$repo/Cargo.toml"

# the .NET build that used to live here goes away with its folder.
if [ -f "$dest/TabJam.dll" ]; then rm -rf "$dest"; fi
install -d "$dest"
install -m755 "$repo/target/release/tabjam" "$dest/TabJam.new"
mv -f "$dest/TabJam.new" "$dest/TabJam"
cargo clean --quiet --manifest-path "$repo/Cargo.toml"

install -Dm644 "$repo/assets/tabjam.svg" "$data/icons/hicolor/scalable/apps/tabjam.svg"
install -Dm644 "$repo/assets/tabjam.png" "$data/icons/hicolor/256x256/apps/tabjam.png"

install -d "$data/applications"
cat > "$data/applications/tabjam.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=TabJam
GenericName=Guitar practice
Comment=Practice guitar over Songsterr tabs
Exec=$dest/TabJam
Icon=tabjam
Terminal=false
Categories=AudioVideo;Audio;Music;
StartupWMClass=TabJam
DESKTOP

update-desktop-database -q "$data/applications" 2>/dev/null || true
gtk-update-icon-cache -qtf "$data/icons/hicolor" 2>/dev/null || true

echo "TabJam $(git -C "$repo" describe --always --dirty) installed in $dest"
