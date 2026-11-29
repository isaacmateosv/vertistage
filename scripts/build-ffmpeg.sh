#!/usr/bin/env bash
# Builds the LGPL FFmpeg that VertiStage bundles as `vertistage-ffmpeg` / `vertistage-ffprobe`:
# FFmpeg + dav1d (AV1) + OpenH264 (software H.264) + libsrt (SRT, encrypted with Mbed TLS), plus
# the header-only NVENC interface (Windows, Linux) and AMF interface (Windows). HTTPS/HLS/RTMPS
# use the operating system's TLS and trust store (SecureTransport on macOS, Schannel on Windows)
# or a static OpenSSL 3 LTS on Linux. No GPL or non-free code, no autodetected system libraries.
# Every source is verified: FFmpeg against its GPG release signature, the rest against pinned
# SHA-256 hashes or git commits. The licence texts of exactly the components linked for the
# target are copied next to the binaries.
#
#   scripts/build-ffmpeg.sh aarch64-apple-darwin       # macOS host (either architecture)
#   scripts/build-ffmpeg.sh x86_64-apple-darwin        # macOS host (either architecture)
#   scripts/build-ffmpeg.sh x86_64-unknown-linux-gnu   # Linux host
#   scripts/build-ffmpeg.sh x86_64-pc-windows-msvc     # Linux host, cross-compiled with mingw-w64
#
# Environment:
#   FFMPEG_VERSION   "latest" (default: the newest release on ffmpeg.org) or e.g. "9.1"
#   OUT_DIR          where the binaries go (default: apps/desktop/src-tauri/binaries)
#   BUILD_DIR        scratch space (default: target/ffmpeg-build/<target>)
#   JOBS             parallel jobs (default: CPU count)
#   FFMPEG_ALLOW_UNVERIFIED=1   continue without gpg (local experiments only; CI never sets it)
#   NO_ASM=1         build without nasm (slower decoding; for machines without nasm)
#
# Needs: a C/C++ toolchain, make, cmake, meson, ninja, pkg-config, nasm (unless NO_ASM=1), git,
# curl, xz, gpg (or FFMPEG_ALLOW_UNVERIFIED=1); zlib headers on Linux; mingw-w64 for the Windows
# target.
set -euo pipefail

TARGET="${1:?usage: build-ffmpeg.sh <target-triple>}"
REPO_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
OUT_DIR="${OUT_DIR:-$REPO_ROOT/apps/desktop/src-tauri/binaries}"
BUILD_DIR="${BUILD_DIR:-$REPO_ROOT/target/ffmpeg-build/$TARGET}"
# Several upstream Makefiles (OpenH264) break on paths with spaces: build elsewhere if needed.
if [[ "$BUILD_DIR" == *[[:space:]]* ]]; then
  BUILD_DIR="${TMPDIR:-/tmp}"
  BUILD_DIR="${BUILD_DIR%/}/vertistage-ffmpeg-build/$TARGET"
  [[ "$BUILD_DIR" != *[[:space:]]* ]] || { echo "error: set BUILD_DIR to a path without spaces" >&2; exit 1; }
fi
JOBS="${JOBS:-$(getconf _NPROCESSORS_ONLN 2>/dev/null || echo 4)}"
FFMPEG_VERSION="${FFMPEG_VERSION:-latest}"

# FFmpeg release signing key: "FFmpeg release signing key <ffmpeg-devel@ffmpeg.org>".
FFMPEG_KEY_FPR="FCF986EA15E6E293A5644F10B4322F04D67658D8"
DAV1D_VERSION="1.5.5"
DAV1D_SHA256="ca96b1d0ba3f01f55de7231d775892b64994ba061aaeeaaa4f662a390b3abf9e"
MBEDTLS_VERSION="3.6.8"
MBEDTLS_SHA256="bc54b818e87f49c0b3281dd85d24adaede0e63b4e822e3fbd49c005a38b9595b"
OPENSSL_VERSION="3.5.9"
OPENSSL_SHA256="603f5602e2eef00d77fbd429d34dcd5822bb301757a1bc9cdb24c670f1eb859a"
OPENH264_TAG="v2.7.0"
OPENH264_COMMIT="1bca62311e447fd9c39fc93de2c4b96cd5ce971c"
SRT_TAG="v1.5.7"
SRT_COMMIT="899348d8318eb9a3c5a5b6ec43c4a1114288773a"
NVCODEC_TAG="n12.1.14.0"
NVCODEC_COMMIT="1889e62e2d35ff7aa9baca2bceb14f053785e6f1"
AMF_TAG="v1.5.3"
AMF_COMMIT="57ee0cfb0e1a08d9041f77435653794c1b012be0"
MACOS_MIN="13.0"

