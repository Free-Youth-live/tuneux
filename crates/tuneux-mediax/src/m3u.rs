//! # m3u 播放列表解析与序列化
//!
//! 简单 m3u 文本格式：`#EXTM3U` 头 + 每行一个文件路径；`#` 开头的行是
//! 注释/指令（`#EXTINF` 等），解析时忽略。

use std::path::{Path, PathBuf};

/// 解析 m3u 文本为路径列表。
///
/// - 跳过空行与 `#` 开头的注释/指令行；
/// - 每行去首尾空白后作为路径（可为相对或绝对路径）。
pub fn parse(content: &str) -> Vec<PathBuf> {
    // 剥除 UTF-8 BOM：带 BOM 的 m3u 首行 `\u{feff}#EXTM3U` 不以 `#` 开头，
    // 会被误判为路径加入列表。
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    content
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(PathBuf::from)
        .collect()
}

/// 路径是否可作为播放列表来源：已知音频扩展名 / `.cue` / `.m3u(.m3u8)`
///（均大小写不敏感）。M3U 条目、扫描池与各产品单文件入口的唯一准入判据
/// ——封面图、`.info` 校验文件等非音频一律拒绝。
pub fn is_playlist_source_path(path: &Path) -> bool {
    let ext = path.extension().and_then(|e| e.to_str());
    let Some(ext) = ext else {
        return false;
    };
    let lower = ext.to_ascii_lowercase();
    tuneux_corex::KNOWN_AUDIO_EXTS.contains(&lower.as_str())
        || lower == "cue"
        || lower == "m3u"
        || lower == "m3u8"
}

/// 路径是否可直接成为一条播放条目：已知音频扩展名，或 `.cue`
///（按 FILE 引用展开成分轨条目）。
///
/// 与 [`is_playlist_source_path`] 的区别：**`.m3u` 不是条目**——它是列表
/// 容器，必须先经 [`read_paths`] 展开成所引用的音频；若把它当条目加入，
/// 歌名会显示成文件名（如「Linkin Park - Hybrid Theory (2012 REMASTERED)」）。
/// 播放列表的**加载期清洗**与**最终入表**用本判据；目录扫描 / 单文件入口
/// 的「要不要处理这个文件」用 [`is_playlist_source_path`]。
pub fn is_playlist_item_path(path: &Path) -> bool {
    let ext = path.extension().and_then(|e| e.to_str());
    let Some(ext) = ext else {
        return false;
    };
    let lower = ext.to_ascii_lowercase();
    tuneux_corex::KNOWN_AUDIO_EXTS.contains(&lower.as_str()) || lower == "cue"
}

/// 读取 M3U 文件并返回存在的本地媒体路径。
///
/// 相对路径按列表所在目录解析；嵌套 M3U、目录、不存在的路径与
/// 非音频条目（`.info` / 封面图等）不会进入结果。
/// 空列表或全部条目不可用时返回错误。
pub fn read_paths(path: &Path) -> Result<Vec<PathBuf>, String> {
    let content = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
    let paths = parse(&content);
    if paths.is_empty() {
        return Err("M3U 中没有有效路径".to_string());
    }
    let base = path.parent().unwrap_or(Path::new(""));
    let resolved: Vec<PathBuf> = paths
        .into_iter()
        .map(|entry| {
            if entry.is_absolute() {
                entry
            } else {
                base.join(entry)
            }
        })
        .filter(|entry| {
            // 准入：文件存在 + 音频 / .cue（嵌套 M3U 不递归展开，排除）。
            // 此前只排除「不存在」与「嵌套 M3U」，M3U 里引用的 .info /
            // 封面图等非音频会被原样放行，一路混入播放列表。
            entry.is_file()
                && entry
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| {
                        !(ext.eq_ignore_ascii_case("m3u") || ext.eq_ignore_ascii_case("m3u8"))
                    })
                && is_playlist_source_path(entry)
        })
        .collect();
    if resolved.is_empty() {
        return Err("M3U 中没有有效路径".to_string());
    }
    Ok(resolved)
}

/// 把路径列表序列化为 m3u 文本（`#EXTM3U` 头 + 每行一个路径）。
///
/// 非 UTF-8 路径（如 Linux 上的 GBK 文件名）无法被 m3u 文本无损承载：
/// 序列化时跳过——不再用 to_string_lossy 写出 U+FFFD 替换符（那会让往返
/// 失真并产生「幽灵路径」，重载后指向不存在的文件）。需要知道跳过条数的
/// 调用方用 `serialize_with_report`。
pub fn serialize(paths: &[PathBuf]) -> String {
    serialize_with_report(paths).0
}

