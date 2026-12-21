//! # 元数据提取模块
//!
//! 从音频文件中提取两类元数据：
//!
//! 1. **标签元数据**（来自 ID3/Vorbis Comment/MP4 atom 等）：
//!    标题、艺术家、专辑艺术家、专辑、曲序、碟号 / 碟数、日期 / 年份、作曲、
//!    指挥、演奏者、风格、歌词（缺失为 None）；
//! 2. **技术参数**（来自容器/编码头）：编码格式、采样率、位深、通道数、
//!    时长、码率。
//!
//! 这些信息在 TUI 元数据面板展示，帮助用户识别当前播放的曲目。
//!
//! ## 码率估算
//!
//! 底层解码库不直接提供码率。本模块用标准做法估算：
//! `码率 = 文件大小(字节) × 8 / 时长(秒)`，得到平均码率（bps）。
//! 对 CBR 文件较准；VBR 文件反映整首曲目的平均值。
//!
//! ## 文件夹封面回退
//!
//! 封面来源优先级：内嵌封面（FLAC PICTURE / ID3v2 APIC）＞ 同目录图片。
//! 无内嵌封面时先按惯例文件名（cover / folder / front / album × jpg /
//! jpeg / png / bmp，大小写不敏感）查找，再匹配专辑标签名或目录名；比较忽略
//! 大小写、空格与标点，目录名开头或末尾的四位年份可省略。读取原始字节、
//! 按扩展名推断 MIME；文件夹图片 32 MiB 上限、内嵌封面无字节上限，
//! 解码层仍限制像素与分配额度。
//!
//! ## 时长计算
//!
//! 容器记录的 `Track.duration`（time_base 单位）+ `Track.time_base` 换算为秒。
//! 部分格式（如某些 MP3 无头部时长信息）可能为 None，此时显示"未知"。

use std::path::Path;

use tuneux_corex::{probe_metadata, AudioParams};

/// 采样率显示标签（语义枚举，产品本地化）。
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg(test)]
pub enum SampleRateDisplay {
    /// 采样率（kHz，如 44.1）。
    KHz(f64),
    /// 未知。
    Unknown,
}

/// 位深显示标签。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg(test)]
pub enum BitsDisplay {
    /// 确定位深（如 16、24）。
    Bits(u32),
    /// 有损格式（MP3/AAC/Vorbis/Opus 等位深无意义，比"未知"更准确）。
    Lossy,
    /// 未知（探测失败或格式无法判定）。
    Unknown,
}

/// 通道数显示标签。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg(test)]
pub enum ChannelsDisplay {
    /// 单声道。
    Mono,
    /// 立体声。
    Stereo,
    /// 多声道（具体数量）。
    Multi(u16),
    /// 未知。
    Unknown,
}

/// 采样率 kHz 格式化（如 44100 → "44.1 kHz"，352800 → "352.8 kHz"）。
/// 引擎实测回落路径与 [`TrackMetadata::sample_rate_label`] 共用本函数——
/// 三端技术参数行的采样率格式单一来源（元数据与引擎回落同格式）。
pub fn sample_rate_khz_label(rate: u32) -> String {
    let khz = rate as f64 / 1000.0;
    if (khz.fract()).abs() < 1e-3 {
        format!("{khz:.0} kHz")
    } else {
        format!("{khz:.1} kHz")
    }
}

/// 一首曲目的完整元数据（标签 + 技术参数）。
///
/// 字符串字段用 `Option<String>`：None 表示该标签缺失（如现场录音可能无专辑名），
/// 显示时降级为"未知"。技术参数同理。
#[derive(Debug, Clone, Default)]
pub struct TrackMetadata {
    // —— 标签元数据 ——
    /// 曲目标题。缺失时显示文件名。
    pub title: Option<String>,
    /// 艺术家/演奏者。
    pub artist: Option<String>,
    /// 风格（流派）标签。
    pub genre: Option<String>,
    /// 专辑名。
    pub album: Option<String>,
    /// 曲序（专辑内的曲目编号，从 1 起）。
    pub track_number: Option<u32>,
    /// 专辑艺术家（合辑里逐曲艺人不同时的归并依据；与 `artist` 分开保留）。
    pub album_artist: Option<String>,
    /// 碟号（多碟套装里的碟序，从 1 起）。
    pub disc_number: Option<u32>,
    /// 碟数（`1/2` 的 2）。
    pub disc_total: Option<u32>,
    /// 发行 / 录制日期原文（如 `2001-05-03` 或 `2001`）。
    pub date: Option<String>,
    /// 年份（独立年标签，或从 `date` 解析出的首个四位数）。
    pub year: Option<u16>,
    /// 作曲。
    pub composer: Option<String>,
    /// 指挥。
    pub conductor: Option<String>,
    /// 演奏者标签（Vorbis PERFORMER 一类；与逐曲艺人标签是两回事）。
    pub performer: Option<String>,
    /// 内嵌歌词文本（来自标签，如 ID3v2 USLT / Vorbis LYRICS / MP4 ©lyr）。
    ///
    /// 底层探测把这些统统归一为内嵌歌词字段，因此这里拿到的是原始歌词字符串
    ///（可能是带时间戳的 LRC，也可能是纯文本）。解析与展示交给 lyrics 模块
    ///（Lyrics::from_embedded）。
    /// 注意：ID3v2 的 SYLT（同步歌词）帧底层暂不支持，属后续工作。
    pub lyrics: Option<String>,

    // —— 技术参数 ——
    /// 编码格式名（如 "Mp3"、"Flac"），用户可读。
    pub codec: Option<String>,
    /// 采样率（Hz）。
    pub sample_rate: Option<u32>,
    /// 位深（bit）。
    pub bits_per_sample: Option<u32>,
    /// 通道数。
    pub channels: Option<u16>,
    /// 总时长（秒）。未知为 None。
    pub duration: Option<f64>,
    /// 平均码率（bps）。未知为 None。
    pub bitrate: Option<u64>,

    /// 封面图原始字节 + MIME（如 "image/jpeg" / "image/png"）。
    /// 来自音频内嵌图片，或缺失/损坏时的同目录图片回退。
    /// 存原始字节而非解码后的像素缓冲：控制元数据缓存占用，
    /// 像素纹理延迟到 UI 展示时按需解码缓存。
    pub cover: Option<CoverImage>,
}

/// 封面图原始数据。
///
/// 字节 + MIME 一并保存——解码时按 MIME 选 image crate loader
///（image 0.25 关闭默认 feature，当前支持 JPEG / PNG / BMP；WebP 需额外开 feature）。
#[derive(Debug, Clone)]
pub struct CoverImage {
    /// 原始编码字节（PNG/JPEG/etc.）。
    pub bytes: Vec<u8>,
    /// MIME 类型，如 "image/jpeg"、"image/png"。
    pub mime: String,
}

/// 属性弹窗一行里标签与值的分隔：半角冒号加一个空格。
///
/// 三产品逐字一致。用半角 ASCII 冒号而不是全角「：」，是跨系统排版的考虑：
/// 它的显示宽度恒为 1、不属于「东亚宽度不确定」字符，在 Windows conhost /
/// Windows Terminal、macOS Terminal、Linux 终端与 max 内置等宽字体下占位完全
/// 相同；全角冒号占 2 格，在部分终端字体下与汉字的基线和间距不一致，英文
/// 界面里更显得突兀。
pub const PROPERTY_SEPARATOR: &str = ": ";

/// 属性弹窗的一行：「标签: 值」。
///
/// 三产品逐字一致——分隔只在这里定义一次，各端不再自己拼（此前基础版在
/// 代码里加「: 」、fx 直接相连成「歌手甲 / ArtistThe Band」、max 用两个控件
/// 并排，三端格式各不相同）。
pub fn property_line(label: &str, value: &str) -> String {
    format!("{label}{PROPERTY_SEPARATOR}{value}")
}

/// 属性弹窗会请求的全部语言表键。
///
/// 各产品用单测核对自己的语言表：缺键时界面会原样显示键名（2026-12-20 max
/// 中文表缺 `prop.channels`，技术信息行显示成「prop.channels: 2」）。守卫只查
/// 「英文表 ⊇ 三端中文表」，查不出「代码用了、中文表没有」这一向。
pub const PROPERTY_ROW_KEYS: &[&str] = &[
    "metadata.unknown_title",
    "metadata.artist_label",
    "metadata.unknown_artist",
    "metadata.album_label",
    "metadata.unknown_album",
    "prop.codec",
    "msg.unknown_format",
    "prop.channels",
    "prop.duration",
    "prop.path",
    // 扩展标签行（见 `extra_tag_rows`）。
    "prop.album_artist",
    "prop.date",
    "prop.disc",
    "prop.track",
    "prop.composer",
    "prop.conductor",
    "prop.performer",
];

/// 属性弹窗的一行（已含「标签: 值」的分隔）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PropertyRow {
    /// 整行文字。
    pub text: String,
    /// 行的类别：产品层据此决定颜色 / 字重。
    pub kind: PropertyRowKind,
}

/// 属性弹窗行的类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropertyRowKind {
    /// 曲名（首行，无标签）。
    Title,
    /// 标签行：歌手、专辑与扩展标签。
    Tag,
    /// 技术信息行：编码 · 码率 · 采样率 · 位深 · 声道。
    Tech,
    /// 时长行。
    Duration,
    /// 文件路径行。
    Path,
}

