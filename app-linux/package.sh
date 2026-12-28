#!/bin/bash
# Turns a folder holding `heavy-app` and `heavy`, both built on this kind of computer, into the two app downloads:
#   app-linux/package.sh <folder> <output folder>      makes heavy-app-linux-<arch>.deb and .tar.gz
# `heavy` should be the one built for musl, so it runs on any Linux.
set -euo pipefail
[ $# -eq 2 ] || { sed -n '2,4s/^# *//p' "$0"; exit 2; }
umask 022
from=$(cd "$1" && pwd)
mkdir -p "$2"
out=$(cd "$2" && pwd)
cd "$(dirname "$0")"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' ../Cargo.toml | head -1)
[ "$("$from/heavy" --version)" = "heavy $version" ] || { echo "$from/heavy isn't version $version" >&2; exit 1; }
arch=$(uname -m)
[ "$arch" != aarch64 ] || arch=arm64
name=heavy-app-linux-$arch
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

files=$work/$name
mkdir "$files"
install -m 755 "$from/heavy-app" "$from/heavy" data/install.sh "$files"
install -m 644 data/com.asherchok.Heavy.desktop ../LICENSE "$files"
cp -R data/icons "$files"
tar -czf "$out/$name.tar.gz" --owner=0 --group=0 -C "$work" "$name"

deb=$work/deb
mkdir -p "$deb/DEBIAN"
install -D -m 755 "$from/heavy-app" "$deb/usr/bin/heavy-app"
install -D -m 755 "$from/heavy" "$deb/usr/lib/heavy-app/heavy"
install -D -m 644 data/com.asherchok.Heavy.desktop "$deb/usr/share/applications/com.asherchok.Heavy.desktop"
install -D -m 644 ../LICENSE "$deb/usr/share/doc/heavy-app/copyright"
cp -R data/icons "$deb/usr/share/"
cat > "$deb/DEBIAN/control" <<C
Package: heavy-app
Version: $version
Architecture: $(dpkg --print-architecture)
Maintainer: Asher Chok <99557551+asherchok@users.noreply.github.com>
Installed-Size: $(du -sk "$deb/usr" | cut -f1)
Depends: adwaita-icon-theme, libadwaita-1-0 (>= 1.5), libc6 (>= 2.39), libgtk-4-1 (>= 4.14), librsvg2-common
Section: devel
Priority: optional
Homepage: https://github.com/asherchok/heavy
Description: Stops AI coding sessions from running your computer out of memory
 Shows the big jobs of your coding agents, what is waiting and why, and how
 much memory is left. It comes with the heavy command and can set it up.
C
dpkg-deb --root-owner-group -Zxz --build "$deb" "$out/$name.deb" > /dev/null # any Debian can read xz
echo "Made $out/$name.deb and $out/$name.tar.gz"
