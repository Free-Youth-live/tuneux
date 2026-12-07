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

# -lc++_shared：oboe 引入的 C++ 符号需要动态 C++ 运行时；不链接则
# dlopen 报 __cxa_pure_virtual 未定义（2026-11-23 实测）。
if [ "$PROFILE" = "release" ]; then
    RUSTFLAGS='-C link-arg=-lc++_shared' cargo ndk -t arm64-v8a -t x86_64 -o "$OUT" build --release -p tuneux-ffilayerx
else
    RUSTFLAGS='-C link-arg=-lc++_shared' cargo ndk -t arm64-v8a -t x86_64 -o "$OUT" build -p tuneux-ffilayerx
fi

for pair in "arm64-v8a:aarch64-linux-android" "x86_64:x86_64-linux-android"; do
    abi="${pair%%:*}"
    triple="${pair##*:}"
    cp "$NDK_DIR/toolchains/llvm/prebuilt/windows-x86_64/sysroot/usr/lib/$triple/libc++_shared.so" "$OUT/$abi/"
done

# 绑定从本机 Windows 库生成（接口面与目标无关）。
if [ "$PROFILE" = "release" ]; then
    cargo build --release -p tuneux-ffilayerx
    DLL="$ROOT/target/release/tuneux_ffilayerx.dll"
else
    cargo build -p tuneux-ffilayerx
    DLL="$ROOT/target/debug/tuneux_ffilayerx.dll"
fi
uniffi-bindgen generate --library "$DLL" --language kotlin --no-format --out-dir "$GEN"

echo "native libs + kotlin bindings ready ($PROFILE)"
