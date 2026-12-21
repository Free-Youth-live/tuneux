//! FFmpeg 后端的跨平台音源判定。

use super::source::MediaSource;

const FFMPEG_EXTENSIONS: &[&str] = &[
    "ape", "wma", "flv", "tak", "mpc", "shn", "ac3", "dts", "tta", "dsf", "dff", "mkv", "avi",
    "ts", "m2ts", "wmv", "mpg", "mpeg", "vob", "mp4", "mov", "rmvb",
];

/// 按名义文件扩展名选择 FFmpeg；大小写不敏感。
pub(crate) fn is_ffmpeg_source(source: &MediaSource) -> bool {
    source
        .extension()
        .map(|ext| {
            let lower = ext.to_ascii_lowercase();
            FFMPEG_EXTENSIONS.contains(&lower.as_str())
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_selection_is_case_insensitive() {
        for name in ["a.ape", "a.wma", "a.tak", "a.ac3", "a.dts", "a.tta"] {
            assert!(is_ffmpeg_source(&MediaSource::from_path(name)), "{name}");
        }
        assert!(!is_ffmpeg_source(&MediaSource::from_path("a.ofr")));
        assert!(is_ffmpeg_source(&MediaSource::from_path("A.MKV")));
        for name in [
            "a.flv", "a.avi", "a.ts", "a.m2ts", "a.wmv", "a.mpg", "a.mpeg",
        ] {
            assert!(is_ffmpeg_source(&MediaSource::from_path(name)), "{name}");
        }
        assert!(!is_ffmpeg_source(&MediaSource::from_path("a.mp3")));
        assert!(!is_ffmpeg_source(&MediaSource::from_path("a.flac")));
    }
}
