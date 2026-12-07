#!/usr/bin/env bash
# 构建 iOS 模拟器阶段0原生库与 Swift 绑定（在 code/ 根目录执行）：
#   bash platform/ios/build-native.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
IOS_DIR="$ROOT/platform/ios"
TARGET="aarch64-apple-ios-sim"
LIB_DIR="$IOS_DIR/Native/Simulator"
GENERATED="$IOS_DIR/Generated"
BINDGEN="$ROOT/target/ios-tools/bin/uniffi-bindgen"

[ -x "$BINDGEN" ] || {
    echo "缺少匹配版本绑定工具，请先运行：cargo install --locked uniffi --version 0.32.2 --features cli --root target/ios-tools"
    exit 1
}

cargo build --locked -p tuneux-ffilayerx --target "$TARGET"
cargo build --locked -p tuneux-ffilayerx
mkdir -p "$LIB_DIR" "$GENERATED"
cp "$ROOT/target/$TARGET/debug/libtuneux_ffilayerx.a" "$LIB_DIR/"
"$BINDGEN" generate \
    --library "$ROOT/target/debug/libtuneux_ffilayerx.dylib" \
    --language swift \
    --no-format \
    --out-dir "$GENERATED"

echo "iOS simulator native library + Swift bindings ready"