log() { printf '\n==> %s\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

sha256_of() {
  if command -v sha256sum >/dev/null; then sha256sum "$1" | cut -d' ' -f1; else shasum -a 256 "$1" | cut -d' ' -f1; fi
}

fetch() { # url dest
  curl --fail --location --silent --show-error --proto '=https' --tlsv1.2 --retry 3 --output "$2" "$1"
}

fetch_verified() { # url dest sha256
  [[ -f "$2" && "$(sha256_of "$2")" == "$3" ]] && return 0
  fetch "$1" "$2"
  local actual
  actual="$(sha256_of "$2")"
  [[ "$actual" == "$3" ]] || die "SHA-256 mismatch for $1 (expected $3, got $actual)"
}

# Each dependency is rebuilt only when its version or DEPS_REVISION changes (bump DEPS_REVISION
# whenever a dependency's build commands change).
DEPS_REVISION=1
built() { [[ -f "$PREFIX/.built-$1-r$DEPS_REVISION" ]]; }
mark_built() { touch "$PREFIX/.built-$1-r$DEPS_REVISION"; }

git_at_commit() { # repo tag commit dest [sparse-path]
  local repo="$1" tag="$2" commit="$3" dest="$4" sparse="${5:-}"
  if [[ -d "$dest/.git" && "$(git -C "$dest" rev-parse HEAD)" == "$commit" ]]; then return 0; fi
  rm -rf "$dest"
  if [[ -n "$sparse" ]]; then
    git -c advice.detachedHead=false clone --quiet --depth 1 --branch "$tag" --filter=blob:none \
      --sparse "$repo" "$dest"
    git -C "$dest" sparse-checkout set "$sparse"
  else
    git -c advice.detachedHead=false clone --quiet --depth 1 --branch "$tag" "$repo" "$dest"
  fi
  local head
  head="$(git -C "$dest" rev-parse HEAD)"
  [[ "$head" == "$commit" ]] || die "$repo $tag resolved to $head, expected $commit"
}

# --- target configuration ------------------------------------------------------------------
HOST_OS="$(uname -s)"
EXE=""
CROSS=""
case "$TARGET" in
  aarch64-apple-darwin | x86_64-apple-darwin)
    [[ "$HOST_OS" == "Darwin" ]] || die "$TARGET must be built on macOS"
    OS=darwin
    ARCH="${TARGET%%-*}"
    CLANG_ARCH="$([[ "$ARCH" == aarch64 ]] && echo arm64 || echo x86_64)"
    export MACOSX_DEPLOYMENT_TARGET="$MACOS_MIN"
    CC="clang -arch $CLANG_ARCH"
    CXX="clang++ -arch $CLANG_ARCH"
    HOST_ARCH="$(uname -m)"
    [[ "$HOST_ARCH" == "$CLANG_ARCH" ]] || CROSS=1
    ;;
  x86_64-unknown-linux-gnu)
    [[ "$HOST_OS" == "Linux" ]] || die "$TARGET must be built on Linux"
    OS=linux; ARCH=x86_64; CC="${CC:-gcc}"; CXX="${CXX:-g++}"
    ;;
  x86_64-pc-windows-msvc | x86_64-pc-windows-gnu)
    [[ "$HOST_OS" == "Linux" ]] || die "$TARGET is cross-compiled on Linux with mingw-w64"
    OS=windows; ARCH=x86_64; EXE=".exe"; CROSS=1
    MINGW="x86_64-w64-mingw32"
    command -v "$MINGW-gcc" >/dev/null || die "install mingw-w64 ($MINGW-gcc)"
    # libsrt needs C++11 threads: use the POSIX threading-model compilers where the toolchain
    # ships both (Debian/Ubuntu), for every component so the C++ runtime matches.
    if command -v "$MINGW-g++-posix" >/dev/null; then
      MINGW_CC="$MINGW-gcc-posix"; MINGW_CXX="$MINGW-g++-posix"
    else
      MINGW_CC="$MINGW-gcc"; MINGW_CXX="$MINGW-g++"
    fi
    CC="$MINGW_CC"; CXX="$MINGW_CXX"
    ;;
  *) die "unsupported target $TARGET" ;;
