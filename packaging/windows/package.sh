#!/usr/bin/env bash
# Usage: package.sh <cargo-profile-dir> [out-dir]
#   e.g. package.sh target/production        (out-dir defaults to dist)
# Run from Git Bash on Windows. Writes dist/friebrogz-<version>-windows-<arch>.zip with
# friebrogz.exe and every .dll next to it in the profile dir. Servo's own packaging copies
# the same way (copy_windows_dependencies in python/servo/package_commands.py): the
# no-wgl build runs on ANGLE, and mozangle's build leaves libEGL.dll and libGLESv2.dll
# in the profile dir.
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
name="friebrogz-$version-windows-$arch"
[ -f "$profile_dir/friebrogz.exe" ] || { echo "missing binary: $profile_dir/friebrogz.exe" >&2; exit 1; }
for dll in libEGL.dll libGLESv2.dll; do
    [ -f "$profile_dir/$dll" ] || { echo "missing ANGLE library: $profile_dir/$dll" >&2; exit 1; }
done

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
pkg="$stage/$name"
mkdir -p "$pkg"
cp "$profile_dir/friebrogz.exe" "$pkg/"
for f in "$profile_dir"/*.dll; do
    cp "$f" "$pkg/"
done
cp "$root/packaging/icons/friebrogz.ico" "$pkg/"

mkdir -p "$out_dir"
out_abs=$(cd "$out_dir" && pwd)
rm -f "$out_abs/$name.zip"
if command -v zip >/dev/null 2>&1; then
    (cd "$stage" && zip -qr "$out_abs/$name.zip" "$name")
else
    # Git Bash ships no zip; PowerShell is always present on Windows runners.
    src_win=$(cygpath -w "$pkg")
    dst_win=$(cygpath -w "$out_abs/$name.zip")
    powershell.exe -NoProfile -Command \
        "Compress-Archive -Path '$src_win' -DestinationPath '$dst_win' -Force"
fi
echo "$out_dir/$name.zip"
