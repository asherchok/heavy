#!/bin/sh
# Installs Heavy, or updates it, from the latest release:
#   curl -fsSL https://github.com/asherchok/heavy/releases/latest/download/get.sh | sh
# On Linux that is only the command. To get the app with its window too, end the line with: sh -s -- --app
set -eu

main() {
  app=
  case "${1:-}" in
    "") ;;
    --app) app=-app ;; # on a Mac the app always comes along
    *) echo "Unknown option: $1. The only one is --app." >&2; exit 2 ;;
  esac
  from=${HEAVY_FROM:-https://github.com/asherchok/heavy/releases/latest/download}
  case "$(uname -s) $(uname -m)" in
    Darwin*) file=heavy-macos.zip ;;
    "Linux x86_64") file=heavy$app-linux-x86_64.tar.gz ;;
    "Linux aarch64" | "Linux arm64") file=heavy$app-linux-arm64.tar.gz ;;
    *) echo "There is no Heavy for $(uname -s) on $(uname -m) yet." >&2; exit 1 ;;
  esac
  dir=$(mktemp -d)
  trap 'rm -rf "$dir"' EXIT
  echo "Downloading $file"
  curl -fsSL "$from/$file" -o "$dir/$file"
  curl -fsSL "$from/SHA256SUMS" -o "$dir/SHA256SUMS"
  cd "$dir"
  grep " $file\$" SHA256SUMS > wanted
  if command -v sha256sum > /dev/null; then sha256sum -c wanted; else shasum -a 256 -c wanted; fi
  if [ "$file" = heavy-macos.zip ]; then
    ditto -xk "$file" files
    apps=/Applications
    [ -w "$apps" ] || apps=$HOME/Applications
    mkdir -p "$apps"
    rm -rf "$apps/Heavy.app"
    ditto files/Heavy.app "$apps/Heavy.app"
    echo "Heavy.app is in $apps. If it was open, quit it (keep Heavy on when it asks) and open it again."
  else
    mkdir files
    tar -xzf "$file" -C files
    if [ -n "$app" ]; then
      mv files/heavy-app-linux-*/* files/
      files/install.sh
    fi
  fi
  files/heavy install
}

main "$@"