/// 同文件分轨切换时取出可继续沿用的旧封面；跨文件切换返回 None。
pub fn preserved_cover(same_file: bool, metadata: Option<&TrackMetadata>) -> Option<CoverImage> {
    same_file
        .then(|| metadata.and_then(|md| md.cover.clone()))
        .flatten()
}

impl TrackMetadata {
    /// 从音频文件提取完整元数据。
    ///
    /// 内部打开文件读取标签与技术参数后立即关闭（不做完整解码）。
    /// 失败字段降级为 None，绝不返回 Err——元数据缺失不应阻塞播放。
    ///
    /// **标题兜底**：`title` 字段无论打开成功与否（底层探测没读到或文件
    /// 根本打不开）都会用 file_stem 兜底——告诉用户"是哪个文件"，不至于
    /// 看到"（无标题）"以为是首歌叫这个名字。TUI 层用 is_playing 状态
    /// 区分"能播"和"打不开"两种场景。
    pub fn from_file(path: &Path) -> Self {
        Self::from_file_with_cover(path, true)
    }

    /// 只读取标签与技术参数，供扫描/回填使用；封面由展示层按需加载。
    pub fn from_file_without_cover(path: &Path) -> Self {
        Self::from_file_with_cover(path, false)
    }

    fn from_file_with_cover(path: &Path, include_cover: bool) -> Self {
        let mut md = Self::try_extract(path, include_cover).unwrap_or_default();
        if md.title.is_none() {
            md.title = Self::fallback_title_from_path(path);
        }
        md
    }

    /// 尝试读取元数据（经 corex 的 `probe_metadata` 探测）。失败（文件不存在/损坏/无音频轨）返回 None。
    ///
    /// 与 [`Self::from_file`] 的区别：本函数不应用任何兜底策略——调用方拿到
    /// `None` 后可决定下一步行为（from_file 的策略是套上默认 + file_stem）。
    fn try_extract(path: &Path, include_cover: bool) -> Option<Self> {
        let (params, tags) = probe_metadata(path)?;
        // from_params 已把 params.duration 填入 md.duration，这里只补标签与封面。
        let mut md = Self::from_params(&params);
        md.title = tags.title;
        md.artist = tags.artist;
        md.genre = tags.genre;
        md.album = tags.album;
        md.track_number = tags.track_number;
        md.album_artist = tags.album_artist;
        md.disc_number = tags.disc_number;
        md.disc_total = tags.disc_total;
        md.date = tags.date;
        md.year = tags.year;
        md.composer = tags.composer;
        md.conductor = tags.conductor;
        md.performer = tags.performer;
        md.lyrics = tags.lyrics;
        if include_cover {
            // 内嵌封面优先；缺失或损坏不可解码时回退同目录约定/专辑名图片（见模块头说明）。
            md.cover = tags
                .cover
                .filter(|(bytes, mime)| crate::artwork::decode(bytes, Some(mime)).is_some())
                .map(|(bytes, mime)| CoverImage { bytes, mime })
                .or_else(|| Self::folder_cover(path, md.album.as_deref()));
        }

        // 码率 = 文件大小 × 8 / 时长
        // 注意：必须全程浮点计算，不能用 `dur as u64` 作除数——
        // 时长在 (0, 1) 秒时截断为 0 会触发整数除零 panic。
        if let Some(dur) = params.duration {
            if dur > 0.0 {
                if let Ok(meta) = std::fs::metadata(path) {
                    let size = meta.len();
                    md.bitrate = Some(((size as f64 * 8.0) / dur) as u64);
                }
            }
        }

        Some(md)
    }

    /// 从文件路径兜底提取 title：取 `file_stem`（去扩展名），仅当是有效
    /// UTF-8 时返回 `Some`。用于 `from_file` 的 title 兜底路径。
    ///
    /// 设计要点：
    /// - `file_stem` 对 "song.mp3" 返回 Some("song")；对 "track"（无扩展名）
    ///   也返回 Some("track")；对 ".gitignore" 这种隐藏文件返回
    ///   Some(".gitignore")（Rust Path 将其整体视为 stem，无扩展名）；
    /// - `to_str()` 失败（非 UTF-8 文件名）时返回 None，让调用方走
    ///   "（无标题）"占位而非乱码——与 fs_browser 的 UTF-8 严格策略一致。
    fn fallback_title_from_path(path: &Path) -> Option<String> {
        path.file_stem()
            .and_then(|s| s.to_str())
            .map(|s| s.to_owned())
    }

