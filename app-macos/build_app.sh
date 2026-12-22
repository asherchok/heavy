#!/bin/bash
# Builds build/Heavy.app. It needs the `heavy` command, installed by ../install.sh.
# Extra options go to `swift build`, such as --arch arm64 --arch x86_64.
# The app takes its version from ../Cargo.toml, so the two always match.
set -e
cd "$(dirname "$0")"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' ../Cargo.toml | head -1)
swift build -c release -j 4 --product Heavy "$@"
new=build/new/Heavy.app
rm -rf build/new
mkdir -p $new/Contents/MacOS $new/Contents/Resources
cp Resources/* $new/Contents/Resources/
cp "$(swift build -c release --show-bin-path "$@")/Heavy" $new/Contents/MacOS/Heavy
cat > $new/Contents/Info.plist <<P
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>local.heavy.app</string>
<key>CFBundleName</key><string>Heavy</string>
<key>CFBundleIconFile</key><string>Heavy</string>
<key>CFBundleExecutable</key><string>Heavy</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>CFBundleVersion</key><string>$(date +%Y%m%d.%H%M)</string>
<key>LSMinimumSystemVersion</key><string>14.0</string>
<key>LSApplicationCategoryType</key><string>public.app-category.utilities</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
P
# The app offers to install this copy when the command is missing or older.
command=${HEAVY_COMMAND:-../target/release/heavy}
if [ -x "$command" ] && [ "$("$command" --version)" = "heavy $version" ]; then
  mkdir $new/Contents/Helpers
  cp "$command" $new/Contents/Helpers/heavy
  codesign --force --sign - $new/Contents/Helpers/heavy
fi
codesign --force --sign - $new
# Swap the finished app in; a copy that is already open keeps running until it is quit.
rm -rf build/Heavy.app
mv $new build/Heavy.app
rmdir build/new
echo "Built $PWD/build/Heavy.app ($version)"
