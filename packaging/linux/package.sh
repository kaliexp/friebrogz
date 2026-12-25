#!/usr/bin/env bash
# Usage: package.sh <cargo-profile-dir> [out-dir]
#   e.g. package.sh target/production        (out-dir defaults to dist)
# Writes dist/friebrogz-<version>-linux-<arch>.tar.gz containing the binary, the
# .desktop file, hicolor icons and install.sh (installs into ~/.local).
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
name="friebrogz-$version-linux-$arch"
bin="$profile_dir/friebrogz"
[ -f "$bin" ] || { echo "missing binary: $bin" >&2; exit 1; }

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
pkg="$stage/$name"

install -Dm755 "$bin" "$pkg/friebrogz"
install -Dm755 "$here/install.sh" "$pkg/install.sh"
install -Dm644 "$here/friebrogz.desktop" "$pkg/share/applications/friebrogz.desktop"
for size in 16 32 48 64 128 256 512; do
    install -Dm644 "$root/packaging/icons/friebrogz-$size.png" \
        "$pkg/share/icons/hicolor/${size}x${size}/apps/friebrogz.png"
done

mkdir -p "$out_dir"
tar -C "$stage" --owner=0 --group=0 -czf "$out_dir/$name.tar.gz" "$name"
echo "$out_dir/$name.tar.gz"