esac

for tool in make cmake meson ninja pkg-config git curl; do
  command -v "$tool" >/dev/null || die "missing build tool: $tool"
done
if [[ -z "${NO_ASM:-}" ]] && ! command -v nasm >/dev/null; then
  die "nasm is missing (install it, or set NO_ASM=1 for a slower build)"
fi

SRC="$BUILD_DIR/src"
PREFIX="$BUILD_DIR/prefix"
mkdir -p "$SRC" "$PREFIX/lib/pkgconfig" "$PREFIX/include" "$OUT_DIR"
export PKG_CONFIG_PATH="$PREFIX/lib/pkgconfig"
export PKG_CONFIG_LIBDIR="$PREFIX/lib/pkgconfig"

# CMake and Meson cross/arch settings.
CMAKE_ARGS=(-DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX="$PREFIX"
  -DCMAKE_POSITION_INDEPENDENT_CODE=ON -DCMAKE_PREFIX_PATH="$PREFIX")
MESON_ARGS=(--prefix "$PREFIX" --libdir lib --buildtype release --default-library static)
case "$OS" in
  darwin)
    CMAKE_ARGS+=(-DCMAKE_OSX_ARCHITECTURES="$CLANG_ARCH" -DCMAKE_OSX_DEPLOYMENT_TARGET="$MACOS_MIN")
    MESON_ARGS+=(-Dc_args="-arch $CLANG_ARCH" -Dc_link_args="-arch $CLANG_ARCH")
    if [[ -n "$CROSS" ]]; then
      cat > "$BUILD_DIR/meson-cross.ini" <<EOF
[binaries]
c = 'clang'
cpp = 'clang++'
ar = 'ar'
strip = 'strip'
pkg-config = 'pkg-config'
[built-in options]
c_args = ['-arch', '$CLANG_ARCH', '-mmacosx-version-min=$MACOS_MIN']
c_link_args = ['-arch', '$CLANG_ARCH', '-mmacosx-version-min=$MACOS_MIN']
[host_machine]
system = 'darwin'
cpu_family = '$([[ "$ARCH" == aarch64 ]] && echo aarch64 || echo x86_64)'
cpu = '$CLANG_ARCH'
endian = 'little'
EOF
      MESON_ARGS=(--cross-file "$BUILD_DIR/meson-cross.ini" --prefix "$PREFIX" --libdir lib
        --buildtype release --default-library static)
    fi
    ;;
  windows)
    cat > "$BUILD_DIR/mingw.cmake" <<EOF
set(CMAKE_SYSTEM_NAME Windows)
set(CMAKE_SYSTEM_PROCESSOR x86_64)
set(CMAKE_C_COMPILER $MINGW_CC)
set(CMAKE_CXX_COMPILER $MINGW_CXX)
set(CMAKE_RC_COMPILER $MINGW-windres)
set(CMAKE_FIND_ROOT_PATH /usr/$MINGW $PREFIX)
set(CMAKE_FIND_ROOT_PATH_MODE_PROGRAM NEVER)
set(CMAKE_FIND_ROOT_PATH_MODE_LIBRARY ONLY)
set(CMAKE_FIND_ROOT_PATH_MODE_INCLUDE ONLY)
EOF
    CMAKE_ARGS+=(-DCMAKE_TOOLCHAIN_FILE="$BUILD_DIR/mingw.cmake")
    cat > "$BUILD_DIR/meson-cross.ini" <<EOF
[binaries]
c = '$MINGW_CC'
cpp = '$MINGW_CXX'
ar = '$MINGW-ar'
strip = '$MINGW-strip'
windres = '$MINGW-windres'
pkg-config = 'pkg-config'
[host_machine]
system = 'windows'
cpu_family = 'x86_64'
cpu = 'x86_64'
endian = 'little'
EOF
    MESON_ARGS=(--cross-file "$BUILD_DIR/meson-cross.ini" --prefix "$PREFIX" --libdir lib
      --buildtype release --default-library static)
    ;;