    /// 文件夹封面回退：音频文件无内嵌封面时，查其所在目录的约定图片文件。
    ///
    /// 传统文件名（大小写不敏感）：cover / folder / front / album ×
    /// jpg / jpeg / png / bmp，按清单序取第一个命中项（cover 优先于 folder 等）。
    /// 未命中时再比较专辑标签名、目录名及去掉开头或末尾年份的目录名；比较忽略
    /// 大小写、空格与标点，因此 hammersmashedface.jpg 可匹配 Hammer Smashed Face。
    /// 同目录压缩图片最多读取 32 MiB，先检查文件长度再分配；解码阶段仍限制
    /// 声明像素与分配额度。单个候选读取或解码失败时继续下一候选，全部失败返回 None。
    /// 亦供封面缩略图路径（artwork::build_thumb）在内嵌缺失/解码失败时回退。
    pub(crate) fn folder_cover(audio_path: &Path, album: Option<&str>) -> Option<CoverImage> {
        const STEMS: [&str; 4] = ["cover", "folder", "front", "album"];
        const EXTS: [&str; 4] = ["jpg", "jpeg", "png", "bmp"];
        const MAX_BYTES: u64 = 32 * 1024 * 1024;

        let normalize = |value: &str| {
            value
                .chars()
                .filter(|ch| ch.is_alphanumeric())
                .flat_map(char::to_lowercase)
                .collect::<String>()
        };
        let read_image = |path: &std::path::PathBuf, ext: &str| {
            if std::fs::metadata(path).ok()?.len() > MAX_BYTES {
                return None;
            }
            let bytes = std::fs::read(path).ok()?;
            let mime = match ext {
                "png" => "image/png",
                "bmp" => "image/bmp",
                _ => "image/jpeg",
            };
            Some(CoverImage {
                bytes,
                mime: mime.to_string(),
            })
        };

        let dir = audio_path.parent()?;
        let entries = std::fs::read_dir(dir).ok()?;
        // 收集并排序（小写文件名, 路径），保证目录枚举顺序不影响选择结果。
        let mut names: Vec<(String, std::path::PathBuf)> = Vec::new();
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file() {
                if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                    names.push((name.to_lowercase(), p));
                }
            }
        }
        names.sort_by(|left, right| left.0.cmp(&right.0));
        for stem in STEMS {
            for ext in EXTS {
                let want = format!("{stem}.{ext}");
                let Some((_, path)) = names.iter().find(|(name, _)| *name == want) else {
                    continue;
                };
                if let Some(cover) = read_image(path, ext) {
                    if crate::artwork::decode(&cover.bytes, Some(&cover.mime)).is_some() {
                        return Some(cover);
                    }
                }
            }
        }

        let mut aliases = Vec::new();
        if let Some(album) = album.map(normalize).filter(|name| !name.is_empty()) {
            aliases.push(album);
        }
        if let Some(folder) = dir.file_name().and_then(|name| name.to_str()) {
            let normalized = normalize(folder);
            if !normalized.is_empty() {
                let has_leading_year = normalized.len() > 4
                    && normalized.as_bytes()[..4].iter().all(u8::is_ascii_digit);
                let has_trailing_year = normalized.len() > 4
                    && normalized.as_bytes()[normalized.len() - 4..]
                        .iter()
                        .all(u8::is_ascii_digit);
                if has_leading_year {
                    aliases.push(normalized[4..].to_string());
                }
                if has_trailing_year {
                    aliases.push(normalized[..normalized.len() - 4].to_string());
                }
                if has_leading_year && has_trailing_year && normalized.len() > 8 {
                    aliases.push(normalized[4..normalized.len() - 4].to_string());
                }
                aliases.push(normalized);
            }
        }
        for alias in aliases {
            for ext in EXTS {
                let Some((_, path)) = names.iter().find(|(name, _)| {
                    name.rsplit_once('.').is_some_and(|(stem, extension)| {
                        extension == ext && normalize(stem) == alias
                    })
                }) else {
                    continue;
                };
                if let Some(cover) = read_image(path, ext) {
                    if crate::artwork::decode(&cover.bytes, Some(&cover.mime)).is_some() {
                        return Some(cover);
                    }
                }
            }
        }
        None
    }

    /// 仅从 AudioParams 构造技术参数部分（标签留空）。
    /// 用于已打开的解码后端复用其参数，避免重复打开文件。
    pub fn from_params(params: &AudioParams) -> Self {
        Self {
            title: None,
            artist: None,
            genre: None,
            album: None,
            track_number: None,
            album_artist: None,
            disc_number: None,
            disc_total: None,
            date: None,
            year: None,
            composer: None,
            conductor: None,
            performer: None,
            lyrics: None,
            codec: Some(params.codec_name.clone()),
            sample_rate: params.sample_rate,
            bits_per_sample: params.bits_per_sample,
            channels: params.channels,
            duration: params.duration,
            bitrate: None,
            cover: None,
        }
    }

    /// 属性弹窗的扩展标签行：`(语言表键, 值)`，只含存在的标签，顺序固定。
    ///
    /// 三产品逐字一致——键名即各端语言表里的键（`prop.album_artist` 等），
    /// 值的拼法只在这里定义一次：专辑艺术家 / 日期 / 碟号 / 曲号 / 作曲 / 指挥 / 演奏者。
    /// - 专辑艺术家与艺人相同（单艺人专辑常把艺人同时写进两个标签）、演奏者与艺人相同时
    ///   不单列，避免弹窗里两行一样的字；
    /// - 日期无原文时用年份；碟数已知时显示 `1/2`。
    pub fn extra_tag_rows(&self) -> Vec<(&'static str, String)> {
        fn push(rows: &mut Vec<(&'static str, String)>, key: &'static str, value: Option<String>) {
            if let Some(value) = value.filter(|v| !v.trim().is_empty()) {
                rows.push((key, value));
            }
        }
        let same_as_artist = |value: Option<&str>| match (value, self.artist.as_deref()) {
            (Some(value), Some(artist)) => value.trim() == artist.trim(),
            _ => false,
        };
        let mut rows = Vec::new();
        if !same_as_artist(self.album_artist.as_deref()) {
            push(&mut rows, "prop.album_artist", self.album_artist.clone());
        }
        push(
            &mut rows,
            "prop.date",
            self.date
                .clone()
                .or_else(|| self.year.map(|year| year.to_string())),
        );
        push(
            &mut rows,
            "prop.disc",
            match (self.disc_number, self.disc_total) {
                (Some(number), Some(total)) => Some(format!("{number}/{total}")),
                (Some(number), None) => Some(number.to_string()),
                (None, _) => None,
            },
        );
        push(
            &mut rows,
            "prop.track",
            self.track_number.map(|number| number.to_string()),
        );
        push(&mut rows, "prop.composer", self.composer.clone());
        push(&mut rows, "prop.conductor", self.conductor.clone());
        if !same_as_artist(self.performer.as_deref()) {
            push(&mut rows, "prop.performer", self.performer.clone());
        }
        rows
    }

    /// 属性弹窗的全部行：曲名、歌手、专辑、扩展标签、技术信息、时长、路径。
    ///
    /// 文字与顺序**三产品逐字一致**（分隔见 [`property_line`]），产品层只按
    /// [`PropertyRowKind`] 上色、按弹窗宽度截断。此前三端各拼一套：基础版
    /// 「歌手: 甲」、fx「歌手甲 / ArtistThe Band」、max 两个控件并排。
    ///
    /// `label` 把语言表键译成当前语言（含 `msg.unknown_*` 占位）；`path` 为
    /// `None` 时不输出路径行；时长无值显示 `??:??`。
    pub fn property_rows(
        &self,
        path: Option<&Path>,
        label: impl Fn(&str) -> String,
    ) -> Vec<PropertyRow> {
        let mut rows = Vec::with_capacity(8);
        rows.push(PropertyRow {
            text: self
                .title
                .clone()
                .unwrap_or_else(|| label("metadata.unknown_title")),
            kind: PropertyRowKind::Title,
        });
        rows.push(PropertyRow {
            text: property_line(
                &label("metadata.artist_label"),
                &self
                    .artist
                    .clone()
                    .unwrap_or_else(|| label("metadata.unknown_artist")),
            ),
            kind: PropertyRowKind::Tag,
        });
        rows.push(PropertyRow {
            text: property_line(
                &label("metadata.album_label"),
                &self
                    .album
                    .clone()
                    .unwrap_or_else(|| label("metadata.unknown_album")),
            ),
            kind: PropertyRowKind::Tag,
        });
        for (key, value) in self.extra_tag_rows() {
            rows.push(PropertyRow {
                text: property_line(&label(key), &value),
                kind: PropertyRowKind::Tag,
            });
        }
        let codec = self
            .codec
            .clone()
            .unwrap_or_else(|| label("msg.unknown_format"));
        rows.push(PropertyRow {
            text: format!(
                "{} · {} · {} · {} · {}",
                property_line(&label("prop.codec"), &codec),
                self.bitrate_label(),
                self.sample_rate_label(),
                self.bits_label(),
                property_line(
                    &label("prop.channels"),
                    &self.channels.unwrap_or(0).to_string(),
                ),
            ),
            kind: PropertyRowKind::Tech,
        });
        rows.push(PropertyRow {
            text: property_line(
                &label("prop.duration"),
                &self
                    .duration
                    .map(crate::time::fmt_clock)
                    .unwrap_or_else(|| "??:??".to_string()),
            ),
            kind: PropertyRowKind::Duration,
        });
        if let Some(path) = path {
            rows.push(PropertyRow {
                text: property_line(&label("prop.path"), &path.display().to_string()),
                kind: PropertyRowKind::Path,
            });
        }
        rows
    }

    // —— 中文格式化方法（供 TUI 显示）——
    /// 时长格式化为 "分:秒"（如 "3:45"），未知返回 "??:??"。
    #[cfg(test)]
    pub fn duration_label(&self) -> String {
        match self.duration {
            Some(d) => format!("{}:{:02}", (d as u64) / 60, (d as u64) % 60),
            None => "??:??".to_string(),
        }
    }

    /// 采样率格式化（如 "44.1 kHz"、"48 kHz"），未知返回 "未知"。
    pub fn sample_rate_label(&self) -> String {
        match self.sample_rate {
            Some(sr) => sample_rate_khz_label(sr),
            None => "未知".to_string(),
        }
    }

    /// 位深格式化（如 "16 bit"）。只有已确认的有损编码才显示"有损"，
    /// 无损编码或编码未知但位深缺失时如实显示"未知"。
    pub fn bits_label(&self) -> String {
        match self.bits_per_sample {
            Some(b) => format!("{b} bit"),
            None if self.codec.as_deref().is_some_and(|codec| {
                matches!(
                    codec.to_ascii_lowercase().as_str(),
                    "mp3" | "aac" | "vorbis" | "opus"
                )
            }) =>
            {
                "有损".to_string()
            }
            None => "未知".to_string(),
        }
    }

    /// 码率格式化（如 "320 kbps"），未知返回 "未知"。
    pub fn bitrate_label(&self) -> String {
        match self.bitrate {
            Some(b) => format!("{} kbps", b / 1000),
            None => "未知".to_string(),
        }
    }

    /// 通道格式化（如 "立体声"、"单声道"），未知返回 "未知"。
    pub fn channels_label(&self) -> String {
        match self.channels {
            Some(1) => "单声道".to_string(),
            Some(2) => "立体声".to_string(),
            Some(n) => format!("{n} 声道"),
            None => "未知".to_string(),
        }
    }

    /// 引擎回落（纯函数口径）：FFmpeg 长尾曲目的文件探测只有兜底记录
    ///（技术字段全 None），用后端 open 实测的源参数补齐 codec / 采样率 /
    /// 声道 / 位深 / 时长。已有值不覆盖（元数据优先）；码率无引擎侧
    /// 来源不补（保持元数据单源）。与 max 属性弹窗同一语义。
    pub fn overlay_engine_params(
        mut self,
        codec: Option<String>,
        rate: Option<u32>,
        channels: Option<u16>,
        bits: Option<u32>,
        duration: Option<f64>,
    ) -> Self {
        self.codec = self.codec.or(codec);
        self.sample_rate = self.sample_rate.or(rate);
        self.channels = self.channels.or(channels);
        self.bits_per_sample = self.bits_per_sample.or(bits);
        self.duration = self.duration.or(duration);
        self
    }

    /// 引擎回落便捷封装：以引擎实测源参数快照（后端 open 时的
    /// `AudioParams`）补缺（字段语义见 [`Self::overlay_engine_params`]；
    /// 时长仅取有效正值）；无快照时原样返回。TUI 双端属性弹窗共用
    /// 本入口，避免回落逻辑双份实现。
    pub fn overlaid_with_engine_params(self, params: Option<AudioParams>) -> Self {
        let Some(p) = params else {
            return self;
        };
        self.overlay_engine_params(
            Some(p.codec_name),
            p.sample_rate,
            p.channels,
            p.bits_per_sample,
            p.duration.filter(|d| *d > 0.0),
        )
    }

    /// 技术参数行文本（编码 · 码率 · 采样率 · 位深）：元数据优先，
    /// 缺失段回落引擎实测源参数（FFmpeg 长尾格式探测为空时仍显示真实
    /// 参数）；引擎侧也无值时维持原降级文案。码率无引擎侧来源不补。
    /// `unknown_format` 为编码名缺失时的本地化占位（如 i18n
    /// `msg.unknown_format`）。tuneux / tuneux-fx 双端共用本函数，
    /// 保证回落口径一致。
    pub fn tech_line_with_engine(
        &self,
        eng_codec: Option<&str>,
        eng_rate: Option<u32>,
        eng_bits: Option<u32>,
        unknown_format: &str,
    ) -> String {
        let codec = self
            .codec
            .as_deref()
            .or(eng_codec)
            .unwrap_or(unknown_format);
        let rate = match self.sample_rate.or(eng_rate) {
            Some(r) => sample_rate_khz_label(r),
            None => self.sample_rate_label(),
        };
        let bits = match self.bits_per_sample.or(eng_bits) {
            Some(b) => format!("{b} bit"),
            None => self.bits_label(),
        };
        format!("{} · {} · {} · {}", codec, self.bitrate_label(), rate, bits)
    }
    /// 采样率语义标签（产品据此本地化，替代 *_label 的中文硬编码）。
    #[cfg(test)]
    pub fn sample_rate_display(&self) -> SampleRateDisplay {
        match self.sample_rate {
            Some(sr) => SampleRateDisplay::KHz(sr as f64 / 1000.0),
            None => SampleRateDisplay::Unknown,
        }
    }
    /// 位深语义标签。
    #[cfg(test)]
    pub fn bits_display(&self) -> BitsDisplay {
        match self.bits_per_sample {
            Some(b) => BitsDisplay::Bits(b),
            None => {
                if self.codec.as_deref().is_some_and(|c| {
                    c.eq_ignore_ascii_case("mp3")
                        || c.eq_ignore_ascii_case("aac")
                        || c.eq_ignore_ascii_case("vorbis")
                        || c.eq_ignore_ascii_case("opus")
                }) {
                    BitsDisplay::Lossy
                } else {
                    BitsDisplay::Unknown
                }
            }
        }
    }
    /// 通道数语义标签。
    #[cfg(test)]
    pub fn channels_display(&self) -> ChannelsDisplay {
        match self.channels {
            Some(1) => ChannelsDisplay::Mono,
            Some(2) => ChannelsDisplay::Stereo,
            Some(n) => ChannelsDisplay::Multi(n),
            None => ChannelsDisplay::Unknown,
        }
    }

    /// 一行式技术摘要（如 "MP3 · 320 kbps · 44.1 kHz · 立体声"）。
    /// 用于控制条等紧凑显示位置。
    pub fn tech_summary(&self) -> String {
        let mut parts = Vec::new();
        if let Some(c) = &self.codec {
            parts.push(c.clone());
        }
        if self.bitrate.is_some() {
            parts.push(self.bitrate_label());
        }
        if self.sample_rate.is_some() {
            parts.push(self.sample_rate_label());
        }
        if self.channels.is_some() {
            parts.push(self.channels_label());
        }
        parts.join(" · ")
    }
}

