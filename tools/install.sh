#!/usr/bin/env bash
# Builds TabJam in Release from this checkout and installs it for the current
# user: the app in ~/.local/lib/tabjam, its icon and a desktop entry, so the
# launcher pinned in the task bar opens the last build. Run it again to update.
#
# The new build goes to a side folder first and then takes the old one's place,
# so a TabJam left open keeps running on the files it already has.
set -euo pipefail

repo=$(cd "$(dirname "$0")/.." && pwd)
data=${XDG_DATA_HOME:-$HOME/.local/share}
dest=$HOME/.local/lib/tabjam

rm -rf "$dest.new"
dotnet publish "$repo/src/TabJam" -c Release -r linux-x64 --self-contained false \
    -p:DebugType=none -o "$dest.new" --nologo -v quiet

rm -rf "$dest.old"
[ -d "$dest" ] && mv "$dest" "$dest.old"
mv "$dest.new" "$dest"
rm -rf "$dest.old"

install -Dm644 "$repo/src/TabJam/Assets/tabjam.svg" "$data/icons/hicolor/scalable/apps/tabjam.svg"
install -Dm644 "$repo/src/TabJam/Assets/tabjam.png" "$data/icons/hicolor/256x256/apps/tabjam.png"

install -d "$data/applications"
cat > "$data/applications/tabjam.desktop" <<EOF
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
EOF

update-desktop-database -q "$data/applications" 2>/dev/null || true
gtk-update-icon-cache -qtf "$data/icons/hicolor" 2>/dev/null || true

echo "TabJam $(git -C "$repo" describe --always --dirty) installed in $dest"