esac

# --- FFmpeg source ---------------------------------------------------------------------------
if [[ "$FFMPEG_VERSION" == "latest" ]]; then
  FFMPEG_VERSION="$(curl -fsS --proto '=https' https://ffmpeg.org/releases/ |
    grep -oE 'ffmpeg-[0-9]+\.[0-9]+(\.[0-9]+)?\.tar\.xz"' | sed -E 's/^ffmpeg-//; s/\.tar\.xz"$//' |
    sort -t. -k1,1n -k2,2n -k3,3n | tail -1)"
  [[ -n "$FFMPEG_VERSION" ]] || die "could not determine the latest FFmpeg release"
fi
log "FFmpeg $FFMPEG_VERSION for $TARGET"
FFMPEG_TARBALL="$SRC/ffmpeg-$FFMPEG_VERSION.tar.xz"
if [[ ! -f "$FFMPEG_TARBALL" ]]; then
  fetch "https://ffmpeg.org/releases/ffmpeg-$FFMPEG_VERSION.tar.xz" "$FFMPEG_TARBALL"
fi
fetch "https://ffmpeg.org/releases/ffmpeg-$FFMPEG_VERSION.tar.xz.asc" "$FFMPEG_TARBALL.asc"
if command -v gpg >/dev/null; then
  GNUPGHOME="$(mktemp -d)"; export GNUPGHOME
  fetch https://ffmpeg.org/ffmpeg-devel.asc "$GNUPGHOME/ffmpeg-devel.asc"
  gpg --batch --quiet --import "$GNUPGHOME/ffmpeg-devel.asc"
  gpg --batch --with-colons --fingerprint | grep -q "^fpr:::::::::$FFMPEG_KEY_FPR:" ||
    die "ffmpeg-devel.asc does not contain the pinned FFmpeg release key"
  gpg --batch --status-fd 1 --verify "$FFMPEG_TARBALL.asc" "$FFMPEG_TARBALL" 2>/dev/null |
    grep -qE "^\[GNUPG:\] VALIDSIG .* $FFMPEG_KEY_FPR\$" ||
    die "FFmpeg $FFMPEG_VERSION: GPG signature check failed"
  rm -rf "$GNUPGHOME"; unset GNUPGHOME
  FFMPEG_VERIFIED="GPG signature verified with key $FFMPEG_KEY_FPR"
  echo "$FFMPEG_VERIFIED"
elif [[ -n "${FFMPEG_ALLOW_UNVERIFIED:-}" ]]; then
  FFMPEG_VERIFIED="NOT signature-verified (local build with FFMPEG_ALLOW_UNVERIFIED)"
  echo "warning: gpg not found; FFmpeg source NOT signature-verified (FFMPEG_ALLOW_UNVERIFIED)" >&2
else
  die "gpg is required to verify the FFmpeg source (or set FFMPEG_ALLOW_UNVERIFIED=1 locally)"
fi

# --- dependencies ----------------------------------------------------------------------------
if built "dav1d-$DAV1D_VERSION"; then log "dav1d $DAV1D_VERSION (cached)"; else
log "dav1d $DAV1D_VERSION"
fetch_verified "https://downloads.videolan.org/pub/videolan/dav1d/$DAV1D_VERSION/dav1d-$DAV1D_VERSION.tar.xz" \
  "$SRC/dav1d.tar.xz" "$DAV1D_SHA256"
rm -rf "$SRC/dav1d" && mkdir -p "$SRC/dav1d" && tar -xJf "$SRC/dav1d.tar.xz" -C "$SRC/dav1d" --strip-components 1
DAV1D_ASM="true"; [[ -n "${NO_ASM:-}" ]] && DAV1D_ASM="false"
meson setup "${MESON_ARGS[@]}" -Denable_tools=false -Denable_tests=false -Denable_asm="$DAV1D_ASM" \
  "$SRC/dav1d/build" "$SRC/dav1d" >/dev/null
ninja -C "$SRC/dav1d/build" -j "$JOBS" install >/dev/null
mark_built "dav1d-$DAV1D_VERSION"; fi

