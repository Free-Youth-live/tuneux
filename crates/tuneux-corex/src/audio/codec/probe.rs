//! # 音频文件探测（读技术参数与标签，不解码）
//!
//! 打开音频文件、探测容器格式、读取技术参数（采样率 / 通道 / 位深 / 编码名 /
//! 音轨 ID / 时长）与标签（标题 / 艺人 / 专辑艺术家 / 专辑 / 曲号 / 碟号 /
//! 日期 / 年份 / 作曲 / 指挥 / 演奏者 / 风格 / 歌词 / 封面）。
//! 与 [`super::decoder`] 的分工：本模块只"读"，不建立解码器、不产出样本。
//!
//! 供媒体层（tuneux-mediax）组装 `TrackMetadata` 使用；返回的 [`ProbeTags`]
//! 是核心自有结构，不泄露 symphonia 类型。

use std::path::Path;

use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::meta::{
    MetadataOptions, MetadataRevision, StandardTag, StandardVisualKey, Visual,
};

use super::decoder::{bits_per_sample_with_alac, codec_name_resolved, AudioParams};
use super::source::MediaSource;

/// 探测得到的原始标签（供媒体层组装 `TrackMetadata`，不泄露 symphonia 类型）。
#[derive(Debug, Default, Clone)]
pub struct ProbeTags {
    /// 曲目标题。
    pub title: Option<String>,
    /// 艺人（Artist 优先，缺失时退到 AlbumArtist）。
    pub artist: Option<String>,
    /// 风格（ID3 TCON / Vorbis GENRE 等标准标签）。
    pub genre: Option<String>,
    /// 专辑名。
    pub album: Option<String>,
    /// 曲目号（ID3 TRCK / Vorbis TRACKNUMBER，或 CUESHEET 索引）。
    pub track_number: Option<u32>,
    /// 专辑艺术家（ID3 TPE2 / Vorbis ALBUMARTIST）。与 `artist` 分开保留：
    /// 合辑里逐曲艺人不同，列 / 分组 / 属性弹窗需要专辑艺术家这一级。
    pub album_artist: Option<String>,
    /// 碟号与碟数（ID3 TPOS / Vorbis DISCNUMBER，`1/2` 拆成 1 与 2）。
    pub disc_number: Option<u32>,
    /// 碟数（同上，`/` 之后）。
    pub disc_total: Option<u32>,
    /// 发行 / 录制日期原文（ID3 TDRC / TYER / Vorbis DATE），如 `2001-05-03` 或 `2001`。
    pub date: Option<String>,
    /// 年份：有独立的年标签（ID3v2.3 TYER / Vorbis YEAR）时直接取，否则从 `date` 的首个四位数解析。
    pub year: Option<u16>,
    /// 作曲（ID3 TCOM / Vorbis COMPOSER）。
    pub composer: Option<String>,
    /// 指挥（ID3 TPE3 / Vorbis CONDUCTOR）。
    pub conductor: Option<String>,
    /// 演奏者（Vorbis PERFORMER；与逐曲艺人标签是两回事）。
    pub performer: Option<String>,
    /// 内嵌歌词（多个标签取第一个非空）。
    pub lyrics: Option<String>,
    /// 封面（原始字节 + MIME 类型）。
    pub cover: Option<(Vec<u8>, String)>,
}

/// 探测音频文件（桌面 Path API，签名与行为保持不变）：内部构造
/// `MediaSource::Path` 薄封装委托 [`probe_metadata_source`]——媒体层等
/// 存量调用方零改动、零退化。
///
/// 失败（文件打不开 / 无音频轨 / 格式不支持）返回 `None`。只读容器头与标签，
/// 不解码音频样本。
///
/// Opus / WavPack 由自建后端取技术参数，标签留空由媒体层兜底。桌面 FFmpeg
/// 长尾格式沿用 symphonia 探测；Android/iOS FFmpeg 后端另提供技术参数探测。
pub fn probe_metadata(path: &Path) -> Option<(AudioParams, ProbeTags)> {
    probe_metadata_source(&MediaSource::from_path(path))
}

