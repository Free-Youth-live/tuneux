#!/usr/bin/env bash
# 构建 Android 用 LGPL FFmpeg 动态库与进程内解码桥。
# 用法：bash platform/android/build-ffmpeg.sh [arm64-v8a]
set -euo pipefail

ABI_REQUEST="${1:-arm64-v8a}"
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
PIN="$ROOT/tools/ffmpeg-pin.toml"
MATERIALS="$ROOT/../ffmpeg"
OUT="${FFMPEG_ANDROID_OUT:-$MATERIALS/build-android}"
JNI="$ROOT/platform/android/app/src/main/jniLibs"
ASSETS="$ROOT/platform/android/app/build/ffmpeg-assets/ffmpeg"
API=29
source "$ROOT/platform/android/host-env.sh"

pin_get() { grep -E "^$1 =" "$PIN" | head -1 | sed -E 's/^[^=]+= *"([^"]*)".*/\1/'; }
FF_VERSION="$(pin_get version)"
FF_URL="$(pin_get url)"
FF_SHA256="$(pin_get sha256)"
[ -n "$FF_VERSION" ] && [ -n "$FF_URL" ] && [ -n "$FF_SHA256" ] || {
    echo "FFmpeg pin 解析失败" >&2
    exit 1
}
case "$ABI_REQUEST" in
    arm64-v8a) ABIS=(arm64-v8a) ;;
    *) echo "未知 ABI：$ABI_REQUEST（Android 仅支持 arm64-v8a）" >&2; exit 1 ;;
esac
[ -n "$OUT" ] && [ "$OUT" != "/" ] || { echo "非法输出目录" >&2; exit 1; }
rm -rf "$JNI/x86_64"