if built "mbedtls-$MBEDTLS_VERSION"; then log "Mbed TLS $MBEDTLS_VERSION (cached)"; else
log "Mbed TLS $MBEDTLS_VERSION"
fetch_verified "https://github.com/Mbed-TLS/mbedtls/releases/download/mbedtls-$MBEDTLS_VERSION/mbedtls-$MBEDTLS_VERSION.tar.bz2" \
  "$SRC/mbedtls.tar.bz2" "$MBEDTLS_SHA256"
rm -rf "$SRC/mbedtls" && mkdir -p "$SRC/mbedtls" && tar -xjf "$SRC/mbedtls.tar.bz2" -C "$SRC/mbedtls" --strip-components 1
cmake -S "$SRC/mbedtls" -B "$SRC/mbedtls/build" "${CMAKE_ARGS[@]}" -DENABLE_PROGRAMS=OFF \
  -DENABLE_TESTING=OFF -DUSE_SHARED_MBEDTLS_LIBRARY=OFF -DUSE_STATIC_MBEDTLS_LIBRARY=ON >/dev/null
cmake --build "$SRC/mbedtls/build" -j "$JOBS" --target install >/dev/null
mark_built "mbedtls-$MBEDTLS_VERSION"; fi

if built "openh264-$OPENH264_TAG"; then log "OpenH264 $OPENH264_TAG (cached)"; else
log "OpenH264 $OPENH264_TAG"
git_at_commit https://github.com/cisco/openh264.git "$OPENH264_TAG" "$OPENH264_COMMIT" "$SRC/openh264"
OH264_ARGS=(PREFIX="$PREFIX" "-j$JOBS")
case "$OS" in
  darwin) OH264_ARGS+=(OS=darwin ARCH="$CLANG_ARCH") ;;
  linux) OH264_ARGS+=(OS=linux ARCH=x86_64) ;;
  windows) OH264_ARGS+=(OS=mingw_nt ARCH=x86_64 CC="$MINGW_CC" CXX="$MINGW_CXX" AR="$MINGW-ar") ;;
esac
[[ -n "${NO_ASM:-}" ]] && OH264_ARGS+=(USE_ASM=No)
make -C "$SRC/openh264" "${OH264_ARGS[@]}" clean >/dev/null 2>&1 || true
make -C "$SRC/openh264" "${OH264_ARGS[@]}" install-static >/dev/null
mark_built "openh264-$OPENH264_TAG"; fi

if built "srt-$SRT_TAG"; then log "SRT $SRT_TAG (cached)"; else
log "SRT $SRT_TAG"
git_at_commit https://github.com/Haivision/srt.git "$SRT_TAG" "$SRT_COMMIT" "$SRC/srt"
cmake -S "$SRC/srt" -B "$SRC/srt/build" "${CMAKE_ARGS[@]}" -DENABLE_SHARED=OFF -DENABLE_STATIC=ON \
  -DENABLE_APPS=OFF -DENABLE_UNITTESTS=OFF -DUSE_ENCLIB=mbedtls -DENABLE_STDCXX_SYNC=ON \
  -DMBEDTLS_PREFIX="$PREFIX" -DMBEDTLS_INCLUDE_DIRS="$PREFIX/include" \
  -DMBEDTLS_LIBRARIES="$PREFIX/lib/libmbedtls.a;$PREFIX/lib/libmbedx509.a;$PREFIX/lib/libmbedcrypto.a" >/dev/null
cmake --build "$SRC/srt/build" -j "$JOBS" --target install >/dev/null
mark_built "srt-$SRT_TAG"; fi
# libsrt's pkg-config files list Mbed TLS as absolute archive paths, which FFmpeg's configure
# places before -lsrt; GNU ld resolves archives left to right, so use -l flags instead. They also
# carry CMake's implicit C++ link libraries: on Windows -lgcc_s is the import library of
# libgcc_s_seh-1.dll and clashes with the static unwinder that -static links (_Unwind_Resume).
for pc in "$PREFIX/lib/pkgconfig/srt.pc" "$PREFIX/lib/pkgconfig/haisrt.pc"; do
  [[ -f "$pc" ]] || continue
  sed -E 's#[^[:space:]]*/libmbed(tls|x509|crypto)\.a#-lmbed\1#g' "$pc" > "$pc.tmp" && mv "$pc.tmp" "$pc"
  if [[ "$OS" == windows ]]; then
    sed -E -e ':a' -e 's/(^|[[:space:]])-lgcc_s([[:space:]]|$)/\1\2/' -e 'ta' "$pc" > "$pc.tmp" &&
      mv "$pc.tmp" "$pc"
  fi