/// 序列化为 m3u 文本并返回（文本, 因非 UTF-8 被跳过的路径条数）。
///
/// parse 侧保持兼容：跳过的是无法进入文本格式的路径，解析结果即本函数
/// 实际写出的行，往返保真。
pub fn serialize_with_report(paths: &[PathBuf]) -> (String, usize) {
    let mut out = String::from("#EXTM3U\n");
    let mut skipped = 0usize;
    for p in paths {
        match p.to_str() {
            Some(text) => {
                out.push_str(text);
                out.push('\n');
            }
            // 非 UTF-8 路径：文本格式无法无损承载，跳过并记数。
            None => skipped += 1,
        }
    }
    (out, skipped)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 真实形态端到端：带 BOM + 中文注释 + 相对路径 + 绝对路径 + 不存在
    /// 的条目 + 嵌套 M3U 引用。期望：BOM 剥除、相对路径按 M3U 所在目录
    /// 解析、注释与空行跳过、缺失文件与嵌套 M3U 过滤，只剩两条真实音频。
    ///
    /// 场景来源：用户手写的播放列表（导出器常见写法），验证读取链路
    /// 对混合形态不丢条目、不混入垃圾。
    #[test]
    fn read_paths_handles_bom_comments_relative_and_missing() {
        let dir = std::env::temp_dir().join(format!("tuneux_m3u_mixed_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub/b.wav"), b"test").unwrap();
        std::fs::write(dir.join("a.wav"), b"test").unwrap();
        std::fs::write(dir.join("nested.m3u8"), b"a.wav\n").unwrap();
        let list = dir.join("list.m3u");
        let body = format!(
            "\u{feff}#EXTM3U\n# 中文注释 + 相对 + 绝对\nsub/b.wav\n{}\nnot_exist.mp3\n# 另一条注释\nnested.m3u8\n",
            dir.join("a.wav").display()
        );
        std::fs::write(&list, body).unwrap();

        let paths = read_paths(&list).expect("应成功读取");
        assert_eq!(
            paths.len(),
            2,
            "BOM/注释/缺失/嵌套 M3U 全部正确处理，实际：{paths:?}"
        );
        assert_eq!(paths[0], dir.join("sub/b.wav"), "相对路径按 M3U 目录解析");
        assert_eq!(paths[1], dir.join("a.wav"), "绝对路径原样保留");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// M3U 里引用的非音频条目必须被过滤——回归真实缺陷：抓轨工具生成的
    /// M3U 常附带 `.info` 校验文件 / 封面图行，此前只排除「不存在」与
    /// 「嵌套 M3U」，这些行被原样放行并混入播放列表。
    #[test]
    fn read_paths_rejects_non_audio_entries() {
        let dir = std::env::temp_dir().join(format!("tuneux_m3u_nonaudio_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("song.flac"), b"test").unwrap();
        std::fs::write(dir.join("album.info"), b"test").unwrap();
        std::fs::write(dir.join("cover.jpg"), b"test").unwrap();
        std::fs::write(dir.join("notes.txt"), b"test").unwrap();
        let list = dir.join("list.m3u");
        std::fs::write(&list, "song.flac\nalbum.info\ncover.jpg\nnotes.txt\n").unwrap();

        let paths = read_paths(&list).expect("应成功读取");
        assert_eq!(paths.len(), 1, "只应剩音频条目，实际：{paths:?}");
        assert_eq!(paths[0], dir.join("song.flac"));

        // 条目判据：.m3u 是「来源」但不是「条目」——必须先展开。
        assert!(is_playlist_item_path(Path::new("/m/a.flac")));
        assert!(is_playlist_item_path(Path::new("/m/a.cue")));
        assert!(
            !is_playlist_item_path(Path::new("/m/list.m3u")),
            "m3u 不得直接成为条目"
        );
        assert!(!is_playlist_item_path(Path::new("/m/a.jpg")));
        // 准入判据本身的边界：.cue / .m3u 是合法来源，图片与文档不是。
        assert!(is_playlist_source_path(Path::new("/m/a.flac")));
        assert!(is_playlist_source_path(Path::new("/m/a.CUE")));
        assert!(is_playlist_source_path(Path::new("/m/list.M3U8")));
        assert!(!is_playlist_source_path(Path::new("/m/a.info")));
        assert!(!is_playlist_source_path(Path::new("/m/a.jpg")));
        assert!(!is_playlist_source_path(Path::new("/m/noext")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_skips_comments_and_blanks() {
        let content = "#EXTM3U\n#EXTINF:210,稻香\n/music/稻香.mp3\n\n/music/晴天.flac\n";
        let paths = parse(content);
        assert_eq!(
            paths,
            vec![
                PathBuf::from("/music/稻香.mp3"),
                PathBuf::from("/music/晴天.flac")
            ]
        );
    }

    #[test]
    fn parse_trims_whitespace() {
        let paths = parse("  /a.mp3  \n\t/b.flac\t\n");
        assert_eq!(
            paths,
            vec![PathBuf::from("/a.mp3"), PathBuf::from("/b.flac")]
        );
    }

    #[test]
    fn serialize_roundtrip() {
        let paths = vec![PathBuf::from("/a.mp3"), PathBuf::from("/b.flac")];
        let text = serialize(&paths);
        assert!(text.starts_with("#EXTM3U\n"));
        assert_eq!(parse(&text), paths);
    }

    #[test]
    fn parse_empty_is_empty() {
        assert!(parse("").is_empty());
        assert!(parse("#EXTM3U\n#EXTINF:1,x\n").is_empty());
    }

    #[test]
    fn parse_strips_bom() {
        let content = "\u{feff}#EXTM3U\n/a.mp3\n";
        let paths = parse(content);
        assert_eq!(paths, vec![PathBuf::from("/a.mp3")]);
    }

    #[test]
    fn read_paths_resolves_and_filters_local_entries() {
        let dir = std::env::temp_dir().join(format!("tuneux_m3u_read_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let song = dir.join("song.mp3");
        std::fs::write(&song, b"test").unwrap();
        let nested = dir.join("nested.m3u8");
        std::fs::write(&nested, b"song.mp3\n").unwrap();
        let list = dir.join("list.m3u");
        std::fs::write(
            &list,
            b"\xef\xbb\xbf#EXTM3U\nsong.mp3\nmissing.mp3\nnested.m3u8\n",
        )
        .unwrap();
        assert_eq!(read_paths(&list).expect("应读取有效路径"), vec![song]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 构造一个非 UTF-8 路径：Unix 用任意字节 OsStr，Windows 用未配对
    /// UTF-16 代理项（OsStr/WTF-8 可承载，但不是合法 UTF-8）。
    #[cfg(unix)]
    fn non_utf8_path() -> PathBuf {
        use std::os::unix::ffi::OsStrExt;
        PathBuf::from(std::ffi::OsStr::from_bytes(b"/music/\xFF\xFE.mp3"))
    }
    #[cfg(windows)]
    fn non_utf8_path() -> PathBuf {
        use std::os::windows::ffi::OsStringExt;
        PathBuf::from(std::ffi::OsString::from_wide(&[0xD800]))
    }

    /// 非 UTF-8 路径不得被写成 U+FFFD 幽灵路径：跳过并记数，
    /// UTF-8 路径正常写出，parse 侧往返保真。
    #[test]
    fn serialize_skips_non_utf8_paths_with_count() {
        let normal = PathBuf::from("/a.mp3");
        let weird = non_utf8_path();
        let (text, skipped) =
            serialize_with_report(&[normal.clone(), weird.clone(), PathBuf::from("/b.flac")]);
        assert_eq!(skipped, 1, "非 UTF-8 路径应跳过并记数");
        assert!(!text.contains('\u{fffd}'), "输出不得含替换符");
        assert_eq!(
            parse(&text),
            vec![normal, PathBuf::from("/b.flac")],
            "parse 应得到实际写出的 UTF-8 路径"
        );
        // 兼容签名：serialize = serialize_with_report().0，纯非 UTF-8 时只剩头。
        assert_eq!(serialize(&[weird]), "#EXTM3U\n");
    }

    /// 模糊化烟雾测试：任意字节的 m3u 文本经 parse 不得 panic。
    ///（m3u 是外部可投喂的不可信文本；真 fuzz 用 cargo-fuzz + 消毒器，
    /// 此处用确定性伪随机做「永不 panic」轻量守护。）
    #[test]
    fn parse_never_panics_on_garbage() {
        let mut state: u64 = 0x5eed_2026_0927_00b1;
        let mut rng = || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            state >> 32
        };
        for len in 0..256usize {
            for variant in 0..3 {
                let bytes: Vec<u8> = (0..len).map(|_| (rng() & 0xff) as u8).collect();
                let mut text = String::from_utf8_lossy(&bytes).into_owned();
                // 变体：裸垃圾 / 带 #EXTM3U 头 / 带 #EXTINF 行，后两者走进更深分支。
                match variant {
                    1 => text = format!("#EXTM3U\n{text}"),
                    2 => text = format!("#EXTM3U\n#EXTINF:{} , x\n{text}", rng() % 1000),
                    _ => {}
                }
                let _ = parse(&text);
                let _ = serialize(&parse(&text));
            }
        }
    }
}