NDK_DIR=""
for candidate in "${ANDROID_NDK_HOME:-}" "${ANDROID_NDK_HOME:-}"/* /g/dev/android/sdk/ndk/*; do
    if [ -d "$candidate/toolchains/llvm" ]; then
        NDK_DIR="$candidate"
        break
    fi
done
[ -n "$NDK_DIR" ] || { echo "未找到 Android NDK" >&2; exit 1; }
TOOLCHAIN="$NDK_DIR/toolchains/llvm/prebuilt/$HOST_PREBUILT"
[ -x "$TOOLCHAIN/bin/clang$EXE_SUFFIX" ] || { echo "未找到 NDK clang：$TOOLCHAIN" >&2; exit 1; }
if [ "$HOST_KIND" = windows ]; then
    HOST_CC_DEFAULT="$TOOLCHAIN/bin/clang.exe --target=x86_64-pc-windows-msvc"
else
    HOST_CC_DEFAULT=cc
fi
HOST_CC="${HOST_CC:-$HOST_CC_DEFAULT}"
MAKE_BIN="${MAKE:-}"
if [ -z "$MAKE_BIN" ]; then
    if command -v make >/dev/null 2>&1; then
        MAKE_BIN="$(command -v make)"
    elif [ "$HOST_KIND" = windows ]; then
        MAKE_BIN="$MATERIALS/build-tools/msys-root/usr/bin/make.exe"
    fi
fi
[ -x "$MAKE_BIN" ] || { echo "未找到 GNU Make；可设置 MAKE" >&2; exit 1; }

mkdir -p "$OUT"
TARBALL="$MATERIALS/ffmpeg-$FF_VERSION.tar.xz"
if [ ! -f "$TARBALL" ]; then
    echo "下载官方源码：$FF_URL"
    curl -fL --retry 3 -o "$TARBALL" "$FF_URL"
fi
GOT_SHA="$(sha256_files "$TARBALL" | awk '{print $1}')"
[ "$GOT_SHA" = "$FF_SHA256" ] || {
    echo "FFmpeg 源码包 SHA-256 不匹配：$GOT_SHA" >&2
    exit 1
}

SRC="$OUT/src/ffmpeg-$FF_VERSION"
if [ ! -f "$SRC/.tuneux-source-sha256" ] || [ "$(cat "$SRC/.tuneux-source-sha256")" != "$FF_SHA256" ]; then
    rm -rf "$SRC"
    mkdir -p "$SRC"
    tar -xJf "$TARBALL" -C "$SRC" --strip-components=1
    printf '%s\n' "$FF_SHA256" > "$SRC/.tuneux-source-sha256"
fi

COMMON_ARGS=(
    --enable-cross-compile
    --target-os=android
    --enable-shared
    --disable-static
    --enable-pic
    --disable-programs
    --disable-doc
    --disable-debug
    --disable-network
    --disable-autodetect
    --disable-x86asm
    --disable-avdevice
    --disable-avfilter
    --disable-swscale
    --disable-encoders
    --disable-muxers
)
if printf '%s\n' "${COMMON_ARGS[@]}" | grep -qE -- '--enable-(gpl|nonfree)'; then
    echo "构建配置包含 GPL/nonfree，拒绝继续" >&2
    exit 1
fi

for ABI in "${ABIS[@]}"; do
    ARCH=aarch64
    CPU=armv8-a
    TRIPLE=aarch64-linux-android
    DIST="$OUT/$ABI"
    BUILD="$OUT/work/$ABI"
    mkdir -p "$BUILD" "$DIST"
    if command -v cygpath >/dev/null 2>&1; then
        TC_BIN="$(cygpath -m "$TOOLCHAIN")"
        PREFIX_WIN="$(cygpath -m "$DIST")"
    else
        TC_BIN="$TOOLCHAIN"
        PREFIX_WIN="$DIST"
    fi
    CC="$TC_BIN/bin/clang$EXE_SUFFIX --target=$TRIPLE$API"
    CONFIGURE=(
        --cc="$CC"
        --cxx="$TC_BIN/bin/clang++$EXE_SUFFIX --target=$TRIPLE$API"
        --ld="$CC"
        --host-cc="$HOST_CC"
        --ar="$TC_BIN/bin/llvm-ar$EXE_SUFFIX"
        --nm="$TC_BIN/bin/llvm-nm$EXE_SUFFIX"
        --ranlib="$TC_BIN/bin/llvm-ranlib$EXE_SUFFIX"
        --strip="$TC_BIN/bin/llvm-strip$EXE_SUFFIX"
        --sysroot="$TC_BIN/sysroot"
        --arch="$ARCH"
        --cpu="$CPU"
        --prefix="$PREFIX_WIN"
    )
    NDK_REVISION="$(grep '^Pkg.Revision' "$NDK_DIR/source.properties" | head -1 | cut -d= -f2 | tr -d ' ')"
    {
        echo "ABI: $ABI"
        echo "NDK: $NDK_REVISION"
        printf 'Configure:'
        printf ' %q' "${CONFIGURE[@]}" "${COMMON_ARGS[@]}"
        printf '\n'
    } > "$OUT/build-info-$ABI.txt"
    echo "[$ABI] configure FFmpeg $FF_VERSION"
    if ! (cd "$BUILD" && "$SRC/configure" "${CONFIGURE[@]}" "${COMMON_ARGS[@]}") \
        > "$OUT/configure-$ABI.log" 2>&1; then
        tail -50 "$OUT/configure-$ABI.log" >&2
        exit 1
    fi
    if grep -qE '^CONFIG_(GPL|NONFREE)=yes' "$BUILD/ffbuild/config.mak"; then
        echo "[$ABI] 实际配置包含 GPL/nonfree，拒绝继续" >&2
        exit 1
    fi
    echo "[$ABI] make"
    if ! (cd "$BUILD" && "$MAKE_BIN" -j"$(host_cpu_count)" && "$MAKE_BIN" install) \
        > "$OUT/make-$ABI.log" 2>&1; then
        tail -60 "$OUT/make-$ABI.log" >&2
        exit 1
    fi

    mkdir -p "$JNI/$ABI"
    for LIB in avutil avcodec avformat swresample; do
        [ -s "$DIST/lib/lib$LIB.so" ] || { echo "[$ABI] 缺少 lib$LIB.so" >&2; exit 1; }
        cp "$DIST/lib/lib$LIB.so" "$JNI/$ABI/"
    done
    "$TC_BIN/bin/clang$EXE_SUFFIX" --target="$TRIPLE$API" \
        -std=c11 -O2 -fPIC -shared -Wall -Wextra -Werror \
        -I"$DIST/include" "$ROOT/platform/android/native/ffmpeg_bridge.c" \
        -L"$DIST/lib" -Wl,--no-undefined \
        -Wl,-soname,libtuneux_ffmpeg_bridge.so \
        -o "$JNI/$ABI/libtuneux_ffmpeg_bridge.so" \
        -lavformat -lavcodec -lswresample -lavutil -llog -lz -lm -ldl
    "$TC_BIN/bin/llvm-strip$EXE_SUFFIX" "$JNI/$ABI"/lib{avformat,avcodec,avutil,swresample,tuneux_ffmpeg_bridge}.so
    echo "[$ABI] FFmpeg 动态库与解码桥已就绪"
done

mkdir -p "$ASSETS/licenses"
cp "$SRC/COPYING.LGPLv2.1" "$SRC/COPYING.GPLv2" "$ASSETS/licenses/"
{
    echo "FFmpeg $FF_VERSION (LGPL-2.1-or-later; unmodified upstream source)"
    echo "Source: $FF_URL"
    echo "Source SHA-256: $FF_SHA256"
    echo "Android API: $API"
    sha256_files "$ROOT/platform/android/build-ffmpeg.sh" "$ROOT/platform/android/native/ffmpeg_bridge.c"
    echo
    echo "Source archive and reproducible build inputs are published with the corresponding release."
    echo "https://github.com/Free-Youth-live/tuneux/releases"
    echo "https://gitee.com/Free_Youth_live/tuneux/releases"
    echo
    for ABI in "${ABIS[@]}"; do
        cat "$OUT/build-info-$ABI.txt"
        echo "SHA-256:"
        (cd "$JNI/$ABI" && sha256_files lib{avformat,avcodec,avutil,swresample,tuneux_ffmpeg_bridge}.so)
        echo
    done
} > "$ASSETS/VERSIONS.txt"
printf '%s\n' \
    "This application uses libraries from the FFmpeg project under LGPL-2.1-or-later." \
    "FFmpeg is not owned by the tuneux authors." \
    "The exact corresponding source, build configuration and library hashes are recorded in VERSIONS.txt." \
    "FFmpeg libraries remain separate dynamically linked shared objects." \
    > "$ASSETS/NOTICE.txt"
echo "FFmpeg Android 组件完成：$JNI"
