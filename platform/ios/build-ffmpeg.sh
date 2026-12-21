#!/usr/bin/env bash
# 构建 iOS/iPadOS 用 LGPL FFmpeg 动态 framework、XCFramework 与解码桥。
# 用法：bash platform/ios/build-ffmpeg.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
PIN="$ROOT/tools/ffmpeg-pin.toml"
MATERIALS="$ROOT/../ffmpeg"
OUT="${FFMPEG_IOS_OUT:-$MATERIALS/build-ios}"
FRAMEWORKS="$ROOT/platform/ios/Frameworks"
RESOURCES="$ROOT/platform/ios/Resources/ffmpeg"
MIN_VERSION=16.0
LIBS=(avformat avcodec avutil swresample)

pin_get() { grep -E "^$1 =" "$PIN" | head -1 | sed -E 's/^[^=]+= *"([^"]*)".*/\1/'; }
FF_VERSION="$(pin_get version)"
FF_URL="$(pin_get url)"
FF_SHA256="$(pin_get sha256)"
[ -n "$FF_VERSION" ] && [ -n "$FF_URL" ] && [ -n "$FF_SHA256" ] || {
    echo "FFmpeg pin 解析失败" >&2
    exit 1
}
[ "$(uname -s)" = Darwin ] || { echo "iOS 构建只能在 macOS 执行" >&2; exit 1; }
command -v xcodebuild >/dev/null || { echo "缺少 Xcode" >&2; exit 1; }
command -v make >/dev/null || { echo "缺少 GNU Make" >&2; exit 1; }

mkdir -p "$OUT"
TARBALL="$MATERIALS/ffmpeg-$FF_VERSION.tar.xz"
if [ ! -f "$TARBALL" ]; then
    curl -fL --retry 3 -o "$TARBALL" "$FF_URL"
fi
GOT_SHA="$(shasum -a 256 "$TARBALL" | awk '{print $1}')"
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
    --target-os=darwin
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

build_slice() {
    local name="$1"
    local sdk="$2"
    local min_flag="$3"
    local dist="$OUT/$name"
    local work="$OUT/work/$name"
    local sdk_path
    sdk_path="$(xcrun --sdk "$sdk" --show-sdk-path)"
    local cc="xcrun -sdk $sdk clang -arch arm64 $min_flag=$MIN_VERSION"
    local cxx="xcrun -sdk $sdk clang++ -arch arm64 $min_flag=$MIN_VERSION"
    mkdir -p "$work" "$dist"
    {
        echo "Slice: $name"
        echo "SDK: $sdk_path"
        echo "Minimum iOS: $MIN_VERSION"
        printf 'Configure:'
        printf ' %q' "${COMMON_ARGS[@]}"
        printf '\nCC: %s\nCXX: %s\n' "$cc" "$cxx"
    } > "$OUT/build-info-$name.txt"
    echo "[$name] configure FFmpeg $FF_VERSION"
    if ! (cd "$work" && "$SRC/configure" \
        --cc="$cc" \
        --cxx="$cxx" \
        --ld="$cc" \
        --ar="xcrun -sdk $sdk ar" \
        --nm="xcrun -sdk $sdk nm" \
        --ranlib="xcrun -sdk $sdk ranlib" \
        --strip="xcrun -sdk $sdk strip" \
        --sysroot="$sdk_path" \
        --arch=aarch64 \
        --cpu=armv8-a \
        --prefix="$dist" \
        "${COMMON_ARGS[@]}") > "$OUT/configure-$name.log" 2>&1; then
        tail -60 "$OUT/configure-$name.log" >&2
        exit 1
    fi
    if grep -qE '^CONFIG_(GPL|NONFREE)=yes' "$work/ffbuild/config.mak"; then
        echo "[$name] 实际配置包含 GPL/nonfree，拒绝继续" >&2
        exit 1
    fi
    echo "[$name] make"
    if ! (cd "$work" && make -j"$(sysctl -n hw.ncpu)" && make install) \
        > "$OUT/make-$name.log" 2>&1; then
        tail -60 "$OUT/make-$name.log" >&2
        exit 1
    fi
    for lib in "${LIBS[@]}"; do
        [ -s "$dist/lib/lib$lib.dylib" ] || { echo "[$name] 缺少 lib$lib.dylib" >&2; exit 1; }
    done

    xcrun -sdk "$sdk" clang -arch arm64 "$min_flag=$MIN_VERSION" \
        -std=c11 -O2 -fPIC -dynamiclib -Wall -Wextra -Werror \
        -isysroot "$sdk_path" \
        -I"$dist/include" "$ROOT/platform/android/native/ffmpeg_bridge.c" \
        -L"$dist/lib" -Wl,-undefined,error \
        -install_name "@rpath/tuneux_ffmpeg_bridge.framework/tuneux_ffmpeg_bridge" \
        -o "$dist/lib/tuneux_ffmpeg_bridge.dylib" \
        -lavformat -lavcodec -lswresample -lavutil -lz -lm
}

rewrite_install_names() {
    local binary="$1"
    local owner="$2"
    install_name_tool -id "@rpath/$owner.framework/$owner" "$binary"
    local dep old
    for dep in "${LIBS[@]}"; do
        old="$(otool -L "$binary" | awk -v pattern="lib$dep." '$1 ~ pattern && $1 ~ /\.dylib/ {print $1; exit}')"
        if [ -n "$old" ]; then
            install_name_tool -change "$old" "@rpath/lib$dep.framework/lib$dep" "$binary"
        fi
    done
}