/// 探测媒体源（媒体源版）：返回技术参数（含总时长，可能为 `None`）与原始标签。
///
/// 三态源（路径 / unix 描述符 / 内存流）走完全相同的探测链路；读取器经
/// `source.open_stream()` 取得，扩展名判定与编码名兜底走源的名义路径。
pub fn probe_metadata_source(source: &MediaSource) -> Option<(AudioParams, ProbeTags)> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    if let Some((params, tags)) = super::ffmpeg::probe_metadata(source) {
        return Some((params, tags));
    }
    // 注册表自建后端先提供技术参数；其余格式走下方 symphonia 全标签探测。
    if let Some(params) = super::decoder::probe_params_source(source) {
        return Some((params, ProbeTags::default()));
    }
    let mss = source.open_stream().ok()?;

    let mut hint = Hint::new();
    if let Some(ext) = source.extension() {
        hint.with_extension(ext);
    }

    let mut reader = symphonia::default::get_probe()
        .probe(
            &hint,
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .ok()?;

    let track = reader.default_track(TrackType::Audio)?;
    let track_id = track.id;
    let audio_params = track.codec_params.as_ref().and_then(|cp| cp.audio())?;

    // 时长：Track.duration（time_base tick 数）+ time_base 换算为秒。
    let duration_secs = track.duration.and_then(|dur| {
        track.time_base.map(|tb| {
            // Duration 的内部 u64 是私有的，用 .get() 取；
            // Timestamp 没有 From<u64>，转 i64：时长永远非负，位转换安全。
            let time =
                tb.calc_time_saturating(symphonia::core::units::Timestamp::from(dur.get() as i64));
            time.as_secs_f64()
        })
    });

    let params = AudioParams::new(
        audio_params.sample_rate,
        audio_params.channels.as_ref().map(|c| c.count() as u16),
        bits_per_sample_with_alac(audio_params),
        codec_name_resolved(audio_params.codec, source.name_path()),
        track_id,
        duration_secs,
    );

    // 标签：先把 Metadata 绑定到局部变量，避开"临时值 drop 后还在用"的借用问题。
    let metadata = reader.metadata();
    let mut tags = ProbeTags::default();
    if let Some(rev) = metadata.current() {
        fill_tags(&mut tags, rev);
        tags.cover = select_cover(&rev.media.visuals);
    }

    Some((params, tags))
}

/// 封面三级回退（FrontCover → BackCover → 任意）：每一级都要求 visual
/// 既有非空 data 又有 media_type——缺 MIME 的候选不再拦住整条回退链
/// （旧缺陷：先选出 visual 再取 media_type，Front 有数据无 MIME 时整链
/// 得 None，带 MIME 的 Back 不被尝试）。
fn select_cover(visuals: &[Visual]) -> Option<(Vec<u8>, String)> {
    let usable = |v: &Visual| {
        if v.data.is_empty() {
            return None;
        }
        v.media_type.as_ref().map(|m| (v.data.to_vec(), m.clone()))
    };
    visuals
        .iter()
        .find(|v| matches!(v.usage, Some(StandardVisualKey::FrontCover)))
        .and_then(usable)
        .or_else(|| {
            visuals
                .iter()
                .find(|v| matches!(v.usage, Some(StandardVisualKey::BackCover)))
                .and_then(usable)
        })
        .or_else(|| {
            visuals
                .iter()
                .find(|v| !v.data.is_empty() && v.media_type.is_some())
                .and_then(usable)
        })
}

