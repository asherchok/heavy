#!/bin/bash
# Finishes a release on the Mac that has the Apple certificate: signs the Mac download, has Apple notarize it,
# and publishes the draft GitHub made for the tag.
#   ./publish.sh v1.2.0
#   ./publish.sh --try heavy-macos.zip     signs and notarizes a copy, and publishes nothing
# NOTARY names a login saved with `xcrun notarytool store-credentials`.
set -euo pipefail
repo=asherchok/heavy
sign=${SIGN:-Developer ID Application}
notary=${NOTARY:-nshands}
[ $# -ge 1 ] || { sed -n '2,6s/^# *//p' "$0"; exit 2; }

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

if [ "$1" = --try ]; then
  cp "$2" "$work/heavy-macos.zip"
else
  tag=$1
  [ "$(gh release view "$tag" -R $repo --json isDraft --jq .isDraft)" = true ] || { echo "$tag isn't a draft, so there is nothing to finish."; exit 1; }
  gh release download "$tag" -R $repo -D "$work"
  (cd "$work" && shasum -a 256 -c SHA256SUMS)
fi

cd "$work"
ditto -xk heavy-macos.zip files
version=$(files/heavy --version | awk '{print $2}')
[ "$1" = --try ] || [ "v$version" = "$tag" ] || { echo "The download is version $version, not $tag."; exit 1; }
codesign --force --options runtime --timestamp --identifier local.heavy.command --sign "$sign" files/heavy
codesign --force --options runtime --timestamp --sign "$sign" files/Heavy.app
codesign --verify --strict files/heavy files/Heavy.app

echo "Sending Heavy $version to Apple"
ditto -ck files send.zip
xcrun notarytool submit send.zip --keychain-profile "$notary" --wait | tee answer
grep -q 'status: Accepted' answer || { echo "Apple didn't accept it. See: xcrun notarytool log <id> --keychain-profile $notary"; exit 1; }
xcrun stapler staple files/Heavy.app # so it opens without asking Apple; a plain command can't carry this
rm heavy-macos.zip
ditto -ck files heavy-macos.zip

# Judge the finished download the way macOS will.
ditto -xk heavy-macos.zip check
spctl --assess --type execute -vv check/Heavy.app
codesign --verify --strict -R=notarized --check-notarization check/heavy
check/heavy --version

if [ "$1" = --try ]; then
  echo "It works. Nothing was published."
  exit
fi
shasum -a 256 heavy-* > SHA256SUMS
gh release upload "$tag" heavy-macos.zip SHA256SUMS -R $repo --clobber
gh release edit "$tag" -R $repo --draft=false --latest
echo "Published: https://github.com/$repo/releases/tag/$tag"