/// 单个播放条目的显示时长（秒）。
///
/// `duration` 为该条目**文件总时长**口径（`TrackMetadata::duration`；
/// 传 `None` 表示尚未读到）。普通曲目即文件时长；CUE 分轨优先取
/// 区间长度，末轨（无终点）取「文件时长 − 起点」。
///
/// 与 `engine.duration()` 无关：区间播放下引擎时长已被覆盖为区间长度，
/// 不得混用。
pub fn item_duration_secs(
    cue_start_ms: Option<u64>,
    cue_end_ms: Option<u64>,
    duration: Option<f64>,
) -> f64 {
    let Some(start_ms) = cue_start_ms else {
        return duration.unwrap_or(0.0);
    };
    match cue_end_ms {
        Some(end_ms) => end_ms.saturating_sub(start_ms) as f64 / 1000.0,
        None => duration
            .map(|file| (file - start_ms as f64 / 1000.0).max(0.0))
            .unwrap_or(0.0),
    }
}

/// 专辑组头信息：曲目数 + 总时长，外加**时长是否完整**。
///
/// `durations` 为组内各条目的 `(起点毫秒, 终点毫秒, 文件时长)`，顺序无关。
///
/// 返回 `complete = false` 表示**至少有一条**条目尚未读到时长——此时
/// `total` 只是已知部分之和，**不是专辑真实总时长**。调用方据此决定
/// 显示 `--:--` 还是数值，并且应当去请求缺失的元数据。
///
/// 为什么要有这个标志：各产品的元数据缓存是**按需填充**的（光标选中
/// 才读盘），若直接把「已知部分之和」当总时长显示，用户会看到组头时长
/// 随光标移动不断变大——这是实际缺陷，不是显示误差。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlbumSummary {
    /// 组内条目数。
    pub track_count: usize,
    /// 已知时长之和（秒）。`complete == false` 时小于真实总时长。
    pub total_secs: u64,
    /// 组内全部条目都已读到时长。
    pub complete: bool,
}

/// 专辑组头的歌手汇总：组内条目的 artist 去重、去空、保持出现顺序。
///
/// `artists` 为组内各条目的 artist（`None` = 该条目尚未读到元数据或无此
/// 标签）。`threshold` 为「超过多少位判为群星」的界限（三产品统一取 3）。
///
/// **返回 `is_various = false` 且 `names` 为空** 时无法区分「确实没有
/// 歌手标签」与「还没读到」——调用方在元数据未读齐（见
/// [`AlbumSummary::complete`]）时不应据此断定「未知艺人」。歌手数量判定
/// 同理：缓存不全时可能少算，调用方应在 `complete` 后再下「群星」结论。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlbumArtists {
    /// 去重后的歌手名（保持出现顺序）。超过阈值时为空，改看 `is_various`。
    pub names: Vec<String>,
    /// 组内不同歌手数超过阈值（应显示「群星」）。
    pub is_various: bool,
}

/// 汇总专辑组头歌手（纯函数），见 [`AlbumArtists`]。
pub fn album_artists<'a>(
    artists: impl IntoIterator<Item = Option<&'a str>>,
    threshold: usize,
) -> AlbumArtists {
    let mut names: Vec<String> = Vec::new();
    for artist in artists.into_iter().flatten() {
        let artist = artist.trim();
        if artist.is_empty() || names.iter().any(|n| n == artist) {
            continue;
        }
        names.push(artist.to_string());
    }
    let is_various = names.len() > threshold;
    AlbumArtists { names, is_various }
}

/// 从播放条目取时长三元组，供 [`album_summary`] 使用。
///
/// `duration` 为该条目**文件总时长**口径（元数据缓存里的值；未读到传
/// `None`）。CUE 分轨带起止毫秒，普通曲目两者皆 `None`。
pub fn item_duration_triple(
    item: &crate::PlaylistItem,
    duration: Option<f64>,
) -> (Option<u64>, Option<u64>, Option<f64>) {
    match &item.cue {
        Some(cue) => (Some(cue.start_ms), cue.end_ms, duration),
        None => (None, None, duration),
    }
}

/// 一批条目的显示标签（纯函数）：曲目数、总时长、时长是否完整。
///
/// 复用 [`album_summary`]——「一组条目的汇总」对专辑组头与整个播放列表
/// 是同一件事，不另写算法。各产品在列表底部统计栏调用。
pub fn playlist_summary(
    durations: &[(Option<u64>, Option<u64>, Option<f64>)],
    has_missing: bool,
) -> AlbumSummary {
    album_summary(durations, has_missing)
}

/// 列表统计栏文案（纯函数，三产品逐字一致）。
///
/// 各参数是已按语言表取好的**模板**：
/// - `summary_fmt`：`共 {{}} 首 · {{}}`（曲目数，时长或占位）
/// - `filtered_fmt`：`匹配 {{}} / 共 {{}} 首 · {{}}`（命中数，总数，时长或占位）
/// - `total_fmt`：`总时长 {{}}`（仅时长或占位；`show_total_only` 时用）
///
/// `visible` 为 `Some(n)` 表示处于过滤态、显示 `n` 条命中。时长未读齐时
/// 显示 `--:--` 而非部分和（与组头同口径）。
pub fn playlist_summary_text(
    summary: &AlbumSummary,
    visible: Option<usize>,
    total_items: usize,
    summary_fmt: &str,
    filtered_fmt: &str,
    time_label: &str,
) -> String {
    let time = if summary.complete {
        time_label.to_string()
    } else {
        "--:--".to_string()
    };
    match visible {
        Some(n) => filtered_fmt
            .replacen("{}", &n.to_string(), 1)
            .replacen("{}", &total_items.to_string(), 1)
            .replacen("{}", &time, 1),
        None => summary_fmt
            .replacen("{}", &summary.track_count.to_string(), 1)
            .replacen("{}", &time, 1),
    }
}

/// 封面墙的专辑列表（纯函数，三产品统一口径）：去重的 `(专辑名, 代表曲目路径)`。
///
/// 去重键 = 专辑名 + 父目录 —— 同名不同专辑（如多张 "Greatest Hits"）不误
/// 合并；同目录同名归并。按播放列表出现顺序，代表曲目取该专辑第一次出现
/// 的条目（播放它即从该专辑开头开始）。
///
/// `unknown_album` 是「无专辑」条目的归并标签（由调用方按当前语言取好）。
pub fn cover_album_list(
    items: &[crate::PlaylistItem],
    unknown_album: &str,
) -> Vec<(String, std::path::PathBuf)> {
    let mut seen: std::collections::HashSet<(String, Option<std::path::PathBuf>)> =
        std::collections::HashSet::new();
    let mut albums: Vec<(String, std::path::PathBuf)> = Vec::new();
    for item in items {
        let album = item
            .album
            .clone()
            .unwrap_or_else(|| unknown_album.to_string());
        let dir = item.path.parent().map(|p| p.to_path_buf());
        if seen.insert((album.clone(), dir)) {
            albums.push((album, item.path.clone()));
        }
    }
    albums
}

/// 汇总专辑组头信息（纯函数）。逐条目走 [`item_duration_secs`]。
///
/// `has_missing = true` 表示调用方已知组内还有条目连元数据都拿不到
///（文件不存在等）；这类条目同样计入「不完整」。
pub fn album_summary(
    durations: &[(Option<u64>, Option<u64>, Option<f64>)],
    has_missing: bool,
) -> AlbumSummary {
    let mut total = 0.0_f64;
    let mut complete = !has_missing;
    for &(start_ms, end_ms, duration) in durations {
        // 判「是否已知」只看文件时长是否读到；CUE 有显式终点的条目
        // 即使文件时长未知也能算准区间长度，算已知。
        let known = duration.is_some() || (start_ms.is_some() && end_ms.is_some());
        if !known {
            complete = false;
        }
        total += item_duration_secs(start_ms, end_ms, duration);
    }
    AlbumSummary {
        track_count: durations.len(),
        // 四舍五入到整秒，与各产品 fmt_time 的取整口径一致。
        total_secs: (total.max(0.0) + 0.5) as u64,
        complete,
    }
}