/// 从 symphonia 的 `MetadataRevision` 填充标签字段。
fn fill_tags(tags: &mut ProbeTags, rev: &MetadataRevision) {
    for tag in &rev.media.tags {
        // 仅处理被识别的标准标签（has_std_tag）。
        if let Some(std) = &tag.std {
            match std {
                StandardTag::TrackTitle(name) => tags.title = Some((**name).clone()),
                StandardTag::Artist(name) => tags.artist = Some((**name).clone()),
                StandardTag::Genre(name) => tags.genre = Some((**name).clone()),
                StandardTag::AlbumArtist(name) => {
                    // 专辑艺术家单独保留（列 / 分组 / 属性弹窗要用）；
                    // 艺人缺失时仍退到专辑艺术家（既有行为不变）。
                    set_first(&mut tags.album_artist, name);
                    if tags.artist.is_none() {
                        tags.artist = Some((**name).clone());
                    }
                }
                StandardTag::Album(name) => tags.album = Some((**name).clone()),
                StandardTag::DiscNumber(n) => {
                    tags.disc_number = u32::try_from(*n).ok();
                    // 标准标签只带碟号；`1/2` 的总数从原文补齐。
                    if tags.disc_total.is_none() {
                        if let symphonia::core::meta::RawValue::String(text) = &tag.raw.value {
                            if let Some((_, total)) = text.split_once('/') {
                                tags.disc_total = parse_leading_u32(total);
                            }
                        }
                    }
                }
                StandardTag::DiscTotal(n) => tags.disc_total = u32::try_from(*n).ok(),
                StandardTag::Composer(name) => set_first(&mut tags.composer, name),
                StandardTag::Conductor(name) => set_first(&mut tags.conductor, name),
                StandardTag::Performer(name) => set_first(&mut tags.performer, name),
                // 日期：symphonia 把 ID3 TDRC / Vorbis DATE 归一为 RecordingDate，
                // APE 等走 ReleaseDate；两者同义，取先出现的非空值。
                StandardTag::RecordingDate(text) | StandardTag::ReleaseDate(text) => {
                    set_first(&mut tags.date, text)
                }
                StandardTag::RecordingYear(year) => tags.year = tags.year.or(Some(*year)),
                StandardTag::ReleaseYear(year) => tags.year = tags.year.or(Some(*year)),
                // symphonia 0.6 把"CD 曲目索引"叫 CdTrackIndex(u8)，
                // 不是 CdTrackNumber；与 TrackNumber(u64) 互补。
                StandardTag::CdTrackIndex(n) => tags.track_number = Some(*n as u32),
                StandardTag::TrackNumber(n) => tags.track_number = Some(*n as u32),
                // 内嵌歌词：symphonia 已把各容器写法归一为 Lyrics 变体，
                // 多个取第一个非空。
                StandardTag::Lyrics(text) if tags.lyrics.is_none() && !text.is_empty() => {
                    tags.lyrics = Some((**text).clone());
                }
                _ => {}
            }
        } else {
            // 兜底：未被识别为标准标签的原始 Tag，按 key 大小写不敏感匹配歌词与风格。
            let key = tag.raw.key.to_ascii_lowercase();
            if let symphonia::core::meta::RawValue::String(val) = &tag.raw.value {
                match key.as_str() {
                    "lyrics" | "unsyncedlyrics" if tags.lyrics.is_none() && !val.is_empty() => {
                        tags.lyrics = Some((**val).clone());
                    }
                    "genre" | "tcon" if tags.genre.is_none() && !val.is_empty() => {
                        tags.genre = Some((**val).clone());
                    }
                    // 扩展标签的原始键兜底：未被识别为标准标签的容器（或非主流写法）
                    // 也能读到。键名大小写不敏感（上方已归一）。
                    "albumartist" | "album artist" | "album_artist" => {
                        set_first(&mut tags.album_artist, val)
                    }
                    "discnumber" | "disc" => {
                        if tags.disc_number.is_none() {
                            tags.disc_number = parse_leading_u32(val);
                        }
                    }
                    "disctotal" => {
                        if tags.disc_total.is_none() {
                            tags.disc_total = parse_leading_u32(val);
                        }
                    }
                    "date" | "originaldate" => set_first(&mut tags.date, val),
                    "year" => {
                        if tags.year.is_none() {
                            tags.year = parse_leading_u32(val).and_then(|y| u16::try_from(y).ok());
                        }
                    }
                    "composer" => set_first(&mut tags.composer, val),
                    "conductor" => set_first(&mut tags.conductor, val),
                    "performer" => set_first(&mut tags.performer, val),
                    _ => {}
                }
            }
        }
    }
    // 没有独立年标签时，从日期原文里解析：取第一段数字的前四位，
    // 落在 1000–9999（含边界）才算年份（`0000` 一类脏值留给上层按「未知」处理）。
    if tags.year.is_none() {
        tags.year = tags.date.as_deref().and_then(year_from_date);
    }
}

