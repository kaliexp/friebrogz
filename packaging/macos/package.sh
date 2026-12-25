#!/usr/bin/env bash
# Usage: package.sh <cargo-profile-dir> [out-dir]
#   e.g. package.sh target/production        (out-dir defaults to dist)
# Builds Friebrogz.app (ad-hoc signed) and wraps it in dist/friebrogz-<version>-macos-<arch>.dmg.
# Falls back to a .zip when hdiutil fails (e.g. sandboxed or headless runners).
set -euo pipefail

profile_dir=${1:?usage: package.sh <cargo-profile-dir> [out-dir]}
out_dir=${2:-dist}
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
root=$(cd "$here/../.." && pwd)
# shellcheck source-path=SCRIPTDIR/..
# shellcheck source=lib.sh
. "$here/../lib.sh"

version=$(friebrogz_version "$root")
arch=$(uname -m)
name="friebrogz-$version-macos-$arch"
bin="$profile_dir/friebrogz"
[ -f "$bin" ] || { echo "missing binary: $bin" >&2; exit 1; }

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
app="$stage/Friebrogz.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
install -m755 "$bin" "$app/Contents/MacOS/friebrogz"

cat >"$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>Friebrogz</string>
    <key>CFBundleDisplayName</key>
    <string>Friebrogz</string>
    <key>CFBundleIdentifier</key>
    <string>io.github.kaliexp.friebrogz</string>
    <key>CFBundleExecutable</key>
    <string>friebrogz</string>
    <key>CFBundleIconFile</key>
    <string>friebrogz</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleShortVersionString</key>
    <string>$version</string>
    <key>CFBundleVersion</key>
    <string>$version</string>
    <key>LSMinimumSystemVersion</key>
    <string>13.0</string>
    <key>LSApplicationCategoryType</key>
    <string>public.app-category.productivity</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>CFBundleURLTypes</key>
    <array>
        <dict>
            <key>CFBundleURLName</key>
            <string>Web site URL</string>
            <key>CFBundleURLSchemes</key>
            <array>
                <string>http</string>
                <string>https</string>
            </array>
        </dict>
    </array>
</dict>
</plist>
PLIST

# icns from the pre-rendered PNGs
iconset="$stage/friebrogz.iconset"
mkdir -p "$iconset"
icons="$root/packaging/icons"
cp "$icons/friebrogz-16.png" "$iconset/icon_16x16.png"
cp "$icons/friebrogz-32.png" "$iconset/icon_16x16@2x.png"
cp "$icons/friebrogz-32.png" "$iconset/icon_32x32.png"
cp "$icons/friebrogz-64.png" "$iconset/icon_32x32@2x.png"
cp "$icons/friebrogz-128.png" "$iconset/icon_128x128.png"
cp "$icons/friebrogz-256.png" "$iconset/icon_128x128@2x.png"
cp "$icons/friebrogz-256.png" "$iconset/icon_256x256.png"
cp "$icons/friebrogz-512.png" "$iconset/icon_256x256@2x.png"
cp "$icons/friebrogz-512.png" "$iconset/icon_512x512.png"
cp "$icons/friebrogz-1024.png" "$iconset/icon_512x512@2x.png"
iconutil -c icns "$iconset" -o "$app/Contents/Resources/friebrogz.icns"

codesign --force --deep --sign - "$app"
codesign --verify --deep --strict "$app"

mkdir -p "$out_dir"
dmg_root="$stage/dmg"
mkdir -p "$dmg_root"
cp -R "$app" "$dmg_root/"
ln -s /Applications "$dmg_root/Applications"

if hdiutil create -volname Friebrogz -srcfolder "$dmg_root" -ov -format UDZO "$out_dir/$name.dmg"; then
    echo "$out_dir/$name.dmg"
else
    echo "hdiutil failed; writing zip instead" >&2
    rm -f "$out_dir/$name.dmg" "$out_dir/$name.zip"
    ditto -c -k --keepParent "$app" "$out_dir/$name.zip"
    echo "$out_dir/$name.zip"
fi
