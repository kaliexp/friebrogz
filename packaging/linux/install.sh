#!/usr/bin/env bash
# Installs Friebrogz for the current user. PREFIX overrides ~/.local.
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
prefix="${PREFIX:-$HOME/.local}"

install -Dm755 "$here/friebrogz" "$prefix/bin/friebrogz"

# Absolute Exec path so the launcher works when ~/.local/bin is not on PATH.
mkdir -p "$prefix/share/applications"
sed "s|^Exec=friebrogz|Exec=$prefix/bin/friebrogz|" \
    "$here/share/applications/friebrogz.desktop" >"$prefix/share/applications/friebrogz.desktop"

for icon in "$here"/share/icons/hicolor/*/apps/friebrogz.png; do
    size=$(basename "$(dirname "$(dirname "$icon")")")
    install -Dm644 "$icon" "$prefix/share/icons/hicolor/$size/apps/friebrogz.png"
done

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$prefix/share/applications" >/dev/null 2>&1 || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -t "$prefix/share/icons/hicolor" >/dev/null 2>&1 || true
fi

echo "Friebrogz installed to $prefix"