// =============================================================================
// 单元测试
// =============================================================================
#[cfg(test)]
mod tests {
    // 测试里故意反复改字段验证不同取值，Default::default() 后逐字段赋值
    // 是刻意的可读性选择，压制 clippy 的 field_reassign_with_default 建议。
    #![allow(clippy::field_reassign_with_default)]
    use super::*;

    /// 专辑组头时长：必须区分「全部已知」与「只知一部分」。
    ///
    /// 回归真实缺陷：元数据缓存按需填充（光标选中才读盘），组头直接把
    /// 「已知部分之和」当总时长显示，用户看到组头时长随光标移动不断变大。
    #[test]
    fn album_summary_reports_incomplete_until_every_duration_known() {
        // 三首曲目，都还没读元数据。
        let none = (None, None, None);
        let a = album_summary(&[none, none, none], false);
        assert_eq!(a.track_count, 3);
        assert!(!a.complete, "一条时长都没读到，不得声称完整");
        assert_eq!(a.total_secs, 0);

        // 光标掠过第一首（时长 240s）——旧实现会显示 4:00。
        let b = album_summary(&[(None, None, Some(240.0)), none, none], false);
        assert!(!b.complete, "还有两首未知，仍是部分和");
        assert_eq!(b.total_secs, 240);

        // 再掠过第二首（300s）——旧实现会显示 9:00。
        let c = album_summary(
            &[(None, None, Some(240.0)), (None, None, Some(300.0)), none],
            false,
        );
        assert!(!c.complete);
        assert_eq!(c.total_secs, 540);

        // 三首都读到：现在才是完整总时长 15:00。
        let d = album_summary(
            &[
                (None, None, Some(240.0)),
                (None, None, Some(300.0)),
                (None, None, Some(360.0)),
            ],
            false,
        );
        assert!(d.complete);
        assert_eq!(d.total_secs, 900);
    }

    /// 组头歌手：去重保序；超过阈值判群星；空白与 None 跳过。
    #[test]
    fn album_artists_dedup_and_various() {
        let a = album_artists([Some("A"), Some("B"), Some("A"), Some("  "), None], 3);
        assert_eq!(a.names, vec!["A", "B"]);
        assert!(!a.is_various);
        // 恰好 3 位：不超过阈值 3，不算群星。
        let b = album_artists([Some("A"), Some("B"), Some("C")], 3);
        assert_eq!(b.names.len(), 3);
        assert!(!b.is_various);
        // 4 位：群星。
        let c = album_artists([Some("A"), Some("B"), Some("C"), Some("D")], 3);
        assert!(c.is_various);
        // 全空 / 全 None。
        let d = album_artists([None, Some("")], 3);
        assert!(d.names.is_empty());
        assert!(!d.is_various);
        // 同名不同大小写视为不同歌手（保留原样，不做归一——人名大小写有意义）。
        let e = album_artists([Some("abc"), Some("ABC")], 3);
        assert_eq!(e.names.len(), 2);
    }