write_plist() {
    local destination="$1"
    local name="$2"
    local identifier="$3"
    cat > "$destination" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key><string>en</string>
    <key>CFBundleExecutable</key><string>$name</string>
    <key>CFBundleIdentifier</key><string>$identifier</string>
    <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
    <key>CFBundleName</key><string>$name</string>
    <key>CFBundlePackageType</key><string>FMWK</string>
    <key>CFBundleShortVersionString</key><string>$FF_VERSION</string>
    <key>CFBundleVersion</key><string>1</string>
    <key>MinimumOSVersion</key><string>$MIN_VERSION</string>
</dict>
</plist>
PLIST
}

package_framework() {
    local slice="$1"
    local name="$2"
    local bundle_id="$3"
    local dist="$OUT/$slice"
    local destination="$OUT/frameworks/$slice/$name.framework"
    rm -rf "$destination"
    mkdir -p "$destination/Headers"
    if [ "$name" = tuneux_ffmpeg_bridge ]; then
        cp "$dist/lib/$name.dylib" "$destination/$name"
    else
        cp "$dist/lib/$name.dylib" "$destination/$name"
        cp -R "$dist/include/$name/"* "$destination/Headers/"
    fi
    rewrite_install_names "$destination/$name" "$name"
    write_plist "$destination/Info.plist" "$name" "$bundle_id"
}

build_slice ios-arm64 iphoneos -mios-version-min
build_slice ios-arm64-simulator iphonesimulator -mios-simulator-version-min

for slice in ios-arm64 ios-arm64-simulator; do
    for lib in "${LIBS[@]}"; do
        package_framework "$slice" "lib$lib" "org.ffmpeg.$lib"
    done
    package_framework "$slice" tuneux_ffmpeg_bridge studio.tuneux.ffmpeg-bridge
done

mkdir -p "$FRAMEWORKS"
for lib in "${LIBS[@]}" tuneux_ffmpeg_bridge; do
    if [ "$lib" = tuneux_ffmpeg_bridge ]; then
        framework_name="$lib"
    else
        framework_name="lib$lib"
    fi
    rm -rf "$FRAMEWORKS/$framework_name.xcframework"
    xcodebuild -create-xcframework \
        -framework "$OUT/frameworks/ios-arm64/$framework_name.framework" \
        -framework "$OUT/frameworks/ios-arm64-simulator/$framework_name.framework" \
        -output "$FRAMEWORKS/$framework_name.xcframework" >/dev/null
done

mkdir -p "$RESOURCES/licenses"
cp "$SRC/COPYING.LGPLv2.1" "$SRC/COPYING.GPLv2" "$RESOURCES/licenses/"
: > "$OUT/changes.diff"
mkdir -p "$OUT/source"
cp "$TARBALL" "$ROOT/platform/ios/build-ffmpeg.sh" "$OUT/changes.diff" "$OUT/source/"
{
    echo "FFmpeg $FF_VERSION (LGPL-2.1-or-later; unmodified upstream source)"
    echo "Source: $FF_URL"
    echo "Source archive SHA-256: $FF_SHA256"
    echo "Minimum iOS: $MIN_VERSION"
    echo "Architectures: ios-arm64, ios-arm64-simulator"
    echo "FFmpeg source changes: none (changes.diff is empty)"
    echo
    cat "$OUT/build-info-ios-arm64.txt"
    echo
    cat "$OUT/build-info-ios-arm64-simulator.txt"
    echo
    echo "XCFramework SHA-256:"
    for lib in "${LIBS[@]}" tuneux_ffmpeg_bridge; do
        if [ "$lib" = tuneux_ffmpeg_bridge ]; then
            framework_name="$lib"
        else
            framework_name="lib$lib"
        fi
        for slice in ios-arm64 ios-arm64-simulator; do
            (cd "$FRAMEWORKS" && shasum -a 256 "$framework_name.xcframework/$slice/$framework_name.framework/$framework_name")
        done
    done
} > "$RESOURCES/VERSIONS.txt"
cat > "$RESOURCES/NOTICE.txt" <<NOTICE
This application uses libraries from the FFmpeg project under LGPL-2.1-or-later.
FFmpeg is not owned by the tuneux authors and the FFmpeg project does not endorse tuneux.
The exact corresponding source, build configuration and library hashes are recorded in VERSIONS.txt.
FFmpeg libraries remain separate dynamically linked frameworks embedded in this application.
Source: $FF_URL
Source archive SHA-256: $FF_SHA256
NOTICE
cat > "$RESOURCES/RELINK.txt" <<RELINK
FFmpeg replacement, relinking and re-signing

1. Obtain the exact FFmpeg source and its SHA-256 from NOTICE.txt and VERSIONS.txt.
2. Modify or replace the FFmpeg source, then run platform/ios/build-ffmpeg.sh from the corresponding tuneux source tree.
3. The script builds separate dynamic XCFrameworks in platform/ios/Frameworks and writes the exact configure inputs to VERSIONS.txt. The upstream source is unmodified unless changes.diff says otherwise.
4. Replace the generated XCFrameworks in the TuneuxX Xcode project, keep Embed & Sign enabled, and rebuild the app with your own Apple Development team. Apple does not permit replacing frameworks inside an already installed signed app directly.
5. The corresponding tuneux source, C bridge and this build script together form the application-side relink materials. No static FFmpeg objects are hidden in the Rust library.
6. LGPL rights apply to the recipient. Do not add a prohibition against reverse engineering or relinking for debugging FFmpeg modifications.

Source archive: $FF_URL
Source archive SHA-256: $FF_SHA256
RELINK

echo "iOS FFmpeg XCFramework 与许可材料完成：$FRAMEWORKS"
