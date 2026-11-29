#!/usr/bin/env bash
# Builds Syphon.framework (universal arm64 + x86_64) for bundling into VertiStage.app.
#
# OBS Studio 32+ renders with Metal; Syphon builds older than commit 71351d4 (Syphon-Framework
# PR #103) publish blank frames to it, so this script refuses to build anything older.
#
#   scripts/build-syphon.sh [output-dir]        # default: apps/desktop/src-tauri/Frameworks
#   SYPHON_REF=<commit|tag> scripts/build-syphon.sh
set -euo pipefail

REQUIRED_COMMIT="71351d4"
REPO="https://github.com/Syphon/Syphon-Framework.git"
repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
out_dir="${1:-$repo_root/apps/desktop/src-tauri/Frameworks}"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "Syphon is macOS-only." >&2
  exit 1
fi

git clone --quiet "$REPO" "$work/Syphon-Framework"
cd "$work/Syphon-Framework"
if [[ -n "${SYPHON_REF:-}" ]]; then
  git checkout --quiet "$SYPHON_REF"
fi
if ! git merge-base --is-ancestor "$REQUIRED_COMMIT" HEAD; then
  echo "Syphon revision $(git rev-parse --short HEAD) predates $REQUIRED_COMMIT (OBS 32 Metal fix)." >&2
  exit 1
fi
echo "Building Syphon.framework at $(git rev-parse --short HEAD)…"

xcodebuild -quiet -project Syphon.xcodeproj -scheme Syphon -configuration Release \
  -derivedDataPath "$work/build" ARCHS="arm64 x86_64" ONLY_ACTIVE_ARCH=NO \
  MACOSX_DEPLOYMENT_TARGET=13.0 CODE_SIGNING_ALLOWED=NO build

framework="$(find "$work/build/Build/Products/Release" -maxdepth 1 -name Syphon.framework -print -quit)"
if [[ -z "$framework" ]]; then
  echo "xcodebuild did not produce Syphon.framework" >&2
  exit 1
fi
mkdir -p "$out_dir"
rm -rf "$out_dir/Syphon.framework"
cp -R "$framework" "$out_dir/"
git rev-parse HEAD > "$out_dir/Syphon.framework.revision"
echo "Syphon.framework → $out_dir"
