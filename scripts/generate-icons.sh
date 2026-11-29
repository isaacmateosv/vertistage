#!/usr/bin/env bash
# Regenerates every platform icon from the SVG masters in assets/.
#
#   assets/icon.svg          -> apps/desktop/src-tauri/icons/{*.png, icon.icns, icon.ico}
#   assets/tray-template.svg -> apps/desktop/src-tauri/icons/tray/*.png (macOS template image)
#
# Requires `pnpm install` at the repository root (it provides the Tauri CLI).
set -euo pipefail

repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
icons_dir="$repo_root/apps/desktop/src-tauri/icons"
cd "$repo_root"

pnpm exec tauri icon assets/icon.svg --output "$icons_dir"
# VertiStage is desktop-only: drop the mobile icon sets `tauri icon` also emits.
rm -rf "$icons_dir/android" "$icons_dir/ios"

# Menu-bar template image at 18 pt for @1x, @2x and @3x displays.
rm -rf "$icons_dir/tray"
pnpm exec tauri icon assets/tray-template.svg --output "$icons_dir/tray" --png 18 --png 36 --png 54

echo "Icons written to $icons_dir"
