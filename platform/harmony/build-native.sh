#!/usr/bin/env bash
# 在 code/ 根目录执行：bash platform/harmony/build-native.sh [x86_64|arm64] [debug|release]
set -euo pipefail

ARCH="${1:-x86_64}"
PROFILE="${2:-debug}"
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"
SDK_ROOT="${DEVECO_SDK_HOME:-G:/dev/harmony/studio/sdk}"
SDK_ROOT="$(cygpath -m "$SDK_ROOT")"
NATIVE="$SDK_ROOT/default/openharmony/native"
CLANG="$NATIVE/llvm/bin/clang.exe"
export PATH="$NATIVE/llvm/bin:$PATH"

case "$ARCH" in
    x86_64)
        TARGET="x86_64-unknown-linux-ohos"
        OHOS_ARCH="x86_64"
        export CC_x86_64_unknown_linux_ohos="$CLANG"
        export AR_x86_64_unknown_linux_ohos="$NATIVE/llvm/bin/llvm-ar.exe"
        export CARGO_TARGET_X86_64_UNKNOWN_LINUX_OHOS_LINKER="$CLANG"
        ;;
    arm64)
        TARGET="aarch64-unknown-linux-ohos"
        OHOS_ARCH="arm64-v8a"
        export CC_aarch64_unknown_linux_ohos="$CLANG"
        export AR_aarch64_unknown_linux_ohos="$NATIVE/llvm/bin/llvm-ar.exe"
        export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_OHOS_LINKER="$CLANG"
        ;;
    *)
        printf 'usage: bash platform/harmony/build-native.sh [x86_64|arm64] [debug|release]\n' >&2
        exit 2
        ;;
esac
if [ "$PROFILE" != "debug" ] && [ "$PROFILE" != "release" ]; then
    printf 'profile must be debug or release\n' >&2
    exit 2
fi
[ -x "$CLANG" ] || { printf 'OHOS clang not found: %s\n' "$CLANG" >&2; exit 1; }

export RUSTFLAGS="-C link-arg=--target=$TARGET -C link-arg=--sysroot=$NATIVE/sysroot -C link-arg=-fuse-ld=lld"
if [ "$PROFILE" = "release" ]; then
    cargo build --release --target "$TARGET" -p tuneux-ffilayerx
else
    cargo build --target "$TARGET" -p tuneux-ffilayerx
fi

OUT="$ROOT/platform/harmony/entry/src/main/cpp/libs/$OHOS_ARCH"
mkdir -p "$OUT"
cp "$ROOT/target/$TARGET/$PROFILE/libtuneux_ffilayerx.a" "$OUT/"
