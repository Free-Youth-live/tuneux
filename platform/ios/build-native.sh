#!/usr/bin/env bash
# 构建 iOS 真机/模拟器原生库与 Swift 绑定（在 code/ 根目录执行）：
#   bash platform/ios/build-native.sh [all|device|simulator]
set -euo pipefail

MODE="${1:-all}"
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
IOS_DIR="$ROOT/platform/ios"
GENERATED="$IOS_DIR/Generated"
BINDGEN="$ROOT/target/ios-tools/bin/uniffi-bindgen"

[ -x "$BINDGEN" ] || {
    echo "缺少匹配版本绑定工具，请先运行：cargo install --locked uniffi --version 0.32.2 --features cli --root target/ios-tools"
    exit 1
}
case "$MODE" in
    all|device|simulator) ;;
    *) echo "未知模式：$MODE（可选 all/device/simulator）" >&2; exit 1 ;;
esac

if [ "$MODE" = all ] || [ "$MODE" = simulator ]; then
    cargo build --locked -p tuneux-ffilayerx --target aarch64-apple-ios-sim
    mkdir -p "$IOS_DIR/Native/Simulator"
    cp "$ROOT/target/aarch64-apple-ios-sim/debug/libtuneux_ffilayerx.a" \
        "$IOS_DIR/Native/Simulator/"
fi

if [ "$MODE" = all ] || [ "$MODE" = device ]; then
    cargo build --locked -p tuneux-ffilayerx --target aarch64-apple-ios
    mkdir -p "$IOS_DIR/Native/Device"
    cp "$ROOT/target/aarch64-apple-ios/debug/libtuneux_ffilayerx.a" \
        "$IOS_DIR/Native/Device/"
fi

cargo build --locked -p tuneux-ffilayerx
mkdir -p "$GENERATED"
"$BINDGEN" generate \
    --library "$ROOT/target/debug/libtuneux_ffilayerx.dylib" \
    --language swift \
    --no-format \
    --out-dir "$GENERATED"

echo "iOS native library + Swift bindings ready: $MODE"
