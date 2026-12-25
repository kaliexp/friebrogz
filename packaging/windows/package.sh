#!/usr/bin/env bash
# Usage: package.sh <cargo-profile-dir> [out-dir]
#   e.g. package.sh target/production        (out-dir defaults to dist)
# Run from Git Bash on Windows. Writes dist/friebrogz-<version>-windows-<arch>.zip with
# friebrogz.exe, the ANGLE DLLs and the VC++ runtime DLLs: the same set servo's mach puts
# next to its exe (copy_windows_dlls_to_build_directory in python/servo/build_commands.py),
# minus GStreamer, which Friebrogz does not use on Windows.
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
case "$arch" in
    x86_64) vs_arch=x64 ;;
    aarch64 | arm64) vs_arch=arm64 ;;
    *) die "unsupported architecture: $arch" ;;
esac
name="friebrogz-$version-windows-$arch"
exe="$profile_dir/friebrogz.exe"
[ -f "$exe" ] || die "missing binary: $exe"

# The no-wgl build runs on ANGLE. mozangle links libEGL.dll and libGLESv2.dll into its build
# script's OUT_DIR, and cargo does not copy them next to the exe. When a restored cache left
# several mozangle build dirs, the newest wins.
egl=
for f in "$profile_dir"/build/mozangle-*/out/libEGL.dll; do
    if [ -f "$f" ] && { [ -z "$egl" ] || [ "$f" -nt "$egl" ]; }; then
        egl=$f
    fi
done
if [ -z "$egl" ] || [ ! -f "${egl%/*}/libGLESv2.dll" ]; then
    die "missing ANGLE libraries libEGL.dll and libGLESv2.dll under $profile_dir/build/mozangle-*/out"
fi
angle_dir=${egl%/*}

# Rust's MSVC target and the ANGLE DLLs use the dynamic VC++ runtime. Ship it next to the exe
# (servo's package_msvc_dlls does the same) so PCs without the VC++ Redistributable can start
# the browser. Windows 10 and later already include the UCRT.
vswhere=$(command -v vswhere.exe || echo "/c/Program Files (x86)/Microsoft Visual Studio/Installer/vswhere.exe")
vs=$("$vswhere" -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 \
    -property installationPath | tr -d '\r') || die "vswhere failed: $vswhere"
[ -n "$vs" ] || die "vswhere found no Visual Studio with the C++ build tools"
vs=$(cygpath -u "$vs")
crt=
for d in "$vs"/VC/Redist/MSVC/14.*/"$vs_arch"/Microsoft.VC*.CRT; do
    if [ -d "$d" ]; then
        crt=$d
    fi
done
[ -n "$crt" ] || die "no VC++ runtime under $vs/VC/Redist/MSVC/14.*/$vs_arch"

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
pkg="$stage/$name"
mkdir -p "$pkg"
cp "$exe" "$angle_dir/libEGL.dll" "$angle_dir/libGLESv2.dll" "$crt"/*.dll \
    "$root/packaging/icons/friebrogz.ico" "$pkg/"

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
