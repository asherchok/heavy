#!/bin/sh
# Puts the Heavy app in ~/.local and in your apps menu, or updates it. To take it out again: install.sh --remove
set -eu
id=com.asherchok.Heavy
to=$HOME/.local

case "${1:-}" in
  "") ;;
  --remove)
    rm -f "$to/bin/heavy-app" "$to/share/applications/$id.desktop" "$to"/share/icons/hicolor/*/apps/$id.png
    rm -rf "$to/lib/heavy-app"
    echo "The Heavy app is gone. The heavy command stays; \`heavy uninstall\` removes that."
    exit ;;
  *) echo "Usage: install.sh [--remove]" >&2; exit 2 ;;
esac

cd "$(dirname "$0")"
mkdir -p "$to/bin" "$to/lib/heavy-app" "$to/share/applications" "$to/share/icons/hicolor"
# `install` replaces a file instead of writing into it, so an app that is open keeps running.
install -m 755 heavy-app "$to/bin/heavy-app"
install -m 755 heavy install.sh "$to/lib/heavy-app/"
cp -R icons/hicolor/. "$to/share/icons/hicolor/"
touch "$to/share/icons/hicolor" # so the menu notices the new icon
# The whole path, because the menu may not look in ~/.local/bin.
sed "s|^Exec=.*|Exec=\"$to/bin/heavy-app\"|" $id.desktop > "$to/share/applications/$id.desktop"

echo "Heavy is in your apps menu. To remove it: $to/lib/heavy-app/install.sh --remove"
if ldd -r heavy-app 2>&1 | grep -Eq 'not found|undefined symbol'; then
  echo "It won't open yet: it needs GTK 4.14 and libadwaita 1.5 or later, which come with systems from 2024 on." >&2
  echo "On Debian or Ubuntu: sudo apt install libadwaita-1-0 adwaita-icon-theme librsvg2-common" >&2
fi
