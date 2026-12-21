#!/usr/bin/env bash
# 构建阶段0 安卓原生库并接入 Gradle 工程（在 code/ 根目录执行）：
#   bash platform/android/build-native.sh [debug|release]
# 产出：app/src/main/jniLibs/<abi>/{libtuneux_ffilayerx.so, libc++_shared.so}
#      + app/generated/ 的 UniFFI Kotlin 绑定（与运行时同版 bindgen）。
set -euo pipefail

PROFILE="${1:-debug}"
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
OUT="$ROOT/platform/android/app/src/main/jniLibs"
GEN="$ROOT/platform/android/app/generated"
source "$ROOT/platform/android/host-env.sh"
# NDK 根目录定位：ANDROID_NDK_HOME 可能指向 ndk/ 或具体版本目录，
# 统一解析到含 toolchains/llvm 的那一层。
NDK_DIR=""
for c in "${ANDROID_NDK_HOME:-}" "${ANDROID_NDK_HOME:-}"/* /g/dev/android/sdk/ndk/*; do
    if [ -d "$c/toolchains/llvm" ]; then
        NDK_DIR="$c"
        break
    fi
done
[ -n "$NDK_DIR" ] || { echo "NDK not found (ANDROID_NDK_HOME=$ANDROID_NDK_HOME)"; exit 1; }

if [ "$HOST_KIND" = windows ] && command -v cmd.exe >/dev/null 2>&1; then
    cmd.exe //c "$(cygpath -w "$ROOT/platform/android/build-ffmpeg.bat")" arm64-v8a
else
    bash "$ROOT/platform/android/build-ffmpeg.sh" arm64-v8a
fi

BUILD_ARGS=(build --locked -p tuneux-ffilayerx)
if [ "$PROFILE" = "release" ]; then
    BUILD_ARGS=(build --release --locked -p tuneux-ffilayerx)
fi
for pair in "arm64-v8a:aarch64-linux-android"; do
    abi="${pair%%:*}"
    triple="${pair##*:}"
    mkdir -p "$OUT/$abi"
    if [ "$HOST_KIND" = windows ]; then
        native_dir="$(cygpath -m "$OUT/$abi")"
    else
        native_dir="$OUT/$abi"
    fi
    # 每个 ABI 使用各自的 FFmpeg 桥目录；oboe 另需动态 C++ 运行时。
    RUSTFLAGS="-L native=$native_dir -C link-arg=-lc++_shared" \
        cargo ndk -t "$abi" -o "$OUT" "${BUILD_ARGS[@]}"
    cp "$NDK_DIR/toolchains/llvm/prebuilt/$HOST_PREBUILT/sysroot/usr/lib/$triple/libc++_shared.so" "$OUT/$abi/"
done

# 绑定从本机对应平台的库生成（接口面与目标无关）。
if [ "$PROFILE" = "release" ]; then
    cargo build --release --locked -p tuneux-ffilayerx
    BINDING_LIB="$ROOT/target/release/$HOST_FFI_LIBRARY"
else
    cargo build --locked -p tuneux-ffilayerx
    BINDING_LIB="$ROOT/target/debug/$HOST_FFI_LIBRARY"
fi
UNIFFI_BINDGEN="${UNIFFI_BINDGEN:-$(command -v uniffi-bindgen || true)}"
[ -n "$UNIFFI_BINDGEN" ] || { echo "uniffi-bindgen 0.32.2 not found"; exit 1; }
BINDGEN_VERSION="$("$UNIFFI_BINDGEN" --version)"
case "$BINDGEN_VERSION" in
    *0.32.2*) ;;
    *) echo "uniffi-bindgen version mismatch: $BINDGEN_VERSION (expected 0.32.2)"; exit 1 ;;
esac
"$UNIFFI_BINDGEN" generate --library "$BINDING_LIB" --language kotlin --no-format --out-dir "$GEN"

echo "native libs + kotlin bindings ready ($PROFILE)"