/// 首个非空值优先：同名字段出现多次时保留第一个。
fn set_first(slot: &mut Option<String>, value: &std::sync::Arc<String>) {
    if slot.is_none() && !value.is_empty() {
        *slot = Some((**value).clone());
    }
}

/// 取字符串开头的十进制数字（`1/2` → 1）；开头不是数字返回 None。
fn parse_leading_u32(value: &str) -> Option<u32> {
    let digits: String = value.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// 从日期原文里解析年份：逐段看数字串，取每段前四位，落在 1000–9999（含 9999）即采用。
/// 兼容 `2001-05-03`、`2001/05/03`、`20010503`、`May 2001`；`0000`、`999`、无数字返回 None。
fn year_from_date(date: &str) -> Option<u16> {
    let mut run = String::new();
    for ch in date.chars().chain(std::iter::once(' ')) {
        if ch.is_ascii_digit() {
            if run.len() < 4 {
                run.push(ch);
            }
        } else if !run.is_empty() {
            if let Ok(year) = run.parse::<u16>() {
                if (1000..=9999).contains(&year) {
                    return Some(year);
                }
            }
            run.clear();
        }
    }
    None
}

#[cfg(test)]
mod tests {
    //! 封面三级回退选择的单元测试（直接构造 symphonia Visual，
    //! 不依赖真实媒体文件）。
    use super::*;

    /// 构造一个测试用 Visual。
    fn visual(data: &[u8], media_type: Option<&str>, usage: Option<StandardVisualKey>) -> Visual {
        Visual {
            media_type: media_type.map(str::to_string),
            dimensions: None,
            color_mode: None,
            usage,
            tags: Vec::new(),
            data: data.into(),
        }
    }

    /// 主缺陷回归：FrontCover 有数据但缺 MIME，BackCover 有数据带 MIME——
    /// 旧实现先选 visual 再取 media_type，整链得 None；修复后回退选中
    /// BackCover。
    #[test]
    fn cover_fallback_skips_front_without_mime() {
        let visuals = vec![
            visual(&[1, 2, 3], None, Some(StandardVisualKey::FrontCover)),
            visual(
                &[4, 5, 6],
                Some("image/jpeg"),
                Some(StandardVisualKey::BackCover),
            ),
        ];
        let cover = select_cover(&visuals).expect("应回退选中 BackCover");
        assert_eq!(cover.0, vec![4, 5, 6]);
        assert_eq!(cover.1, "image/jpeg");
    }

    /// Front 有数据带 MIME：优先 Front，不回退。
    #[test]
    fn cover_prefers_front_with_mime() {
        let visuals = vec![
            visual(&[1], Some("image/png"), Some(StandardVisualKey::FrontCover)),
            visual(&[2], Some("image/jpeg"), Some(StandardVisualKey::BackCover)),
        ];
        let cover = select_cover(&visuals).expect("应选中 FrontCover");
        assert_eq!(cover.0, vec![1]);
        assert_eq!(cover.1, "image/png");
    }

    /// Front 缺 MIME、Back 空数据带 MIME、第三个无用途但有数据带 MIME：
    /// 回退链逐级下探，最终落到任意级。
    #[test]
    fn cover_fallback_reaches_any_tier() {
        let visuals = vec![
            visual(&[1], None, Some(StandardVisualKey::FrontCover)),
            visual(&[], Some("image/jpeg"), Some(StandardVisualKey::BackCover)),
            visual(&[9], Some("image/png"), None),
        ];
        let cover = select_cover(&visuals).expect("应落到任意级");
        assert_eq!(cover.0, vec![9]);
        assert_eq!(cover.1, "image/png");
    }

    /// 全部候选都缺 MIME：None。
    #[test]
    fn cover_none_when_all_missing_mime() {
        let visuals = vec![
            visual(&[1], None, Some(StandardVisualKey::FrontCover)),
            visual(&[2], None, None),
        ];
        assert!(select_cover(&visuals).is_none());
    }

    #[test]
    fn genre_reads_standard_and_raw_tags() {
        use symphonia::core::meta::{MetadataBuilder, MetadataInfo, Tag, METADATA_ID_NULL};

        let mut builder = MetadataBuilder::new(MetadataInfo {
            metadata: METADATA_ID_NULL,
            short_name: "test",
            long_name: "test",
        });
        builder
            .add_tag(Tag::new_from_parts(
                "TCON",
                "Rock",
                Some(StandardTag::Genre(String::from("Rock").into())),
            ))
            .add_tag(Tag::new_from_parts("genre", "Jazz", None));
        let revision = builder.build();
        let mut tags = ProbeTags::default();
        fill_tags(&mut tags, &revision);
        assert_eq!(tags.genre.as_deref(), Some("Rock"));

        let mut raw_only = ProbeTags::default();
        let mut builder = MetadataBuilder::new(MetadataInfo {
            metadata: METADATA_ID_NULL,
            short_name: "test",
            long_name: "test",
        });
        builder.add_tag(Tag::new_from_parts("genre", "Jazz", None));
        let revision = builder.build();
        fill_tags(&mut raw_only, &revision);
        assert_eq!(raw_only.genre.as_deref(), Some("Jazz"));
    }
    /// 构造只含给定（键, 值, 标准标签）三元组的元数据修订。
    fn revision_of(tags: &[(&str, &str, Option<StandardTag>)]) -> MetadataRevision {
        use symphonia::core::meta::{MetadataBuilder, MetadataInfo, Tag, METADATA_ID_NULL};
        let mut builder = MetadataBuilder::new(MetadataInfo {
            metadata: METADATA_ID_NULL,
            short_name: "test",
            long_name: "test",
        });
        for (key, value, std) in tags {
            builder.add_tag(Tag::new_from_parts(
                key.to_string(),
                (*value).to_string(),
                std.clone(),
            ));
        }
        builder.build()
    }

    /// 扩展标签进 ProbeTags：专辑艺术家、碟号 / 碟数、日期、作曲、指挥、演奏者；
    /// 艺人缺失时仍回退到专辑艺术家（既有行为不变）。
    #[test]
    fn extended_tags_are_kept() {
        let owned = |v: &str| String::from(v).into();
        let rev = revision_of(&[
            (
                "TPE2",
                "群星",
                Some(StandardTag::AlbumArtist(owned("群星"))),
            ),
            ("TPOS", "1/2", Some(StandardTag::DiscNumber(1))),
            (
                "TDRC",
                "2001-05-03",
                Some(StandardTag::RecordingDate(owned("2001-05-03"))),
            ),
            ("TCOM", "Bach", Some(StandardTag::Composer(owned("Bach")))),
            (
                "TPE3",
                "Klemperer",
                Some(StandardTag::Conductor(owned("Klemperer"))),
            ),
            // TPE1 是真正的艺人：晚于 TPE2 出现，要能覆盖掉先前的回退值。
            (
                "TPE1",
                "Glenn Gould",
                Some(StandardTag::Artist(owned("Glenn Gould"))),
            ),
            (
                "performer",
                "Someone",
                Some(StandardTag::Performer(owned("Someone"))),
            ),
        ]);
        let mut tags = ProbeTags::default();
        fill_tags(&mut tags, &rev);
        assert_eq!(tags.album_artist.as_deref(), Some("群星"));
        assert_eq!(
            tags.artist.as_deref(),
            Some("Glenn Gould"),
            "有艺人时艺人不被专辑艺术家顶替"
        );
        assert_eq!(tags.disc_number, Some(1));
        assert_eq!(tags.disc_total, Some(2), "`1/2` 的总数从原文补齐");
        assert_eq!(tags.date.as_deref(), Some("2001-05-03"));
        assert_eq!(tags.year, Some(2001), "无独立年标签时从日期解析");
        assert_eq!(tags.composer.as_deref(), Some("Bach"));
        assert_eq!(tags.conductor.as_deref(), Some("Klemperer"));
        assert_eq!(tags.performer.as_deref(), Some("Someone"));

        // 只有专辑艺术家：艺人回退到它。
        let rev = revision_of(&[(
            "TPE2",
            "群星",
            Some(StandardTag::AlbumArtist(owned("群星"))),
        )]);
        let mut tags = ProbeTags::default();
        fill_tags(&mut tags, &rev);
        assert_eq!(tags.artist.as_deref(), Some("群星"));
        assert_eq!(tags.album_artist.as_deref(), Some("群星"));
    }

    /// 独立年标签优先；`0000` 一类脏值不成年份。
    #[test]
    fn year_prefers_own_tag_and_rejects_dirty_values() {
        let rev = revision_of(&[
            ("TYER", "1999", Some(StandardTag::RecordingYear(1999))),
            (
                "TDRC",
                "0000-00-00",
                Some(StandardTag::RecordingDate(
                    String::from("0000-00-00").into(),
                )),
            ),
        ]);
        let mut tags = ProbeTags::default();
        fill_tags(&mut tags, &rev);
        assert_eq!(tags.year, Some(1999));
        assert_eq!(tags.date.as_deref(), Some("0000-00-00"), "日期原文如实保留");

        let rev = revision_of(&[(
            "TDRC",
            "0000",
            Some(StandardTag::RecordingDate(String::from("0000").into())),
        )]);
        let mut tags = ProbeTags::default();
        fill_tags(&mut tags, &rev);
        assert_eq!(tags.year, None, "`0000` 不是年份");
    }

    /// 日期解析年份：`2001-05-03` / `2001/05/03` / `20010503` / `May 2001` 都得 2001。
    #[test]
    fn year_from_date_handles_common_formats() {
        for text in ["2001-05-03", "2001/05/03", "20010503", "May 2001", "  2001"] {
            assert_eq!(year_from_date(text), Some(2001), "{text:?}");
        }
        assert_eq!(year_from_date("2001-05-03"), Some(2001));
        assert_eq!(year_from_date("05-03-2001"), Some(2001));
        assert_eq!(year_from_date(""), None);
        assert_eq!(year_from_date("unknown"), None);
        assert_eq!(year_from_date("999"), None);
        assert_eq!(
            year_from_date("9999"),
            Some(9999),
            "9999 在范围内，如实采用"
        );
    }

    /// 原始键兜底：未被识别为标准标签的 albumartist / discnumber / date / composer 等也能读到。
    #[test]
    fn raw_keys_fill_extended_tags() {
        let rev = revision_of(&[
            ("ALBUMARTIST", "甲", None),
            ("DISCNUMBER", "2/3", None),
            ("DATE", "2012", None),
            ("COMPOSER", "乙", None),
        ]);
        let mut tags = ProbeTags::default();
        fill_tags(&mut tags, &rev);
        assert_eq!(tags.album_artist.as_deref(), Some("甲"));
        assert_eq!(tags.disc_number, Some(2));
        assert_eq!(tags.date.as_deref(), Some("2012"));
        assert_eq!(tags.year, Some(2012));
        assert_eq!(tags.composer.as_deref(), Some("乙"));
        assert_eq!(tags.disc_total, None, "原始键的总碟数走 DISCTOTAL");
    }
}