done

if [[ "$OS" == linux ]]; then
  if built "openssl-$OPENSSL_VERSION"; then log "OpenSSL $OPENSSL_VERSION (cached)"; else
  log "OpenSSL $OPENSSL_VERSION"
  fetch_verified "https://github.com/openssl/openssl/releases/download/openssl-$OPENSSL_VERSION/openssl-$OPENSSL_VERSION.tar.gz" \
    "$SRC/openssl.tar.gz" "$OPENSSL_SHA256"
  rm -rf "$SRC/openssl" && mkdir -p "$SRC/openssl" && tar -xzf "$SRC/openssl.tar.gz" -C "$SRC/openssl" --strip-components 1
  # /etc/ssl is where most distributions keep their CA store; the engine also sets
  # SSL_CERT_FILE to the distribution's bundle for every FFmpeg process.
  (cd "$SRC/openssl" && ./Configure linux-x86_64 no-shared no-tests no-docs --prefix="$PREFIX" \
    --libdir=lib --openssldir=/etc/ssl) >/dev/null
  make -C "$SRC/openssl" -j "$JOBS" build_libs >/dev/null
  make -C "$SRC/openssl" install_dev >/dev/null
  mark_built "openssl-$OPENSSL_VERSION"; fi
fi

if [[ "$OS" != darwin ]]; then
  log "nv-codec-headers $NVCODEC_TAG"
  git_at_commit https://github.com/FFmpeg/nv-codec-headers.git "$NVCODEC_TAG" "$NVCODEC_COMMIT" "$SRC/nv-codec-headers"
  make -C "$SRC/nv-codec-headers" PREFIX="$PREFIX" install >/dev/null
fi
if [[ "$OS" == windows ]]; then
  log "AMF headers $AMF_TAG"
  git_at_commit https://github.com/GPUOpen-LibrariesAndSDKs/AMF.git "$AMF_TAG" "$AMF_COMMIT" "$SRC/amf" amf/public/include
  rm -rf "$PREFIX/include/AMF" && cp -R "$SRC/amf/amf/public/include" "$PREFIX/include/AMF"
fi

# --- FFmpeg ----------------------------------------------------------------------------------
log "configure FFmpeg $FFMPEG_VERSION"
rm -rf "$SRC/ffmpeg" && mkdir -p "$SRC/ffmpeg" && tar -xJf "$FFMPEG_TARBALL" -C "$SRC/ffmpeg" --strip-components 1
FF_ARGS=(
  --prefix="$PREFIX"
  --disable-gpl --disable-nonfree --enable-version3
  --disable-autodetect
  --enable-static --disable-shared
  --disable-doc --disable-ffplay --disable-debug --enable-stripping
  --enable-libdav1d --enable-libopenh264 --enable-libsrt
  --pkg-config=pkg-config --pkg-config-flags=--static
  --extra-cflags="-I$PREFIX/include" --extra-ldflags="-L$PREFIX/lib"
)
[[ -n "${NO_ASM:-}" ]] && FF_ARGS+=(--disable-x86asm)
case "$OS" in
  darwin)
    FF_ARGS+=(--cc="$CC" --cxx="$CXX" --enable-securetransport --enable-videotoolbox --enable-audiotoolbox
      --enable-avfoundation --enable-zlib --enable-bzlib
      --extra-cflags="-mmacosx-version-min=$MACOS_MIN" --extra-ldflags="-mmacosx-version-min=$MACOS_MIN")
    [[ -n "$CROSS" ]] && FF_ARGS+=(--enable-cross-compile --arch="$CLANG_ARCH" --target-os=darwin)
    FF_ARGS+=(--extra-libs="-lc++")
    ;;
  linux)
    FF_ARGS+=(--cc="$CC" --cxx="$CXX" --enable-openssl --enable-zlib --enable-ffnvcodec --enable-nvenc
      --enable-cuvid --enable-nvdec --extra-libs="-lstdc++ -lpthread -lm")
    ;;
  windows)
    FF_ARGS+=(--enable-cross-compile --target-os=mingw32 --arch=x86_64 --cross-prefix="$MINGW-"
      --cc="$MINGW_CC" --cxx="$MINGW_CXX"
      --enable-schannel --enable-ffnvcodec --enable-nvenc --enable-nvdec --enable-amf --enable-mediafoundation
      --enable-d3d11va --enable-dxva2 --enable-w32threads
      --disable-filter=amf_capture
      --extra-ldflags="-static" --extra-libs="-lstdc++ -lws2_32 -lbcrypt -liphlpapi")
    ;;
