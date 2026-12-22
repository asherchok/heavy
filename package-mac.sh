#!/bin/bash
# Turns a folder holding `heavy`, Heavy.app, LICENSE and README.md into the two Mac downloads:
#   ./package-mac.sh <folder> <output folder>      makes heavy-macos.zip and Heavy.dmg
# SIGN is the certificate; without it the result is only good for testing. To have Apple notarize it, also give
# either ASC_KEY_PATH, ASC_KEY_ID and ASC_ISSUER_ID, or NOTARY, a login saved with `notarytool store-credentials`.
set -euo pipefail
[ $# -eq 2 ] || { sed -n '2,5s/^# *//p' "$0"; exit 2; }
sign=${SIGN:--}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$2"
out=$(cd "$2" && pwd)
ditto "$1" "$work/files"
cd "$work"

seal() {
  if [ "$sign" = - ]; then codesign --force --sign - "$@"
  else codesign --force --options runtime --timestamp --sign "$sign" "$@"; fi
}
# The app carries the same signed command, so Apple's answer about one covers both.
seal --identifier local.heavy.command files/heavy
mkdir -p files/Heavy.app/Contents/Helpers
cp files/heavy files/Heavy.app/Contents/Helpers/heavy
seal files/Heavy.app
codesign --verify --deep --strict files/heavy files/Heavy.app

mkdir disk
ditto files/Heavy.app disk/Heavy.app
ln -s /Applications disk/Applications
for try in 1 2 3; do # now and then macOS says the disk is busy
  hdiutil create -quiet -ov -volname Heavy -srcfolder disk -fs HFS+ -format UDZO Heavy.dmg && break
  [ $try -lt 3 ] || exit 1
  sleep 5
done

if [ "$sign" != - ]; then
  codesign --timestamp --sign "$sign" Heavy.dmg
  if [ -n "${ASC_KEY_PATH:-}" ]; then login=(--key "$ASC_KEY_PATH" --key-id "$ASC_KEY_ID" --issuer "$ASC_ISSUER_ID")
  else login=(--keychain-profile "${NOTARY:?Set ASC_KEY_PATH or NOTARY so Apple can notarize it}"); fi
  xcrun notarytool submit Heavy.dmg "${login[@]}" --wait --timeout 30m | tee answer
  grep -q 'status: Accepted' answer || { echo "Apple didn't accept it."; exit 1; }
  # Attach the answer, so they open without asking Apple. A plain command can't carry one.
  xcrun stapler staple Heavy.dmg
  xcrun stapler staple files/Heavy.app
fi
ditto -ck files heavy-macos.zip

if [ "$sign" != - ]; then # judge the finished downloads the way macOS will
  ditto -xk heavy-macos.zip check
  spctl --assess --type execute -vv check/Heavy.app
  spctl --assess --type open --context context:primary-signature -vv Heavy.dmg
  codesign --verify --strict -R=notarized --check-notarization check/heavy
fi
mv heavy-macos.zip Heavy.dmg "$out/"
echo "Made $out/heavy-macos.zip and $out/Heavy.dmg"