    /// 真实文件集成（需本机曲库；不存在则跳过）：对一张真实专辑逐文件读
    /// 元数据并汇总，验证组头总时长与逐首之和一致、且判为完整。
    #[test]
    fn real_album_summary_matches_sum_of_tracks() {
        let dir = std::path::PathBuf::from(
            "/media/zhanzhang/zhanzhang/zhanzhang/Music/Grand Theft Auto VI - Grand Theft Auto VI The Album (2026 Soundtrack) [FLAC 24-48]",
        );
        if !dir.is_dir() {
            eprintln!("跳过：曲库未挂载");
            return;
        }
        let mut files: Vec<_> = std::fs::read_dir(&dir)
            .expect("读目录")
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("flac"))
            })
            .collect();
        files.sort();
        let durations: Vec<_> = files
            .iter()
            .map(|p| {
                let md = TrackMetadata::from_file_without_cover(p);
                (None, None, md.duration)
            })
            .collect();
        let n_unknown = durations.iter().filter(|d| d.2.is_none()).count();
        let summary = album_summary(&durations, false);
        let sum: f64 = durations.iter().filter_map(|d| d.2).sum();
        eprintln!(
            "曲目 {} 首 / 时长未知 {} 首 / 组头总时长 {} 秒 ({:02}:{:02}) / 逐首之和 {:.1} 秒 / complete={}",
            summary.track_count, n_unknown, summary.total_secs,
            summary.total_secs / 60, summary.total_secs % 60, sum, summary.complete,
        );
        assert_eq!(summary.track_count, durations.len());
        assert_eq!(n_unknown, 0, "真实 FLAC 都应读到时长");
        assert!(summary.complete);
        assert_eq!(summary.total_secs, (sum + 0.5) as u64, "组头 = 逐首之和");
    }

    /// 条目 → 时长三元组：CUE 带起止，普通曲目只有文件时长。
    #[test]
    fn item_duration_triple_plain_and_cue() {
        let plain = crate::PlaylistItem {
            path: std::path::PathBuf::from("/m/a.flac"),
            album: None,
            track_number: None,
            cue: None,
        };
        assert_eq!(
            item_duration_triple(&plain, Some(200.0)),
            (None, None, Some(200.0))
        );
        assert_eq!(item_duration_triple(&plain, None), (None, None, None));
        let mut cue = plain.clone();
        cue.cue = Some(crate::CueRef {
            index: 1,
            title: "T".into(),
            performer: None,
            start_ms: 30_000,
            end_ms: Some(90_000),
        });
        assert_eq!(
            item_duration_triple(&cue, Some(300.0)),
            (Some(30_000), Some(90_000), Some(300.0))
        );
    }

    /// 整个列表的汇总与专辑组头同一算法：跨多张专辑累加，未读到判不完整。
    #[test]
    fn playlist_summary_sums_across_albums() {
        let item = |album: &str| crate::PlaylistItem {
            path: std::path::PathBuf::from(format!("/m/{album}.flac")),
            album: Some(album.into()),
            track_number: Some(1),
            cue: None,
        };
        let (a, b, c) = (item("a"), item("b"), item("c"));

        // c 的时长未读到：不完整，总时长只是已知部分。
        let partial = playlist_summary(
            &[
                item_duration_triple(&a, Some(100.0)),
                item_duration_triple(&b, Some(200.0)),
                item_duration_triple(&c, None),
            ],
            false,
        );
        assert_eq!(partial.track_count, 3);
        assert!(!partial.complete);
        assert_eq!(partial.total_secs, 300);

        // 全部读到：完整；350.5 四舍五入为 351。
        let complete = playlist_summary(
            &[
                item_duration_triple(&a, Some(100.0)),
                item_duration_triple(&b, Some(200.0)),
                item_duration_triple(&c, Some(50.5)),
            ],
            false,
        );
        assert!(complete.complete);
        assert_eq!(complete.total_secs, 351);

        // 调用方已知有条目拿不到：即使传入的三元组都已知也判不完整。
        let with_missing = playlist_summary(
            &[
                item_duration_triple(&a, Some(100.0)),
                item_duration_triple(&b, Some(200.0)),
            ],
            true,
        );
        assert!(!with_missing.complete);

        // 空列表：0 首、完整、0 秒（不是「未知」）。
        let empty = playlist_summary(&[], false);
        assert_eq!(empty.track_count, 0);
        assert!(empty.complete);
        assert_eq!(empty.total_secs, 0);
    }

    /// 统计栏文案：未过滤 / 过滤 / 时长未读齐三种形态，占位符按序替换。
    #[test]
    fn playlist_summary_text_formats() {
        let complete = AlbumSummary {
            track_count: 12,
            total_secs: 3600,
            complete: true,
        };
        let s = playlist_summary_text(
            &complete,
            None,
            12,
            "共 {} 首 · {}",
            "匹配 {} / 共 {} 首 · {}",
            "1:00:00",
        );
        assert_eq!(s, "共 12 首 · 1:00:00");
        // 过滤态：命中数取调用方给的 visible，总数取 total_items。
        let f = playlist_summary_text(
            &complete,
            Some(3),
            12,
            "共 {} 首 · {}",
            "匹配 {} / 共 {} 首 · {}",
            "1:00:00",
        );
        assert_eq!(f, "匹配 3 / 共 12 首 · 1:00:00");
        // 时长未读齐：忽略传入的时长，显示占位。
        let partial = AlbumSummary {
            track_count: 12,
            total_secs: 999,
            complete: false,
        };
        let p = playlist_summary_text(
            &partial,
            None,
            12,
            "共 {} 首 · {}",
            "匹配 {} / 共 {} 首 · {}",
            "16:39",
        );
        assert_eq!(p, "共 12 首 · --:--", "未读齐不得显示部分和");
        // 时长参数已含占位也原样使用（调用方传 "--:--" 时结果相同）。
        let q = playlist_summary_text(
            &partial,
            None,
            12,
            "共 {} 首 · {}",
            "匹配 {} / 共 {} 首 · {}",
            "--:--",
        );
        assert_eq!(q, "共 12 首 · --:--");
    }

    /// 时长取整口径：与各产品 fmt_time 一致（四舍五入到整秒）。
    #[test]
    fn album_summary_rounds_to_whole_seconds() {
        // 59.6s + 0.4s = 60.0s；逐条四舍五入会得 60+0=60，求和后舍入得 60。
        let s = album_summary(&[(None, None, Some(59.6)), (None, None, Some(0.4))], false);
        assert!(s.complete);
        assert_eq!(s.total_secs, 60);
        // 两首各 0.3s：逐条舍入会得 0+0=0，求和后舍入得 1。
        let t = album_summary(&[(None, None, Some(0.3)), (None, None, Some(0.3))], false);
        assert_eq!(t.total_secs, 1, "应先求和再舍入，而非逐条舍入");
    }

    /// CUE 分轨：有显式终点时，即使文件时长未知也能算准，视为已知。
    #[test]
    fn album_summary_cue_ranges() {
        // 分轨 [60s, 180s)：区间长度 120s，不依赖文件时长。
        let s = album_summary(&[(Some(60_000), Some(180_000), None)], false);
        assert!(s.complete, "CUE 有终点即可算准");
        assert_eq!(s.total_secs, 120);
        // 末轨（无终点）：需文件时长才能算「文件时长 − 起点」。
        let t = album_summary(&[(Some(120_000), None, None)], false);
        assert!(!t.complete, "末轨无文件时长时未知");
        let u = album_summary(&[(Some(120_000), None, Some(300.0))], false);
        assert!(u.complete);
        assert_eq!(u.total_secs, 180);
    }

    /// 组内有条目连元数据都拿不到（文件不存在）：计入不完整。
    #[test]
    fn album_summary_marks_missing_as_incomplete() {
        let s = album_summary(&[(None, None, Some(100.0))], true);
        assert_eq!(s.track_count, 1);
        assert!(!s.complete);
    }

    /// 单条目时长：普通曲目取文件时长；缺失为 0。
    #[test]
    fn item_duration_secs_plain_track() {
        assert_eq!(item_duration_secs(None, None, Some(245.7)), 245.7);
        assert_eq!(item_duration_secs(None, None, None), 0.0);
        // CUE 起点超过文件时长（损坏的 cue）：钳到 0 而非负数。
        assert_eq!(item_duration_secs(Some(400_000), None, Some(300.0)), 0.0);
    }

    #[test]
    fn preserved_cover_only_carries_within_same_file() {
        let mut metadata = TrackMetadata::default();
        metadata.cover = Some(CoverImage {
            bytes: vec![1, 2, 3],
            mime: "image/png".to_string(),
        });
        let carried = preserved_cover(true, Some(&metadata)).expect("同文件应保留封面");
        assert_eq!(carried.bytes, [1, 2, 3]);
        assert!(preserved_cover(false, Some(&metadata)).is_none());
        assert!(preserved_cover(true, None).is_none());
    }

    #[test]
    fn format_sample_rate() {
        let mut md = TrackMetadata::default();
        md.sample_rate = Some(44100);
        assert_eq!(md.sample_rate_label(), "44.1 kHz");
        md.sample_rate = Some(48000);
        assert_eq!(md.sample_rate_label(), "48 kHz");
        md.sample_rate = Some(96000);
        assert_eq!(md.sample_rate_label(), "96 kHz");
        md.sample_rate = None;
        assert_eq!(md.sample_rate_label(), "未知");
    }

    #[test]
    fn format_duration() {
        let mut md = TrackMetadata::default();
        md.duration = Some(225.0); // 3 分 45 秒
        assert_eq!(md.duration_label(), "3:45");
        md.duration = Some(59.0);
        assert_eq!(md.duration_label(), "0:59");
        md.duration = None;
        assert_eq!(md.duration_label(), "??:??");
    }

    #[test]
    fn format_bitrate() {
        let mut md = TrackMetadata::default();
        md.bitrate = Some(320_000);
        assert_eq!(md.bitrate_label(), "320 kbps");
        md.bitrate = Some(1_411_200); // CD 质量
        assert_eq!(md.bitrate_label(), "1411 kbps");
        md.bitrate = None;
        assert_eq!(md.bitrate_label(), "未知");
    }

    #[test]
    fn format_bits_and_channels() {
        let mut md = TrackMetadata::default();
        md.bits_per_sample = Some(16);
        assert_eq!(md.bits_label(), "16 bit");
        md.bits_per_sample = None;
        assert_eq!(md.bits_label(), "未知", "编码未知不能冒充有损");
        md.codec = Some("FLAC".into());
        assert_eq!(md.bits_label(), "未知", "无损编码缺位深应报未知");
        md.codec = Some("MP3".into());
        assert_eq!(md.bits_label(), "有损");

        md.channels = Some(1);
        assert_eq!(md.channels_label(), "单声道");
        md.channels = Some(2);
        assert_eq!(md.channels_label(), "立体声");
        md.channels = Some(6);
        assert_eq!(md.channels_label(), "6 声道");
        md.channels = None;
        assert_eq!(md.channels_label(), "未知");
    }

    #[test]
    fn tech_summary_combines() {
        let md = TrackMetadata {
            codec: Some("MP3".to_string()),
            bitrate: Some(320_000),
            sample_rate: Some(44100),
            channels: Some(2),
            ..Default::default()
        };
        assert_eq!(md.tech_summary(), "MP3 · 320 kbps · 44.1 kHz · 立体声");
    }

    /// kHz 格式单一来源：DSD→PCM 出口率 352800 应为 "352.8 kHz"
    ///（与 sample_rate_label 同格式，引擎回落路径复用）。
    #[test]
    fn sample_rate_khz_label_formats() {
        assert_eq!(sample_rate_khz_label(44_100), "44.1 kHz");
        assert_eq!(sample_rate_khz_label(48_000), "48 kHz");
        assert_eq!(sample_rate_khz_label(352_800), "352.8 kHz");
        assert_eq!(sample_rate_khz_label(2_822_400), "2822.4 kHz");
    }

    /// 引擎回落：缺失字段补齐、已有字段不覆盖（元数据优先于引擎实测）。
    #[test]
    fn overlay_engine_params_fills_missing_keeps_existing() {
        let md = TrackMetadata {
            sample_rate: Some(44_100),
            ..Default::default()
        };
        let out = md.overlay_engine_params(
            Some("dsd_lsbf_planar".into()),
            Some(352_800),
            Some(2),
            Some(32),
            Some(10.0),
        );
        assert_eq!(out.codec.as_deref(), Some("dsd_lsbf_planar"));
        assert_eq!(out.channels, Some(2));
        assert_eq!(out.bits_per_sample, Some(32));
        assert_eq!(out.duration, Some(10.0));
        assert_eq!(out.sample_rate, Some(44_100), "已有字段不被覆盖");
        // 引擎全空时为 no-op
        let md = TrackMetadata {
            title: Some("x".into()),
            ..Default::default()
        };
        let out = md.overlay_engine_params(None, None, None, None, None);
        assert_eq!(out.codec, None);
        assert_eq!(out.title.as_deref(), Some("x"));
    }

    /// AudioParams 快照回落：整包字段映射、非正时长滤除、无快照原样返回。
    #[test]
    fn overlaid_with_engine_params_maps_fields() {
        let p = AudioParams::new(
            Some(352_800),
            Some(2),
            Some(32),
            "dts".into(),
            0,
            Some(12.5),
        );
        let out = TrackMetadata::default().overlaid_with_engine_params(Some(p));
        assert_eq!(out.codec.as_deref(), Some("dts"));
        assert_eq!(out.sample_rate, Some(352_800));
        assert_eq!(out.duration, Some(12.5));
        // 零时长不补（与 max 属性弹窗 >0.0 口径一致）
        let p = AudioParams::new(None, None, None, "x".into(), 0, Some(0.0));
        let out = TrackMetadata::default().overlaid_with_engine_params(Some(p));
        assert_eq!(out.duration, None);
        // 无快照：no-op
        let md = TrackMetadata {
            title: Some("t".into()),
            ..Default::default()
        };
        let out = md.overlaid_with_engine_params(None);
        assert_eq!(out.title.as_deref(), Some("t"));
        assert_eq!(out.codec, None);
    }

    /// 技术行回落：元数据缺失段用引擎实测值；码率保持元数据单源；
    /// 引擎也缺时维持原降级文案。
    #[test]
    fn tech_line_engine_fallback() {
        // FFmpeg 长尾兜底记录（全 None）→ 引擎实测值补齐
        let md = TrackMetadata::default();
        assert_eq!(
            md.tech_line_with_engine(Some("dts"), Some(96_000), Some(32), "未知格式"),
            "dts · 未知 · 96 kHz · 32 bit"
        );
        // 元数据优先：已有字段不被引擎值覆盖
        let md = TrackMetadata {
            codec: Some("FLAC".into()),
            bitrate: Some(900_000),
            sample_rate: Some(44_100),
            bits_per_sample: Some(16),
            ..Default::default()
        };
        assert_eq!(
            md.tech_line_with_engine(Some("dts"), Some(96_000), Some(32), "未知格式"),
            "FLAC · 900 kbps · 44.1 kHz · 16 bit"
        );
        // 双缺：编码与位深都未知，不能把未知编码断定为有损。
        let md = TrackMetadata::default();
        assert_eq!(
            md.tech_line_with_engine(None, None, None, "未知格式"),
            "未知格式 · 未知 · 未知 · 未知"
        );
    }

    #[test]
    fn title_falls_back_to_filename() {
        let path = std::path::Path::new("/music/我的歌.mp3");
        let md = TrackMetadata::from_file(path);
        // 文件打不开时仍走 file_stem 兜底，让用户至少知道是哪个文件
        assert_eq!(md.title.as_deref(), Some("我的歌"));
    }

    /// `fallback_title_from_path` 的纯函数单测：不依赖文件系统、音频探测。
    #[test]
    fn fallback_title_normal() {
        // 普通文件：去扩展名
        assert_eq!(
            TrackMetadata::fallback_title_from_path(Path::new("/music/song.mp3")),
            Some("song".into())
        );
        // 无扩展名：整个文件名就是 stem
        assert_eq!(
            TrackMetadata::fallback_title_from_path(Path::new("/music/track")),
            Some("track".into())
        );
        // 多个点：只去最后一个扩展名
        assert_eq!(
            TrackMetadata::fallback_title_from_path(Path::new("/x/archive.tar.gz")),
            Some("archive.tar".into())
        );
        // 隐藏文件（Unix 习惯以 . 开头）：在 Rust Path 看来没有"扩展名"，
        // file_stem 返回整个文件名。保留为"显示原文件名"是合理行为
        // （fs_browser 已经过滤了隐藏文件，理论上走不到这里）。
        assert_eq!(
            TrackMetadata::fallback_title_from_path(Path::new(".gitignore")),
            Some(".gitignore".into())
        );
        // 空路径：file_stem 返回 None
        assert_eq!(TrackMetadata::fallback_title_from_path(Path::new("")), None);
    }

    /// `from_file` 在打开失败时也走 file_stem 兜底（这是这次改动的关键回归点）。
    /// 用一个肯定打不开的路径（不存在的文件）触发 `try_extract` 返回 None。
    #[test]
    fn from_file_fallback_when_open_fails() {
        let path = Path::new("/this/path/does/not/exist/我的歌.flac");
        let md = TrackMetadata::from_file(path);
        // 打开失败 → title 用 file_stem 兜底
        assert_eq!(md.title.as_deref(), Some("我的歌"));
        // 其他字段保持 default 状态
        assert!(md.artist.is_none());
        assert!(md.album.is_none());
        assert!(md.duration.is_none());
    }

    /// 造一个最小合法 RIFF WAV（44.1kHz / 16-bit / mono / 0.5s 静音），
    /// 无内嵌封面。供需要真实音频文件的测试复用。
    fn write_test_wav(path: &Path) {
        let sample_rate: u32 = 44100;
        let channels: u16 = 1;
        let bits: u16 = 16;
        let num_samples: u32 = sample_rate / 2; // 0.5 秒
        let data_size: u32 = num_samples * (bits / 8) as u32 * channels as u32;
        let byte_rate: u32 = sample_rate * channels as u32 * (bits / 8) as u32;
        let block_align: u16 = channels * (bits / 8);

        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_size).to_le_bytes());
        wav.extend_from_slice(b"WAVE");
        wav.extend_from_slice(b"fmt ");
        wav.extend_from_slice(&16u32.to_le_bytes()); // fmt 块大小
        wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
        wav.extend_from_slice(&channels.to_le_bytes());
        wav.extend_from_slice(&sample_rate.to_le_bytes());
        wav.extend_from_slice(&byte_rate.to_le_bytes());
        wav.extend_from_slice(&block_align.to_le_bytes());
        wav.extend_from_slice(&bits.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_size.to_le_bytes());
        wav.resize(wav.len() + data_size as usize, 0); // 静音样本

        std::fs::write(path, &wav).unwrap();
    }

    /// 回归测试：亚秒时长（0.5s）的音频文件计算码率时不能触发整数
    /// 除零 panic。旧实现 `(size * 8) / dur as u64` 对 dur ∈ (0, 1) 秒时
    /// `dur as u64` 截断为 0 → 除零崩溃；修复后全程浮点计算。
    /// 测试文件用代码内生成的 RIFF WAV（0.5s 静音），不依赖外部夹具，
    /// 因此不需要 #[ignore]。
    #[test]
    fn subsecond_audio_no_div_zero_panic() {
        let dir = std::env::temp_dir().join("tuneux_metadata_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("subsecond.wav");
        write_test_wav(&path);

        // 核心断言：亚秒文件不 panic，且码率正确（≈44100B×8/0.5s≈705kbps）
        let md = TrackMetadata::from_file(&path);
        assert!(md.duration.is_some(), "亚秒 WAV 应能读出时长");
        let bitrate = md.bitrate.expect("亚秒 WAV 应能算出码率（不得除零）");
        assert!(
            (bitrate as f64 - 705_600.0).abs() < 50_000.0,
            "码率应在 705kbps 附近，实际 {bitrate}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    // —— 文件夹封面回退 ——

    /// 准备临时目录：一张无内嵌封面的 WAV + 可选的若干图片文件。
    /// 返回（目录, WAV 路径）；调用方负责清理目录。
    fn setup_cover_dir(
        tag: &str,
        images: &[(&str, &[u8])],
    ) -> (std::path::PathBuf, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("tuneux_cover_test_{tag}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("track.wav");
        write_test_wav(&wav);
        for (name, bytes) in images {
            std::fs::write(dir.join(name), bytes).unwrap();
        }
        (dir, wav)
    }

    fn tiny_image(fmt: image::ImageFormat, rgb: [u8; 3]) -> Vec<u8> {
        let img = image::RgbImage::from_pixel(2, 2, image::Rgb(rgb));
        let mut buf = std::io::Cursor::new(Vec::new());
        img.write_to(&mut buf, fmt).expect("应能编码测试封面");
        buf.into_inner()
    }

    /// 无内嵌封面时，同目录 cover.jpg 被回退读取，MIME 按扩展名推断。
    #[test]
    fn folder_cover_picks_cover_jpg() {
        let jpg = tiny_image(image::ImageFormat::Jpeg, [200, 40, 40]);
        let (dir, wav) = setup_cover_dir("basic", &[("cover.jpg", &jpg)]);
        let md = TrackMetadata::from_file(&wav);
        let cover = md.cover.expect("应回退到 cover.jpg");
        assert_eq!(cover.mime, "image/jpeg");
        assert_eq!(cover.bytes, jpg);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn folder_cover_picks_bmp() {
        let bmp = tiny_image(image::ImageFormat::Bmp, [40, 120, 220]);
        let (dir, wav) = setup_cover_dir("bmp", &[("cover.bmp", &bmp)]);
        let md = TrackMetadata::from_file(&wav);
        let cover = md.cover.expect("应回退到 cover.bmp");
        assert_eq!(cover.mime, "image/bmp");
        assert_eq!(cover.bytes, bmp);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 优先级：cover 先于 folder；jpg 先于 png。
    #[test]
    fn folder_cover_priority_order() {
        let folder = tiny_image(image::ImageFormat::Png, [10, 20, 30]);
        let cover_jpg = tiny_image(image::ImageFormat::Jpeg, [40, 50, 60]);
        let front = tiny_image(image::ImageFormat::Jpeg, [70, 80, 90]);
        let (dir, wav) = setup_cover_dir(
            "priority",
            &[
                ("folder.png", &folder),
                ("cover.jpg", &cover_jpg),
                ("front.jpg", &front),
            ],
        );
        let md = TrackMetadata::from_file(&wav);
        let cover = md.cover.expect("应命中 cover.jpg");
        assert_eq!(cover.bytes, cover_jpg, "cover.jpg 应优先于 folder/front");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 大小写不敏感：Cover.JPG 同样命中。
    #[test]
    fn folder_cover_case_insensitive() {
        let jpg = tiny_image(image::ImageFormat::Jpeg, [90, 90, 90]);
        let (dir, wav) = setup_cover_dir("case", &[("Cover.JPG", &jpg)]);
        let md = TrackMetadata::from_file(&wav);
        let cover = md.cover.expect("Cover.JPG 应命中（大小写不敏感）");
        assert_eq!(cover.bytes, jpg);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 目录下无约定图片 → 无封面（不回退、不报错）。
    #[test]
    fn folder_cover_none_when_absent() {
        let jpg = tiny_image(image::ImageFormat::Jpeg, [12, 34, 56]);
        let (dir, wav) = setup_cover_dir("absent", &[("photo.jpg", &jpg)]);
        let md = TrackMetadata::from_file(&wav);
        assert!(md.cover.is_none(), "非约定文件名不应命中");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 超过旧 1.2 MB 字节上限的合法文件仍完整读入，由解码层限制像素与分配。
    #[test]
    fn folder_cover_reads_above_former_byte_limit() {
        let img = image::RgbImage::from_pixel(650, 650, image::Rgb([10, 20, 30]));
        let mut buf = std::io::Cursor::new(Vec::new());
        img.write_to(&mut buf, image::ImageFormat::Bmp)
            .expect("应能编码大尺寸 BMP");
        let bytes = buf.into_inner();
        assert!(bytes.len() > 1_200_000, "测试样本应超过旧 1.2 MB 字节限制");
        let (dir, wav) = setup_cover_dir("large", &[("cover.bmp", &bytes)]);
        let md = TrackMetadata::from_file(&wav);
        let cover = md.cover.expect("大文件封面不应再按字节数拒绝");
        assert_eq!(cover.bytes.len(), bytes.len());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn metadata_without_cover_defers_folder_artwork() {
        let png = tiny_image(image::ImageFormat::Png, [20, 120, 200]);
        let (dir, wav) = setup_cover_dir("deferred_cover", &[("cover.png", &png)]);
        assert!(TrackMetadata::from_file_without_cover(&wav).cover.is_none());
        assert_eq!(
            TrackMetadata::from_file(&wav)
                .cover
                .map(|cover| cover.bytes),
            Some(png)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn folder_cover_rejects_file_over_32_mib() {
        let (dir, wav) = setup_cover_dir("oversize_cover", &[]);
        let cover = dir.join("cover.jpg");
        let file = std::fs::File::create(&cover).unwrap();
        file.set_len(32 * 1024 * 1024 + 1).unwrap();
        drop(file);
        assert!(TrackMetadata::from_file(&wav).cover.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 专辑目录名前或后带年份、图片名去掉空格时均能匹配。
    #[test]
    fn folder_cover_matches_album_directory_name() {
        let jpg = tiny_image(image::ImageFormat::Jpeg, [180, 60, 20]);
        let (root, _) = setup_cover_dir("album_names", &[]);
        for folder in ["(1993) Hammer Smashed Face", "Hammer Smashed Face (1993)"] {
            let dir = root.join(folder);
            std::fs::create_dir_all(&dir).unwrap();
            let wav = dir.join("track.wav");
            write_test_wav(&wav);
            std::fs::write(dir.join("hammersmashedface.jpg"), &jpg).unwrap();
            let md = TrackMetadata::from_file(&wav);
            let cover = md.cover.expect("专辑目录名应匹配去空格图片名");
            assert_eq!(cover.bytes, jpg);
        }
        let _ = std::fs::remove_dir_all(root);
    }

    /// 损坏的高优先级封面不得阻挡后续有效候选（含从固定名回退到专辑目录名）。
    #[test]
    fn folder_cover_skips_corrupt_candidate_and_falls_back() {
        let valid_png = tiny_image(image::ImageFormat::Png, [30, 180, 90]);
        let (dir, wav) = setup_cover_dir(
            "corrupt_fallback",
            &[
                ("cover.jpg", b"not-a-valid-image"),
                ("folder.png", &valid_png),
            ],
        );
        let md = TrackMetadata::from_file(&wav);
        let cover = md.cover.expect("损坏 cover.jpg 应回退到有效 folder.png");
        assert_eq!(cover.mime, "image/png");
        assert_eq!(cover.bytes, valid_png);
        let _ = std::fs::remove_dir_all(&dir);

        let valid_bmp = tiny_image(image::ImageFormat::Bmp, [15, 75, 200]);
        let (root, _) = setup_cover_dir("corrupt_album_fallback", &[]);
        let album_dir = root.join("(1993) Hammer Smashed Face");
        std::fs::create_dir_all(&album_dir).unwrap();
        let album_wav = album_dir.join("track.wav");
        write_test_wav(&album_wav);
        std::fs::write(album_dir.join("cover.jpg"), b"broken").unwrap();
        std::fs::write(album_dir.join("hammersmashedface.bmp"), &valid_bmp).unwrap();
        let md = TrackMetadata::from_file(&album_wav);
        let cover = md.cover.expect("损坏固定名应继续回退到有效专辑目录名封面");
        assert_eq!(cover.mime, "image/bmp");
        assert_eq!(cover.bytes, valid_bmp);
        let _ = std::fs::remove_dir_all(&root);
    }
    /// 封面墙专辑列表：去重键 = 专辑名 + 父目录。
    #[test]
    fn cover_album_list_dedupes_by_album_and_parent_dir() {
        let item = |path: &str, album: Option<&str>| crate::PlaylistItem {
            path: std::path::PathBuf::from(path),
            album: album.map(str::to_string),
            track_number: None,
            cue: None,
        };
        let items = vec![
            // 同专辑同目录：只留第一条为代表曲目。
            item("/m/a/01.flac", Some("Album A")),
            item("/m/a/02.flac", Some("Album A")),
            // 同名专辑不同目录：不误合并。
            item("/m/b/01.flac", Some("Album A")),
            // 无专辑：按注入的标签归并。
            item("/m/c/01.flac", None),
            item("/m/c/02.flac", None),
            // 同目录但无专辑标签：归入同一「无专辑」。
            item("/m/c/03.flac", None),
        ];
        let albums = cover_album_list(&items, "未知专辑");
        let names: Vec<&str> = albums.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, vec!["Album A", "Album A", "未知专辑"]);
        assert_eq!(albums[0].1, std::path::PathBuf::from("/m/a/01.flac"));
        assert_eq!(albums[1].1, std::path::PathBuf::from("/m/b/01.flac"));
        assert_eq!(albums[2].1, std::path::PathBuf::from("/m/c/01.flac"));
        // 空列表 → 空结果。
        assert!(cover_album_list(&[], "未知专辑").is_empty());
    }
    /// 属性弹窗扩展行：只列存在的标签，顺序固定；专辑艺术家 / 演奏者与艺人相同时
    /// 不单列；日期缺原文时用年份；碟数已知显示 `1/2`；空白标签视为不存在。
    #[test]
    fn extra_tag_rows_only_existing_in_fixed_order() {
        let md = TrackMetadata {
            artist: Some("甲".to_string()),
            album_artist: Some("甲".to_string()),
            track_number: Some(3),
            disc_number: Some(1),
            disc_total: Some(2),
            year: Some(1999),
            composer: Some("乙".to_string()),
            performer: Some("甲".to_string()),
            ..Default::default()
        };
        assert_eq!(
            md.extra_tag_rows(),
            vec![
                ("prop.date", "1999".to_string()),
                ("prop.disc", "1/2".to_string()),
                ("prop.track", "3".to_string()),
                ("prop.composer", "乙".to_string()),
            ]
        );
        let md = TrackMetadata {
            artist: Some("甲".to_string()),
            album_artist: Some("群星".to_string()),
            date: Some("2001-05-03".to_string()),
            disc_number: Some(2),
            ..Default::default()
        };
        assert_eq!(
            md.extra_tag_rows(),
            vec![
                ("prop.album_artist", "群星".to_string()),
                ("prop.date", "2001-05-03".to_string()),
                ("prop.disc", "2".to_string()),
            ]
        );
        assert!(TrackMetadata::default().extra_tag_rows().is_empty());
        let md = TrackMetadata {
            composer: Some("   ".to_string()),
            ..Default::default()
        };
        assert!(md.extra_tag_rows().is_empty(), "空白标签视为不存在");
    }
    /// 属性行分隔：半角冒号加一个空格，中英文标签同一格式。
    #[test]
    fn property_line_uses_half_width_colon_and_space() {
        assert_eq!(property_line("歌手", "甲"), "歌手: 甲");
        assert_eq!(property_line("Artist", "The Band"), "Artist: The Band");
        assert_eq!(property_line("时长", ""), "时长: ");
        assert_eq!(PROPERTY_SEPARATOR, ": ");
    }
    /// 属性弹窗的行：顺序固定（曲名 / 歌手 / 专辑 / 扩展标签 / 技术 / 时长 / 路径），
    /// 每行都是「标签: 值」；标签经 `label` 译出；无路径则没有路径行。
    #[test]
    fn property_rows_are_ordered_and_labelled() {
        let md = TrackMetadata {
            title: Some("曲".to_string()),
            artist: Some("甲".to_string()),
            album: Some("专辑".to_string()),
            year: Some(2001),
            duration: Some(232.4),
            codec: Some("FLAC".to_string()),
            channels: Some(2),
            ..Default::default()
        };
        let calls_label = |key: &str| format!("<{key}>");
        let rows = md.property_rows(Some(Path::new("/m/a.flac")), calls_label);
        let kinds: Vec<_> = rows.iter().map(|row| row.kind).collect();
        assert_eq!(
            kinds,
            vec![
                PropertyRowKind::Title,
                PropertyRowKind::Tag,
                PropertyRowKind::Tag,
                PropertyRowKind::Tag,
                PropertyRowKind::Tech,
                PropertyRowKind::Duration,
                PropertyRowKind::Path,
            ]
        );
        assert_eq!(rows[0].text, "曲");
        assert_eq!(rows[1].text, "<metadata.artist_label>: 甲");
        assert_eq!(rows[2].text, "<metadata.album_label>: 专辑");
        assert_eq!(rows[3].text, "<prop.date>: 2001", "扩展标签行夹在专辑之后");
        assert_eq!(
            rows[4].text,
            "<prop.codec>: FLAC · 未知 · 未知 · 未知 · <prop.channels>: 2"
        );
        assert_eq!(rows[5].text, "<prop.duration>: 3:52", "四舍五入到秒");
        assert_eq!(rows[6].text, "<prop.path>: /m/a.flac");
        // 缺失项走占位；无路径不输出路径行。
        let rows = TrackMetadata::default().property_rows(None, calls_label);
        assert_eq!(rows[0].text, "<metadata.unknown_title>");
        assert_eq!(
            rows[1].text,
            "<metadata.artist_label>: <metadata.unknown_artist>"
        );
        assert_eq!(rows.last().unwrap().kind, PropertyRowKind::Duration);
    }
    /// `property_rows` 请求的键与 [`PROPERTY_ROW_KEYS`] 完全一致：新增键必须进清单，
    /// 各产品才能用清单核对自己的语言表。
    #[test]
    fn property_rows_request_exactly_the_listed_keys() {
        let requested = std::cell::RefCell::new(std::collections::BTreeSet::new());
        let md = TrackMetadata {
            album_artist: Some("甲".to_string()),
            date: Some("2001".to_string()),
            disc_number: Some(1),
            track_number: Some(3),
            composer: Some("乙".to_string()),
            conductor: Some("丙".to_string()),
            performer: Some("丁".to_string()),
            ..Default::default()
        };
        let _ = md.property_rows(Some(Path::new("/m/a.flac")), |key| {
            requested.borrow_mut().insert(key.to_string());
            key.to_string()
        });
        let listed: std::collections::BTreeSet<String> = PROPERTY_ROW_KEYS
            .iter()
            .map(|key| key.to_string())
            .collect();
        assert_eq!(*requested.borrow(), listed);
    }
}