esac
(cd "$SRC/ffmpeg" && ./configure "${FF_ARGS[@]}") > "$BUILD_DIR/configure.log" 2>&1 || {
  tail -40 "$BUILD_DIR/configure.log"; tail -60 "$SRC/ffmpeg/ffbuild/config.log" 2>/dev/null; die "FFmpeg configure failed"
}
grep -q "^License: LGPL version 3 or later" "$BUILD_DIR/configure.log" ||
  die "FFmpeg is not configured as LGPL: $(grep '^License:' "$BUILD_DIR/configure.log")"

log "build FFmpeg"
make -C "$SRC/ffmpeg" -j "$JOBS" >/dev/null

log "install into $OUT_DIR"
install -m 0755 "$SRC/ffmpeg/ffmpeg$EXE" "$OUT_DIR/vertistage-ffmpeg-$TARGET$EXE"
install -m 0755 "$SRC/ffmpeg/ffprobe$EXE" "$OUT_DIR/vertistage-ffprobe-$TARGET$EXE"
# Licence texts of the components linked into this target (see the dependency steps above).
LIC_DIR="$OUT_DIR/licenses/ffmpeg"
LICENSE_FILES=(COPYING.LGPLv3 COPYING.LGPLv2.1 COPYING.GPLv3 dav1d-COPYING mbedtls-LICENSE
  openh264-LICENSE srt-LICENSE)
if [[ "$OS" == linux ]]; then LICENSE_FILES+=(openssl-LICENSE.txt); fi
if [[ "$OS" != darwin ]]; then LICENSE_FILES+=(nv-codec-headers-LICENSE); fi
if [[ "$OS" == windows ]]; then LICENSE_FILES+=(AMF-LICENSE); fi
rm -rf "$LIC_DIR" && mkdir -p "$LIC_DIR"
for f in "${LICENSE_FILES[@]}"; do cp "$REPO_ROOT/licenses/ffmpeg/$f" "$LIC_DIR/"; done
{
  echo "VertiStage bundled FFmpeg — $TARGET"
  echo "Built $(date -u +%Y-%m-%dT%H:%M:%SZ) by scripts/build-ffmpeg.sh"
  echo
  echo "FFmpeg $FFMPEG_VERSION  https://ffmpeg.org/releases/ffmpeg-$FFMPEG_VERSION.tar.xz — $FFMPEG_VERIFIED"
  echo "dav1d $DAV1D_VERSION  sha256 $DAV1D_SHA256"
  echo "Mbed TLS $MBEDTLS_VERSION  sha256 $MBEDTLS_SHA256 (SRT encryption)"
  case "$OS" in
    darwin) echo "TLS: SecureTransport (macOS trust store)" ;;
    windows) echo "TLS: Schannel (Windows trust store)" ;;
    linux) echo "TLS: OpenSSL $OPENSSL_VERSION  sha256 $OPENSSL_SHA256" ;;
  esac
  echo "OpenH264 $OPENH264_TAG  commit $OPENH264_COMMIT"
  echo "SRT $SRT_TAG  commit $SRT_COMMIT"
  [[ "$OS" != darwin ]] && echo "nv-codec-headers $NVCODEC_TAG  commit $NVCODEC_COMMIT"
  [[ "$OS" == windows ]] && echo "AMF headers $AMF_TAG  commit $AMF_COMMIT"
  echo
  grep '^License:' "$BUILD_DIR/configure.log"
  echo
  echo "configure ${FF_ARGS[*]//$PREFIX/<prefix>}"
} > "$LIC_DIR/BUILD-INFO.txt"
echo "FFmpeg $FFMPEG_VERSION ready: $OUT_DIR/vertistage-ffmpeg-$TARGET$EXE"
