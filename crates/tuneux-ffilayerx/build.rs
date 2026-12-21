//! iOS FFmpeg 解码桥 framework 搜索路径配置。

fn main() {
    let target = std::env::var("TARGET").unwrap_or_default();
    if !target.contains("apple-ios") {
        return;
    }
    if let Ok(manifest) = std::env::var("CARGO_MANIFEST_DIR") {
        let slice = if target.ends_with("-sim") {
            "ios-arm64-simulator"
        } else {
            "ios-arm64"
        };
        println!(
            "cargo:rustc-link-search=framework={manifest}/../../platform/ios/Frameworks/tuneux_ffmpeg_bridge.xcframework/{slice}"
        );
    }
}
