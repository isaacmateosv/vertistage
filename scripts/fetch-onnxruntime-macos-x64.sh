#!/usr/bin/env bash
# Fetches libonnxruntime.dylib for Intel macOS builds (the x86_64 build of VertiStage loads ONNX
# Runtime dynamically; Apple Silicon, Windows and Linux link it statically).
#
# Source: the official Microsoft.ML.OnnxRuntime NuGet package, verified against the SHA-512
# published in NuGet's catalog. 1.23.2 is the last release with an osx-x64 binary.
#
#   scripts/fetch-onnxruntime-macos-x64.sh [output-dir]   # default: apps/desktop/src-tauri/Frameworks
#   ORT_NOTICES_DIR=licenses/onnxruntime scripts/fetch-onnxruntime-macos-x64.sh   # also extract
#                                                     # LICENSE + ThirdPartyNotices.txt
set -euo pipefail

VERSION="1.23.2"
SHA512_BASE64="sVAnmG5xfi4JW7YU70jY6z4kSWaCt39tnyRHnqy7QlLIHA4RZ+mBBnzKUKAjhJYyTyPDPy92Wui7MY/kFgs2mA=="
URL="https://api.nuget.org/v3-flatcontainer/microsoft.ml.onnxruntime/${VERSION}/microsoft.ml.onnxruntime.${VERSION}.nupkg"
ENTRY="runtimes/osx-x64/native/libonnxruntime.dylib"

repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
out_dir="${1:-$repo_root/apps/desktop/src-tauri/Frameworks}"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

echo "Downloading ONNX Runtime ${VERSION} (NuGet)…"
curl --fail --location --silent --show-error --proto '=https' --tlsv1.2 \
  --output "$work/ort.nupkg" "$URL"

actual="$(openssl dgst -sha512 -binary "$work/ort.nupkg" | openssl base64 -A)"
if [[ "$actual" != "$SHA512_BASE64" ]]; then
  echo "SHA-512 mismatch for $URL" >&2
  echo "  expected $SHA512_BASE64" >&2
  echo "  actual   $actual" >&2
  exit 1
fi

unzip -q -o "$work/ort.nupkg" "$ENTRY" LICENSE ThirdPartyNotices.txt -d "$work/pkg"
mkdir -p "$out_dir"
install -m 0644 "$work/pkg/$ENTRY" "$out_dir/libonnxruntime.dylib"
if [[ -n "${ORT_NOTICES_DIR:-}" ]]; then
  mkdir -p "$ORT_NOTICES_DIR"
  install -m 0644 "$work/pkg/LICENSE" "$ORT_NOTICES_DIR/LICENSE"
  install -m 0644 "$work/pkg/ThirdPartyNotices.txt" "$ORT_NOTICES_DIR/ThirdPartyNotices.txt"
  echo "Installed ONNX Runtime notices into $ORT_NOTICES_DIR"
fi
lipo -archs "$out_dir/libonnxruntime.dylib" 2>/dev/null || true
echo "Installed $out_dir/libonnxruntime.dylib"
