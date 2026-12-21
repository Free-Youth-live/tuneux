//! # 内核 FFI 层（移动端桥）
//!
//! 移动端原生壳（Android=Kotlin/Compose，iOS=SwiftUI，鸿蒙=ArkUI）经本 crate
//! 调用 Rust 内核（corex / mediax / pinx）。Android 使用 UniFFI，iOS 沿用
//! 同一绑定面；鸿蒙经 `ohos` 模块的 Node-API/C ABI 薄壳复用同一引擎。
//!
//! ## 边界三形态
//!
//! 1. **命令**（壳 → 内核）：[`FfiEngine::send`]，类型化 [`EngineCommand`]，
//!    与桌面 `AudioCmd` 同语义薄封装，入引擎既有队列，不阻塞壳线程；
//! 2. **状态快照**（壳按帧拉取）：[`FfiEngine::snapshot`]，逐帧数据批量一次
//!    取回，音频线程永不跨边界；
//! 3. **事件**（内核 → 壳）：类型化 [`EngineEvent`]。壳可二选一：
//!    - 推送：[`FfiEngine::set_listener`] 注册常驻监听器，事件泵线程
//!      （50ms 轮询引擎事件通道）回调 [`EngineListener::on_event`]；
//!    - 拉取：[`FfiEngine::poll_event`] 自行轮询（无监听器的轻量壳 /
//!      测试用）。两条路径消费同一事件通道，同时只有一条应处于活动状态。
//!
//! 引擎生命周期由壳持有 [`FfiEngine`] 句柄决定（Android：前台 Service 持有，
//! Activity 重建不影响播放）。手写 unsafe 集中在 Android 初始化、Unix 描述符
//! 所有权转换与 OHOS C ABI 边界，其余代码保持安全 Rust（见 Cargo.toml 注记）。

uniffi::setup_scaffolding!();

#[cfg(target_os = "android")]
mod android;
#[cfg(any(target_os = "android", target_os = "ios"))]
mod native_ffmpeg;
#[cfg(target_env = "ohos")]
mod ohos;

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use tuneux_corex::spectrum::N_BANDS;
use tuneux_corex::{AudioCmd, Engine, PreloadTarget};

/// FFI 面版本（接口不兼容变更时 +1；原生壳加载后先核对此值）。
/// 版本号变更遵循发布规则，不得随代码改动自行递增。
///
/// 2 = 正式引擎面（类型化命令 / 真实快照 / 类型化事件）；1 = 冒烟面。
pub const FFI_ABI: u32 = 2;

/// 事件泵轮询间隔：引擎事件均为低频（曲目结束 / 失败 / 无缝切曲），
/// 50ms 上限延迟对「切下一曲」无感；不占用音频线程。
const EVENT_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// 内核版本串。
#[uniffi::export]
pub fn ffi_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

/// FFI 面 ABI 版本。
#[uniffi::export]
pub fn ffi_abi() -> u32 {
    FFI_ABI
}

/// 内核频谱段数（证明 corex 已链入本动态库）。
#[uniffi::export]
pub fn kernel_bands() -> u32 {
    N_BANDS as u32
}

/// 内核可播音源扩展名（不含 CUE 等播放列表容器）。
#[uniffi::export]
pub fn known_audio_exts() -> Vec<String> {
    tuneux_corex::KNOWN_AUDIO_EXTS
        .iter()
        .map(|ext| (*ext).to_string())
        .collect()
}

/// FFI 层错误。
#[derive(Debug, uniffi::Error)]
pub enum FfiError {
    /// 引擎启动失败（无可用输出设备 / 音频线程创建失败等）。
    EngineStart {
        /// 内核返回的原始错误描述。
        reason: String,
    },
    /// 解码失败（打开 / 读取后端错误）。
    DecodeFailed {
        /// 内核返回的原始错误描述。
        reason: String,
    },
}

impl fmt::Display for FfiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EngineStart { reason } => write!(f, "引擎启动失败：{reason}"),
            Self::DecodeFailed { reason } => write!(f, "解码失败：{reason}"),
        }
    }
}

impl std::error::Error for FfiError {}

/// 预载目标（Gapless）：整文件或 [start_secs, end_secs) 区间，
/// 与 corex `PreloadTarget` 同语义。
#[derive(uniffi::Record)]
pub struct PreloadSpec {
    /// 音频文件路径（Android 为 content URI 映射后的可读路径；fd 源随
    /// sourcex 批次扩展）。
    pub path: String,
    /// 区间起点（秒；None = 从文件头）。
    pub start_secs: Option<f64>,
    /// 区间终点（秒；None = 到文件末尾）。
    pub end_secs: Option<f64>,
}

/// 播放命令（壳 → 内核），与桌面 `AudioCmd` 同语义。
#[derive(uniffi::Enum)]
pub enum EngineCommand {
    /// 加载并播放指定文件。
    Play {
        /// 文件路径。
        path: String,
    },
    /// 播放一个已打开的文件描述符（Android SAF）。
    ///
    /// 所有权：fd 经 detachFd / dup 后交入本层，由内核侧持有与关闭；
    /// 原生壳不得再使用该 fd。`hint` 为名义文件名（供格式判定）。
    PlayFd {
        /// 文件描述符（所有权随之转移）。
        fd: i32,
        /// 名义文件名（含扩展名）。
        hint: String,
    },
    /// 播放一个已打开的文件描述符并在加载完成后 seek 到 `secs`
    /// （SAF 断点续播）。所有权口径同 `PlayFd`。
    PlayResumeFd {
        /// 文件描述符（所有权随之转移）。
        fd: i32,
        /// 名义文件名（含扩展名）。
        hint: String,
        /// 续播位置（秒）。
        secs: f64,
    },
    /// 播放一个已打开文件描述符的 [start_secs, end_secs) 区间（CUE 分轨）。
    PlayRangeFd {
        /// 文件描述符（所有权随之转移）。
        fd: i32,
        /// 名义文件名（含扩展名）。
        hint: String,
        /// 区间起点（秒）。
        start_secs: f64,
        /// 区间终点（秒）；None = 文件末尾。
        end_secs: Option<f64>,
    },
    /// 加载并播放，加载完成后自动 seek 到 `secs`（断点续播，避免
    /// Play+Seek 竞态）。
    PlayResume {
        /// 文件路径。
        path: String,
        /// 续播位置（秒）。
        secs: f64,
    },
    /// 只播放 [start_secs, end_secs) 区间（CUE 分轨 / 光盘镜像单曲目）。
    PlayRange {
        /// 文件路径。
        path: String,
        /// 区间起点（秒）。
        start_secs: f64,
        /// 区间终点（秒）；None = 播到文件末尾。
        end_secs: Option<f64>,
    },
    /// 暂停。
    Pause,
    /// 恢复播放。
    Resume,
    /// 停止并清空。
    Stop,
    /// Seek 到指定秒数。
    Seek {
        /// 目标位置（秒）。
        secs: f64,
    },
    /// 设置音量（0.0–1.0；非有限值内核拒绝）。
    SetVolume {
        /// 音量。
        volume: f32,
    },
    /// ReplayGain 开关（默认关；开启后按测量增益归一响度）。
    SetReplayGainEnabled {
        /// 是否启用。
        enabled: bool,
    },
    /// 设置播放介质风格（磁带 / 黑胶 / 关闭）。
    SetMedium {
        /// 介质名（与 corex `PlaybackMedium::as_str` 同口径，
        /// 如 "none" / "tape_classic" / "vinyl_standard"；旧短名 tape/vinyl 兼容）。
        name: String,
    },
    /// 预载下一曲（Gapless）；None = 取消预载。
    PreloadNext {
        /// 预载目标。
        target: Option<PreloadSpec>,
    },
}

impl From<EngineCommand> for AudioCmd {
    fn from(cmd: EngineCommand) -> Self {
        match cmd {
            EngineCommand::Play { path } => Self::Play(path.into()),
            EngineCommand::PlayFd { fd, hint } => {
                #[cfg(unix)]
                {
                    use std::os::fd::{FromRawFd, OwnedFd};
                    // SAFETY：调用方以 detachFd/dup 把该 fd 的所有权移交本层，
                    // 此后仅内核侧持有与关闭；from_raw_fd 的所有权契约由
                    // MediaSource 的 Fd 语义（dup 重开、不触碰原生侧原 fd）
                    // 继续保证。这是 crate 手写零 unsafe 的登记例外点之一。
                    let owned = unsafe { OwnedFd::from_raw_fd(fd) };
                    Self::PlaySource(tuneux_corex::MediaSource::from_fd(owned, hint))
                }
                #[cfg(not(unix))]
                {
                    // 非 unix 无 fd 音源概念：fd 变体只供 Android 使用，
                    // 其它平台按 hint 路径兜底（保持枚举全平台可编译）。
                    let _ = fd;
                    Self::Play(hint.into())
                }
            }
            EngineCommand::PlayResumeFd { fd, hint, secs } => {
                #[cfg(unix)]
                {
                    use std::os::fd::{FromRawFd, OwnedFd};
                    // SAFETY：同 PlayFd——所有权由调用方 detachFd/dup 移交本层。
                    let owned = unsafe { OwnedFd::from_raw_fd(fd) };
                    Self::PlayResumeSource {
                        source: tuneux_corex::MediaSource::from_fd(owned, hint),
                        secs,
                    }
                }
                #[cfg(not(unix))]
                {
                    let _ = fd;
                    Self::PlayResume {
                        path: hint.into(),
                        secs,
                    }
                }
            }
            EngineCommand::PlayRangeFd {
                fd,
                hint,
                start_secs,
                end_secs,
            } => {
                #[cfg(unix)]
                {
                    use std::os::fd::{FromRawFd, OwnedFd};
                    // SAFETY：同 PlayFd——所有权由调用方 detachFd/dup 移交本层。
                    let owned = unsafe { OwnedFd::from_raw_fd(fd) };
                    Self::PlayRangeSource {
                        source: tuneux_corex::MediaSource::from_fd(owned, hint),
                        start_secs,
                        end_secs,
                    }
                }
                #[cfg(not(unix))]
                {
                    let _ = fd;
                    Self::PlayRange {
                        path: hint.into(),
                        start_secs,
                        end_secs,
                    }
                }
            }
            EngineCommand::PlayResume { path, secs } => Self::PlayResume {
                path: path.into(),
                secs,
            },
            EngineCommand::PlayRange {
                path,
                start_secs,
                end_secs,
            } => Self::PlayRange {
                path: path.into(),
                start_secs,
                end_secs,
            },
            EngineCommand::Pause => Self::Pause,
            EngineCommand::Resume => Self::Resume,
            EngineCommand::Stop => Self::Stop,
            EngineCommand::Seek { secs } => Self::Seek(secs),
            EngineCommand::SetVolume { volume } => Self::SetVolume(volume),
            EngineCommand::SetReplayGainEnabled { .. } | EngineCommand::SetMedium { .. } => {
                // 防御性占位：FfiEngine::send 在转换前已拦截这两个变体
                //（它们走 Engine 直接方法而非 AudioCmd 队列），不会到此处。
                Self::PreloadNext(None)
            }
            EngineCommand::PreloadNext { target } => {
                Self::PreloadNext(target.map(|t| PreloadTarget {
                    path: t.path.into(),
                    start_secs: t.start_secs,
                    end_secs: t.end_secs,
                }))
            }
        }
    }
}

/// 播放状态快照：UI 按帧节流拉取的全部逐帧数据，一次跨界。
#[derive(uniffi::Record)]
pub struct PlaybackSnapshot {
    /// 播放位置（秒；区间播放时仍为源文件绝对时间轴，原始值无平滑，UI 自行换算与外推）。
    pub position_s: f64,
    /// 曲目时长（秒；0.0 = 未知）。
    pub duration_s: f64,
    /// 是否正在播放。
    pub playing: bool,
    /// 是否已停在末尾（末尾态下 Resume 无意义，应重新起播）。
    pub at_eof: bool,
    /// 是否原生采样率直通（无重采样；DSP 仍生效，非 bit-perfect）。
    pub bitstream: bool,
    /// 音量（0.0–1.0）。
    pub volume: f32,
    /// 左声道电平（0–1）。
    pub level_left: f32,
    /// 右声道电平（0–1）。
    pub level_right: f32,
    /// 左声道 300ms 滑窗 RMS（DSP 后、音量前）。
    pub rms_left: f32,
    /// 右声道 300ms 滑窗 RMS（DSP 后、音量前）。
    pub rms_right: f32,
    /// 300ms 滑窗立体声相关系数（-1.0–1.0；静音为 0.0）。
    pub correlation: f32,
    /// 左声道当前曲目累计满幅样本数。
    pub clip_left: u64,
    /// 右声道当前曲目累计满幅样本数。
    pub clip_right: u64,
    /// 左声道频谱段值（N_BANDS 段，0–1）。
    pub spectrum_left: Vec<f32>,
    /// 右声道频谱段值（N_BANDS 段，0–1）。
    pub spectrum_right: Vec<f32>,
    /// 左声道实时时域波形（WAVEFORM_LEN 点，音量之前的 f32 PCM）。
    pub waveform_left: Vec<f32>,
    /// 右声道实时时域波形（WAVEFORM_LEN 点，音量之前的 f32 PCM）。
    pub waveform_right: Vec<f32>,
    /// 源采样率 Hz（后端 open 实测；未知为 None）。
    pub src_sample_rate: Option<u32>,
    /// 源声道数。
    pub src_channels: Option<u16>,
    /// 源位深（如 16/24/32）。
    pub src_bits: Option<u32>,
    /// 源编码名（如 "FLAC"）；无有效源为 None。
    pub src_codec: Option<String>,
}

/// 解码一致性指纹：同一文件在桌面与安卓目标各解码一次，
/// 比较 `hash` / `samples` 是否完全一致——纯 Rust 解码链平台无关，
/// 理应逐字节一致；不一致即说明抽象或后端引入了失真。
#[derive(uniffi::Record)]
pub struct DecodeFingerprint {
    /// 全量 PCM 样本的 FNV-1a（逐 f32 位型）十六进制指纹。
    pub hash: String,
    /// 解码产出的样本总数。
    pub samples: u64,
    /// 源采样率 Hz（探测值）。
    pub sample_rate: Option<u32>,
    /// 源声道数（探测值）。
    pub channels: Option<u16>,
    /// 时长（秒；探测值，未知为 None）。
    pub duration_s: Option<f64>,
}

/// 把指定文件完整解码为 PCM 并计算一致性指纹（双端对拍入口）。
///
/// 走 corex 生产解码链（MediaSource → open_backend_source → 后端），
/// 不经引擎/输出，故可在无声卡环境（CI / 模拟器）离线执行。
#[uniffi::export]
pub fn decode_fingerprint(path: String) -> Result<DecodeFingerprint, FfiError> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    native_ffmpeg::install();
    let source = tuneux_corex::MediaSource::from_path(std::path::Path::new(&path));
    let mut backend =
        tuneux_corex::open_backend_source(&source).map_err(|e| FfiError::DecodeFailed {
            reason: e.to_string(),
        })?;
    let meta = tuneux_corex::probe_metadata_source(&source)
        .map(|(meta, _)| meta)
        .unwrap_or_else(|| backend.params().clone());

    // FNV-1a（64 位）逐样本位型累计：纯整数运算，跨平台/跨构建确定性。
    const FNV_OFFSET: u64 = 0xcbf29ce484222325;
    const FNV_PRIME: u64 = 0x100000001b3;
    let mut hash = FNV_OFFSET;
    let mut samples: u64 = 0;
    loop {
        match backend.decode_next() {
            Ok(Some(chunk)) => {
                for s in &chunk {
                    let bits = s.to_bits();
                    for byte in bits.to_le_bytes() {
                        hash = (hash ^ u64::from(byte)).wrapping_mul(FNV_PRIME);
                    }
                    samples += 1;
                }
            }
            Ok(None) => break,
            Err(e) => {
                return Err(FfiError::DecodeFailed {
                    reason: e.to_string(),
                });
            }
        }
    }
    Ok(DecodeFingerprint {
        hash: format!("{hash:016x}"),
        samples,
        sample_rate: meta.sample_rate,
        channels: meta.channels,
        duration_s: meta.duration,
    })
}

/// 曲目元数据（媒体库页展示用；缺省字段为 None）。
#[derive(uniffi::Record)]
pub struct TrackMetadata {
    /// 曲目标题。
    pub title: Option<String>,
    /// 艺人。
    pub artist: Option<String>,
    /// 专辑名。
    pub album: Option<String>,
    /// 曲目号。
    pub track_number: Option<u32>,
    /// 时长（秒）。
    pub duration_s: Option<f64>,
    /// 采样率 Hz。
    pub sample_rate: Option<u32>,
    /// 声道数。
    pub channels: Option<u16>,
    /// 位深。
    pub bits_per_sample: Option<u32>,
    /// 编码名。
    pub codec_name: Option<String>,
}

fn metadata_from_probe(
    params: tuneux_corex::AudioParams,
    tags: tuneux_corex::ProbeTags,
) -> TrackMetadata {
    TrackMetadata {
        title: tags.title,
        artist: tags.artist,
        album: tags.album,
        track_number: tags.track_number,
        duration_s: params.duration,
        sample_rate: params.sample_rate,
        channels: params.channels,
        bits_per_sample: params.bits_per_sample,
        codec_name: Some(params.codec_name),
    }
}

/// 探测一个文件路径的元数据（不解码音频样本，只读容器头与标签）。
#[uniffi::export]
pub fn probe_track(path: String) -> Option<TrackMetadata> {
    tuneux_corex::probe_metadata(std::path::Path::new(&path))
        .map(|(params, tags)| metadata_from_probe(params, tags))
}

/// 探测一个已打开文件描述符的元数据（Android SAF；所有权口径同 PlayFd）。
#[uniffi::export]
pub fn probe_track_fd(fd: i32, hint: String) -> Option<TrackMetadata> {
    if fd < 0 {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::fd::{FromRawFd, OwnedFd};
        // SAFETY：同 PlayFd——所有权由调用方 detachFd/dup 移交本层。
        let owned = unsafe { OwnedFd::from_raw_fd(fd) };
        let source = tuneux_corex::MediaSource::from_fd(owned, hint);
        tuneux_corex::probe_metadata_source(&source)
            .map(|(params, tags)| metadata_from_probe(params, tags))
    }
    #[cfg(not(unix))]
    {
        let _ = fd;
        probe_track(hint)
    }
}

/// 封面数据（原始字节 + MIME，供原生壳解码为位图）。
#[derive(uniffi::Record)]
pub struct CoverData {
    /// 图片字节（JPEG/PNG 等原始格式）。
    pub bytes: Vec<u8>,
    /// MIME 类型（如 "image/jpeg"）。
    pub mime: String,
}

/// 探测一个文件路径的封面（不解码音频样本）。
#[uniffi::export]
pub fn probe_cover(path: String) -> Option<CoverData> {
    let (_, tags) = tuneux_corex::probe_metadata(std::path::Path::new(&path))?;
    tags.cover.map(|(bytes, mime)| CoverData { bytes, mime })
}

/// 探测一个已打开文件描述符的封面（Android SAF；所有权口径同 PlayFd）。
#[uniffi::export]
pub fn probe_cover_fd(fd: i32, hint: String) -> Option<CoverData> {
    if fd < 0 {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::fd::{FromRawFd, OwnedFd};
        // SAFETY：同 PlayFd——所有权由调用方 detachFd/dup 移交本层。
        let owned = unsafe { OwnedFd::from_raw_fd(fd) };
        let source = tuneux_corex::MediaSource::from_fd(owned, hint);
        let (_, tags) = tuneux_corex::probe_metadata_source(&source)?;
        tags.cover.map(|(bytes, mime)| CoverData { bytes, mime })
    }
    #[cfg(not(unix))]
    {
        let _ = fd;
        probe_cover(hint)
    }
}

/// 探测一个文件路径的歌词：有效外挂 .lrc 优先，内嵌歌词兜底。
/// 文本读取与桌面共用编码检测，避免 Android 单独按严格 UTF-8 丢失中文歌词。
#[uniffi::export]
pub fn probe_lyrics(path: String) -> Option<String> {
    let p = std::path::Path::new(&path);
    let external = tuneux_mediax::lyrics::Lyrics::load_text_from_file(&p.with_extension("lrc"));
    if let Some(text) = external {
        if !tuneux_mediax::lyrics::Lyrics::parse(&text).is_empty() {
            return Some(text);
        }
    }
    if let Some((_, tags)) = tuneux_corex::probe_metadata(p) {
        if let Some(text) = tags.lyrics {
            return Some(text);
        }
    }
    None
}

/// 探测一个已打开文件描述符的内嵌歌词；外挂歌词由原生壳按目录关系补充。
#[uniffi::export]
pub fn probe_lyrics_fd(fd: i32, hint: String) -> Option<String> {
    if fd < 0 {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::fd::{FromRawFd, OwnedFd};
        // SAFETY：同 PlayFd——所有权由调用方 detachFd/dup 移交本层。
        let owned = unsafe { OwnedFd::from_raw_fd(fd) };
        let source = tuneux_corex::MediaSource::from_fd(owned, hint);
        let (_, tags) = tuneux_corex::probe_metadata_source(&source)?;
        tags.lyrics
    }
    #[cfg(not(unix))]
    {
        let _ = fd;
        probe_lyrics(hint)
    }
}

/// CUE 分轨条目。
#[derive(uniffi::Record)]
pub struct CueTrackData {
    /// 曲目标题。
    pub title: String,
    /// 表演者（可空）。
    pub performer: Option<String>,
    /// 起点（秒）。
    pub start_secs: f64,
    /// 终点（秒；None = 文件末尾）。
    pub end_secs: Option<f64>,
}

/// CUE 解析结果（专辑信息 + 分轨列表 + FILE 引用）。
#[derive(uniffi::Record)]
pub struct CueSheetData {
    /// 专辑标题。
    pub album_title: Option<String>,
    /// 专辑表演者。
    pub album_performer: Option<String>,
    /// FILE 引用的音频文件名（相对 .cue 所在目录）。
    pub audio_file: Option<String>,
    /// 分轨列表。
    pub tracks: Vec<CueTrackData>,
}

fn cue_sheet_data(sheet: tuneux_mediax::CueSheet) -> CueSheetData {
    CueSheetData {
        album_title: sheet.album_title,
        album_performer: sheet.album_performer,
        audio_file: sheet.audio_file,
        tracks: sheet
            .tracks
            .into_iter()
            .filter(|t| t.is_audio)
            .map(|t| CueTrackData {
                title: t.title,
                performer: t.performer,
                start_secs: t.start_secs,
                end_secs: t.end_secs,
            })
            .collect(),
    }
}

/// 解析 CUE 文本（mediax 同源）。
#[uniffi::export]
pub fn parse_cue_text(content: String) -> Option<CueSheetData> {
    tuneux_mediax::parse_cue_sheet(&content)
        .ok()
        .map(cue_sheet_data)
}

/// 读取并解析 CUE 文件，沿用 mediax 的 UTF-8 / UTF-16 / GB18030 解码链。
#[uniffi::export]
pub fn parse_cue_file(path: String) -> Option<CueSheetData> {
    let bytes = std::fs::read(path).ok()?;
    let text = tuneux_mediax::decode_cue_bytes(&bytes);
    parse_cue_text(text)
}

/// 一行带时间戳的歌词。
#[derive(uniffi::Record)]
pub struct LyricLineData {
    /// 时间戳（秒）。
    pub timestamp_secs: f64,
    /// 歌词文本。
    pub text: String,
}

fn lyric_line_data(lyrics: tuneux_mediax::lyrics::Lyrics) -> Vec<LyricLineData> {
    lyrics
        .lines
        .into_iter()
        .map(|line| LyricLineData {
            timestamp_secs: line.timestamp,
            text: line.text,
        })
        .collect()
}

/// 加载与音频同名的 LRC；无有效外挂歌词时回退到内嵌歌词。
#[uniffi::export]
pub fn probe_lyric_lines(path: String) -> Vec<LyricLineData> {
    let path = std::path::Path::new(&path);
    if let Some(lyrics) = tuneux_mediax::lyrics::Lyrics::load_from_file(&path.with_extension("lrc"))
    {
        if !lyrics.is_empty() {
            return lyric_line_data(lyrics);
        }
    }
    let Some((_, tags)) = tuneux_corex::probe_metadata(path) else {
        return Vec::new();
    };
    tags.lyrics
        .as_deref()
        .and_then(tuneux_mediax::lyrics::Lyrics::from_embedded)
        .map(lyric_line_data)
        .unwrap_or_default()
}

/// 断点续播位置：复用 mediax 的 0.5 秒噪声阈值与结尾 5 秒判定。
#[uniffi::export]
pub fn resume_position(saved_secs: Option<f64>, duration: Option<f64>) -> Option<f64> {
    tuneux_mediax::resume_secs(saved_secs, duration)
}

/// 读取 M3U/M3U8：相对路径按列表目录解析，失效与嵌套列表由 mediax 过滤。
#[uniffi::export]
pub fn m3u_read_paths(path: String) -> Option<Vec<String>> {
    tuneux_mediax::m3u::read_paths(std::path::Path::new(&path))
        .ok()
        .map(|paths| {
            paths
                .into_iter()
                .filter_map(|path| path.into_os_string().into_string().ok())
                .collect()
        })
}

/// 序列化 M3U：非 UTF-8 路径按 mediax 规则跳过，不写替换符幽灵路径。
#[uniffi::export]
pub fn m3u_serialize(paths: Vec<String>) -> String {
    let paths: Vec<std::path::PathBuf> = paths.into_iter().map(std::path::PathBuf::from).collect();
    tuneux_mediax::m3u::serialize(&paths)
}

/// 内核事件（低频：曲目结束 / 失败 / 无缝切曲 / 错误）。
#[derive(uniffi::Enum)]
pub enum EngineEvent {
    /// 当前曲目已播完（壳据此切下一曲）。
    TrackFinished,
    /// 当前曲目打开 / 解码 / 重采样失败（壳应强制跳下一首，单曲循环
    /// 也不重复失败曲）。
    TrackFailed,
    /// Gapless 无缝切曲完成：只更新 UI / 曲目索引，不要重发 Play。
    TrackSwitched,
    /// 解码 / 打开错误详情（边沿触发，每条只上报一次）。
    Error {
        /// 错误描述。
        message: String,
    },
}

/// 内核事件回调（推送形态；由事件泵线程调用，非音频线程，回调内可做
/// 常规 Kotlin 侧分发，但不应执行耗时阻塞操作）。
///
/// `Send + Sync` 上界：监听器要常驻并被事件泵线程持有；UniFFI 生成的
/// 外部回调实现经其运行时跨线程分发，满足该约束。
#[uniffi::export(callback_interface)]
pub trait EngineListener: Send + Sync {
    /// 事件到达。
    fn on_event(&self, event: EngineEvent);
}

/// 引擎句柄：壳持有的唯一内核入口（Android 由前台 Service 持有）。
#[derive(uniffi::Object)]
pub struct FfiEngine {
    engine: Arc<Engine>,
    /// 常驻事件监听器（推送形态）；None = 壳走 poll_event 拉取。
    /// Arc 共享给事件泵线程；回调本体也是 Arc，泵克隆后释放锁再回调，
    /// 回调期间不持锁（回调内可安全调用 set_listener 替换自身）。
    listener: Arc<StdMutex<Option<Arc<dyn EngineListener>>>>,
    /// 事件泵退出标志（Drop 置位，泵线程下一轮退出）。
    pump_stop: Arc<AtomicBool>,
    /// 事件泵是否已启动（set_listener 幂等，重复注册只换监听器）。
    pump_started: AtomicBool,
}

#[uniffi::export]
impl FfiEngine {
    /// 启动音频引擎（创建音频线程与解码线程），立即返回。
    #[uniffi::constructor]
    pub fn new(initial_volume: f32) -> Result<Arc<Self>, FfiError> {
        #[cfg(any(target_os = "android", target_os = "ios"))]
        native_ffmpeg::install();
        let engine = {
            #[cfg(target_env = "ohos")]
            {
                Engine::new_with_backend(initial_volume, ohos::backend())
            }
            #[cfg(not(target_env = "ohos"))]
            {
                Engine::new(initial_volume)
            }
        }
        .map_err(|e| FfiError::EngineStart {
            reason: e.to_string(),
        })?;
        Ok(Arc::new(Self {
            engine: Arc::new(engine),
            listener: Arc::new(StdMutex::new(None)),
            pump_stop: Arc::new(AtomicBool::new(false)),
            pump_started: AtomicBool::new(false),
        }))
    }

    /// 启用应用沙盒内的滚动诊断日志；返回是否成功创建。
    pub fn enable_diagnostic_log(&self, path: String) -> bool {
        let path = std::path::PathBuf::from(path);
        if self.engine.enable_diagnostic_log(&path).is_err() {
            return false;
        }
        self.engine.diagnostic_log(
            "startup",
            &format!(
                "version={} os={} arch={}",
                env!("CARGO_PKG_VERSION"),
                std::env::consts::OS,
                std::env::consts::ARCH
            ),
        );
        true
    }

    /// 记录原生壳的播放操作或生命周期事件。
    pub fn diagnostic_log(&self, event: String, detail: String) {
        self.engine.diagnostic_log(&event, &detail);
    }

    /// 下发播放命令（非阻塞，入引擎既有队列）。
    pub fn send(&self, command: EngineCommand) {
        let invalid_fd = match &command {
            EngineCommand::PlayFd { fd, .. }
            | EngineCommand::PlayResumeFd { fd, .. }
            | EngineCommand::PlayRangeFd { fd, .. } => *fd < 0,
            _ => false,
        };
        if invalid_fd {
            self.engine.report_error("无效的文件描述符");
            return;
        }
        match command {
            EngineCommand::SetReplayGainEnabled { enabled } => {
                self.engine.set_replay_gain_enabled(enabled);
            }
            EngineCommand::SetMedium { name } => {
                if let Ok(medium) = name.parse() {
                    self.engine.set_medium(medium);
                }
            }
            other => self.engine.send(other.into()),
        }
    }

    /// 取当前播放快照（真实引擎数据）。
    pub fn snapshot(&self) -> PlaybackSnapshot {
        let status = self.engine.status();
        let (level_left, level_right) = self.engine.level_lr();
        let meter = self.engine.metering();
        let [spectrum_left, spectrum_right] = self.engine.spectrum_lr();
        let [waveform_left, waveform_right] = self.engine.waveform_lr();
        PlaybackSnapshot {
            position_s: status.position,
            duration_s: status.duration,
            playing: status.playing,
            at_eof: status.at_eof,
            bitstream: status.bitstream,
            volume: self.engine.volume(),
            level_left,
            level_right,
            rms_left: meter.rms_left,
            rms_right: meter.rms_right,
            correlation: meter.correlation,
            clip_left: meter.clip_left,
            clip_right: meter.clip_right,
            spectrum_left: spectrum_left.to_vec(),
            spectrum_right: spectrum_right.to_vec(),
            waveform_left: waveform_left.to_vec(),
            waveform_right: waveform_right.to_vec(),
            src_sample_rate: status.src_sample_rate,
            src_channels: status.src_channels,
            src_bits: status.src_bits,
            src_codec: self.engine.src_codec(),
        }
    }

    /// 拉取形态：非阻塞取一条事件；None = 当前无事件。
    ///
    /// 与事件泵消费同一通道：注册监听器后不要再调用本方法（事件会被
    /// 泵取走推给监听器）。
    pub fn poll_event(&self) -> Option<EngineEvent> {
        poll_engine_event(&self.engine)
    }

    /// 注册常驻事件监听器（推送形态），首次调用时启动事件泵线程。
    /// 重复调用只替换监听器；泵线程随本句柄 Drop 退出。
    pub fn set_listener(&self, listener: Box<dyn EngineListener>) {
        if let Ok(mut guard) = self.listener.lock() {
            *guard = Some(Arc::from(listener));
        }
        if self.pump_started.swap(true, Ordering::AcqRel) {
            return;
        }
        let engine = Arc::clone(&self.engine);
        let stop = Arc::clone(&self.pump_stop);
        let listener = Arc::clone(&self.listener);
        // 事件泵持有 Arc<Engine> 与监听器存储的 Arc，而非 Arc<FfiEngine>：
        // 句柄 Drop 只置退出标志，泵在下一轮（≤50ms）退出，不构成循环引用。
        std::thread::spawn(move || {
            while !stop.load(Ordering::Acquire) {
                if let Some(event) = poll_engine_event(&engine) {
                    let callback = listener.lock().ok().and_then(|guard| guard.clone());
                    if let Some(callback) = callback {
                        callback.on_event(event);
                    }
                }
                std::thread::sleep(EVENT_POLL_INTERVAL);
            }
        });
    }
}

impl Drop for FfiEngine {
    fn drop(&mut self) {
        self.pump_stop.store(true, Ordering::Release);
    }
}

/// 从引擎事件通道非阻塞取一条事件（finished / failed / switched /
/// last_error 统一映射）。
fn poll_engine_event(engine: &Engine) -> Option<EngineEvent> {
    if engine.poll_finished().is_some() {
        return Some(EngineEvent::TrackFinished);
    }
    if engine.poll_failed().is_some() {
        return Some(EngineEvent::TrackFailed);
    }
    if engine.poll_track_switched().is_some() {
        return Some(EngineEvent::TrackSwitched);
    }
    engine
        .take_last_error()
        .map(|message| EngineEvent::Error { message })
}

/// 单个插件的装载验证结果。
#[derive(uniffi::Record)]
pub struct PluginSmokeItem {
    /// 插件文件名（不含扩展名）。
    pub name: String,
    /// 是否验签为官方 Trusted 并成功装载。
    pub loaded: bool,
    /// `init` 是否执行成功。
    pub init_ok: bool,
    /// 失败原因（成功为空串）。
    pub detail: String,
}

/// wasmi 插件在设备上的装载验证报告。
#[derive(uniffi::Record)]
pub struct PluginSmokeReport {
    /// 逐插件结果。
    pub items: Vec<PluginSmokeItem>,
}

/// 装载一个第一方插件（与 fx `load_first_party_core` 同口径）：
/// 读三件套 → 清单 id 绑定校验 → 官方验签（Trusted 才装载）→ 能力求交。
/// 返回插件实例或错误文本；init 由调用方按语义触发。
fn load_first_party(
    engine: &Engine,
    dir: &std::path::Path,
    name: &str,
    id: &str,
) -> Result<tuneux_pinx::LoadedPlugin, String> {
    let wasm = std::fs::read(dir.join(format!("{name}.wasm")))
        .map_err(|e| format!("读 wasm 失败：{e}"))?;
    let manifest = std::fs::read_to_string(dir.join(format!("{name}.manifest")))
        .map_err(|e| format!("读 manifest 失败：{e}"))?;
    if tuneux_pinx::manifest_plugin_id(&manifest)
        .ok()
        .flatten()
        .is_some_and(|manifest_id| manifest_id != id)
    {
        return Err("manifest id 与签名 id 不符".to_string());
    }
    let sig: [u8; 64] = std::fs::read(dir.join(format!("{name}.sig")))
        .map_err(|e| format!("读 sig 失败：{e}"))?
        .try_into()
        .map_err(|_| "sig 应为 64 字节".to_string())?;
    let requested =
        tuneux_pinx::parse_manifest(&manifest).map_err(|e| format!("清单解析失败：{e:?}"))?;
    let host = tuneux_pinx::WasmHost::new(100_000, 4, engine.eq_slots(), engine.compressor_slots());
    let trust = tuneux_pinx::TrustList::from_parts(vec![tuneux_pinx::OFFICIAL_PUBKEY]);
    host.load_enforced(
        &wasm,
        id,
        manifest.as_bytes(),
        Some((&tuneux_pinx::OFFICIAL_PUBKEY, &sig)),
        &trust,
        &requested,
        &requested,
        tuneux_pinx::LoadPolicy::Silent,
    )
    .map_err(|e| format!("装载失败：{e:?}"))
}

#[uniffi::export]
impl FfiEngine {
    /// 设备端验证：在设备上装载第一方插件并执行 init。
    ///
    /// 覆盖三种形态：均衡器（EQ 槽位）、压缩器（COMP 槽位）、皮肤（theme）。
    /// 任一失败在对应项 detail 记录，不中断其余项。
    pub fn plugin_smoke(&self, plugins_dir: String) -> PluginSmokeReport {
        let dir = std::path::PathBuf::from(plugins_dir);
        let specs = [
            ("equalizer", tuneux_pinx::EQ_ID.to_string(), "eq"),
            ("compressor", tuneux_pinx::COMP_ID.to_string(), "comp"),
            (
                "皮肤-深蓝",
                format!("{}:深蓝", tuneux_pinx::SKIN_ID),
                "skin",
            ),
        ];
        let items = specs
            .into_iter()
            .map(|(name, id, kind)| {
                let mut loaded = false;
                let result =
                    load_first_party(&self.engine, &dir, name, &id).and_then(|mut plugin| {
                        loaded = true;
                        let allocated = match kind {
                            "eq" => self.engine.alloc_eq_slot().map(|(s, _)| ("eq", s)),
                            "comp" => self
                                .engine
                                .alloc_compressor_slot()
                                .map(|(s, _)| ("comp", s)),
                            _ => Some(("none", 0)),
                        };
                        let Some((slot_kind, slot)) = allocated else {
                            return Err("无空闲槽位".to_string());
                        };
                        let init = plugin
                            .call_init(slot)
                            .map(|_| ())
                            .map_err(|e| format!("init 失败：{e:?}"));
                        // 无论成败都释放并复位槽位：冒烟测试不得给音频线程留下
                        // 已占用槽位与被插件 init 改写的参数。
                        match slot_kind {
                            "eq" => self.engine.free_eq_slot(slot),
                            "comp" => self.engine.free_compressor_slot(slot),
                            _ => {}
                        }
                        init
                    });
                match result {
                    Ok(()) => PluginSmokeItem {
                        name: name.to_string(),
                        loaded: true,
                        init_ok: true,
                        detail: String::new(),
                    },
                    Err(e) => PluginSmokeItem {
                        name: name.to_string(),
                        loaded,
                        init_ok: false,
                        detail: e,
                    },
                }
            })
            .collect();
        PluginSmokeReport { items }
    }
}

#[uniffi::export]
impl FfiEngine {
    /// 分配一个均衡器槽位（插件面板打开时调用；无空槽返回 None）。
    pub fn eq_alloc(&self) -> Option<u32> {
        self.engine.alloc_eq_slot().map(|(slot, _)| slot)
    }

    /// 释放均衡器槽位。
    pub fn eq_free(&self, slot: u32) {
        self.engine.free_eq_slot(slot);
    }

    /// 设置某均衡器槽位某段增益（dB，钳制 ±12；越界返回 false）。
    pub fn eq_set_band(&self, slot: u32, band: u32, gain_db: f32) -> bool {
        self.engine.set_eq_band(slot, band, gain_db)
    }

    /// 启用/旁通某均衡器槽位。
    pub fn eq_set_enabled(&self, slot: u32, enabled: bool) {
        self.engine.set_eq_enabled(slot, enabled);
    }

    /// 分配一个压缩器槽位。
    pub fn comp_alloc(&self) -> Option<u32> {
        self.engine.alloc_compressor_slot().map(|(slot, _)| slot)
    }

    /// 释放压缩器槽位。
    pub fn comp_free(&self, slot: u32) {
        self.engine.free_compressor_slot(slot);
    }

    /// 设置压缩器参数（name = threshold/ratio/attack_ms/release_ms/makeup）。
    /// 非有限值与越界由内核拒绝（返回 false）。
    pub fn comp_set_param(&self, slot: u32, name: String, value: f32) -> bool {
        let slots = self.engine.compressor_slots();
        let Some(params) = slots.get(slot as usize) else {
            return false;
        };
        match name.as_str() {
            "threshold" => params.set_threshold(value),
            "ratio" => params.set_ratio(value),
            "attack_ms" => params.set_attack_ms(value),
            "release_ms" => params.set_release_ms(value),
            "makeup" => params.set_makeup(value),
            _ => false,
        }
    }

    /// 启用/旁通某压缩器槽位。
    pub fn comp_set_enabled(&self, slot: u32, enabled: bool) {
        let slots = self.engine.compressor_slots();
        if let Some(params) = slots.get(slot as usize) {
            params.set_enabled(enabled);
        }
    }

    /// 取最近一次引擎错误（诊断用，取后清空）。
    pub fn take_last_error(&self) -> Option<String> {
        self.engine.take_last_error()
    }

    /// 读取压缩器当前参数（面板回显用）。
    pub fn comp_params(&self, slot: u32) -> Option<CompressorSnapshot> {
        let slots = self.engine.compressor_slots();
        slots.get(slot as usize).map(|p| CompressorSnapshot {
            threshold: p.threshold(),
            ratio: p.ratio(),
            attack_ms: p.attack_ms(),
            release_ms: p.release_ms(),
            makeup: p.makeup(),
            enabled: p.enabled(),
        })
    }
}

/// 压缩器参数快照（面板回显）。
#[derive(uniffi::Record)]
pub struct CompressorSnapshot {
    /// 阈值 dB。
    pub threshold: f32,
    /// 压缩比。
    pub ratio: f32,
    /// 启动时间 ms。
    pub attack_ms: f32,
    /// 释放时间 ms。
    pub release_ms: f32,
    /// 补偿增益 dB。
    pub makeup: f32,
    /// 是否启用。
    pub enabled: bool,
}

/// 均衡器十段中心频率（Hz，与 corex EQ_FREQS 同源）。
#[uniffi::export]
pub fn eq_frequencies() -> Vec<f32> {
    tuneux_corex::EQ_FREQS.to_vec()
}

/// 皮肤调色板（RGB 整数，None = 跟随系统/默认）。
#[derive(uniffi::Record)]
pub struct SkinColors {
    /// 屏幕底色。
    pub bg: Option<u32>,
    /// 正文颜色。
    pub fg: Option<u32>,
    /// 边框/主色。
    pub border: Option<u32>,
    /// 菜单栏底色。
    pub menu_bg: Option<u32>,
    /// 菜单栏字色。
    pub menu_fg: Option<u32>,
    /// 频谱柱体色（辅色）。
    pub bar_fg: Option<u32>,
}

fn parse_skin_color(text: &str, key: &str) -> Option<u32> {
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') || !line.contains('=') {
            continue;
        }
        let (k, v) = line.split_once('=')?;
        if k.trim() != key {
            continue;
        }
        let v = v.trim();
        if v.eq_ignore_ascii_case("none") {
            return None;
        }
        if let Some(hex) = v.strip_prefix('#') {
            if hex.len() != 6 || !hex.is_ascii() {
                return None;
            }
            return u32::from_str_radix(hex, 16).ok();
        }
        let (r, g, b) = match v {
            "white" => (255, 255, 255),
            "black" => (0, 0, 0),
            "gray" | "grey" => (170, 170, 170),
            "darkgray" | "dark_gray" => (85, 85, 85),
            "red" => (170, 0, 0),
            "green" => (0, 170, 0),
            "blue" => (0, 0, 170),
            "yellow" => (255, 255, 85),
            "cyan" => (0, 170, 170),
            "magenta" => (170, 0, 170),
            _ => return None,
        };
        return Some((r << 16) | (g << 8) | b);
    }
    None
}

#[uniffi::export]
impl FfiEngine {
    /// 读取一款第一方皮肤插件的调色板（官方验签后 init，取 theme 色键）。
    /// `stem` 为皮肤文件名（如 "皮肤-深蓝"）。返回 None = 装载/解析失败。
    pub fn load_skin_colors(&self, plugins_dir: String, stem: String) -> Option<SkinColors> {
        let dir = std::path::PathBuf::from(plugins_dir);
        let id = format!(
            "{}:{}",
            tuneux_pinx::SKIN_ID,
            stem.trim_start_matches("皮肤-")
        );
        let mut plugin = load_first_party(&self.engine, &dir, &stem, &id).ok()?;
        plugin.call_init(0).ok()?;
        let text = String::from_utf8(plugin.theme()?.to_vec()).ok()?;
        Some(SkinColors {
            bg: parse_skin_color(&text, "bg"),
            fg: parse_skin_color(&text, "fg"),
            border: parse_skin_color(&text, "border"),
            menu_bg: parse_skin_color(&text, "menu_bg"),
            menu_fg: parse_skin_color(&text, "menu_fg"),
            bar_fg: parse_skin_color(&text, "bar_fg"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smoke_functions() {
        assert_eq!(ffi_abi(), FFI_ABI);
        assert_eq!(kernel_bands(), 256);
        assert!(!ffi_version().is_empty());
    }

    #[test]
    fn skin_colors_accept_named_and_strict_hex() {
        assert_eq!(parse_skin_color("border=cyan", "border"), Some(0x0000_aaaa));
        assert_eq!(parse_skin_color("fg=#012aFf", "fg"), Some(0x01_2a_ff));
        assert_eq!(parse_skin_color("fg=#123", "fg"), None);
        assert_eq!(parse_skin_color("fg=#01234g", "fg"), None);
        assert_eq!(parse_skin_color("fg=unknown", "fg"), None);
    }

    /// 双端对拍入口：设置 `TUNEUX_FP_PATH` 为样本路径即打印指纹，
    /// 未设置则跳过。安卓侧经 App 的 `--es hash <路径>` 计算同一份指纹。
    #[test]
    fn fingerprint_sample_from_env() {
        if let Ok(path) = std::env::var("TUNEUX_FP_PATH") {
            let fp = decode_fingerprint(path).expect("样本应能解码");
            println!(
                "FP hash={} samples={} rate={:?} ch={:?} dur={:?}",
                fp.hash, fp.samples, fp.sample_rate, fp.channels, fp.duration_s
            );
        }
    }

    #[test]
    fn command_mapping() {
        // 类型化命令 → AudioCmd 的映射是纯函数，不启动引擎即可验证。
        let cmd: AudioCmd = EngineCommand::Play {
            path: "a.flac".to_string(),
        }
        .into();
        assert!(matches!(cmd, AudioCmd::Play(p) if p.as_path() == std::path::Path::new("a.flac")));
        let cmd: AudioCmd = EngineCommand::Seek { secs: 12.5 }.into();
        assert!(matches!(cmd, AudioCmd::Seek(s) if (s - 12.5).abs() < f64::EPSILON));
        let cmd: AudioCmd = EngineCommand::PreloadNext {
            target: Some(PreloadSpec {
                path: "b.wav".to_string(),
                start_secs: Some(3.0),
                end_secs: None,
            }),
        }
        .into();
        assert!(
            matches!(cmd, AudioCmd::PreloadNext(Some(t)) if t.path.as_path() == std::path::Path::new("b.wav") && t.start_secs == Some(3.0) && t.end_secs.is_none())
        );
        let cmd: AudioCmd = EngineCommand::PreloadNext { target: None }.into();
        assert!(matches!(cmd, AudioCmd::PreloadNext(None)));
    }

    /// 插件装载桌面验证：用仓内 `plugins/` 三件套跑四种形态。
    /// 需要真实音频设备（引擎槽位），默认 ignore。
    #[test]
    #[ignore = "需要真实音频设备与仓内插件三件套；CI 无声卡不运行"]
    fn plugin_smoke_desktop() {
        let engine = FfiEngine::new(0.5).expect("本机应有可用输出设备");
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../plugins")
            .to_string_lossy()
            .into_owned();
        let report = engine.plugin_smoke(dir);
        for item in &report.items {
            println!(
                "plugin {} loaded={} init={} {}",
                item.name, item.loaded, item.init_ok, item.detail
            );
            assert!(item.loaded && item.init_ok, "{} 应装载并 init", item.name);
        }
    }

    /// 皮肤调色板桌面验证：仓内皮肤应能解析出颜色键。
    #[test]
    #[ignore = "需要真实音频设备与仓内插件三件套；CI 无声卡不运行"]
    fn skin_colors_desktop() {
        let engine = FfiEngine::new(0.5).expect("本机应有可用输出设备");
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../plugins")
            .to_string_lossy()
            .into_owned();
        for stem in ["皮肤-深蓝", "皮肤-磷光绿", "皮肤-终端原生"] {
            let colors = engine.load_skin_colors(dir.clone(), stem.to_string());
            println!(
                "skin {stem} -> {:?}",
                colors.as_ref().map(|c| (c.bg, c.border, c.menu_bg))
            );
            assert!(colors.is_some(), "{stem} 应能解析出调色板");
        }
    }

    /// 真机桌面出声冒烟：生成 1 秒正弦 WAV → 引擎播放 → 快照推进 →
    /// 监听器收到 TrackFinished。需要真实音频输出设备，CI 无设备，
    /// 默认 ignore，本机用 `cargo test -p tuneux-ffilayerx -- --ignored` 跑。
    #[test]
    #[ignore = "需要真实音频输出设备；手动：cargo test -p tuneux-ffilayerx -- --ignored"]
    fn desktop_playback_roundtrip() {
        use std::io::Write;

        struct Shared {
            events: Arc<StdMutex<Vec<String>>>,
        }
        impl EngineListener for Shared {
            fn on_event(&self, event: EngineEvent) {
                let name = match event {
                    EngineEvent::TrackFinished => "finished",
                    EngineEvent::TrackFailed => "failed",
                    EngineEvent::TrackSwitched => "switched",
                    EngineEvent::Error { .. } => "error",
                };
                if let Ok(mut guard) = self.events.lock() {
                    guard.push(name.to_string());
                }
            }
        }

        // 44.1kHz / 16bit / 立体声 / 1 秒 440Hz 正弦。
        let path = std::env::temp_dir().join("tuneux_ffilayerx_smoke.wav");
        let sample_rate = 44_100u32;
        let frames = sample_rate as usize;
        let data_len = (frames * 4) as u32;
        let mut wav: Vec<u8> = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_len).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&sample_rate.to_le_bytes());
        wav.extend_from_slice(&(sample_rate * 4).to_le_bytes());
        wav.extend_from_slice(&4u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_len.to_le_bytes());
        for i in 0..frames {
            let v = ((i as f64 / sample_rate as f64 * 440.0 * std::f64::consts::TAU).sin()
                * 0.3
                * i16::MAX as f64) as i16;
            wav.extend_from_slice(&v.to_le_bytes());
            wav.extend_from_slice(&v.to_le_bytes());
        }
        std::fs::File::create(&path)
            .and_then(|mut f| f.write_all(&wav))
            .expect("写测试 WAV");

        let engine = FfiEngine::new(0.5).expect("本机应有可用输出设备");
        let collected = Arc::new(StdMutex::new(Vec::new()));
        engine.set_listener(Box::new(Shared {
            events: Arc::clone(&collected),
        }));

        engine.send(EngineCommand::Play {
            path: path.to_string_lossy().into_owned(),
        });
        // 等播完（1 秒曲目 + 加载/排空），最长 10 秒。短曲目在快机器上
        // 可能一次轮询间隙内播完，故以 TrackFinished 事件为准，不断言
        // 中间态 playing/position（加载延迟导致时序不稳定）。
        let mut finished = false;
        for _ in 0..100 {
            if collected
                .lock()
                .map(|g| g.iter().any(|e| e == "finished"))
                .unwrap_or(false)
            {
                finished = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(finished, "应收到 TrackFinished 事件");
        let snap = engine.snapshot();
        assert!(snap.at_eof, "播完后应停在末尾态");
        assert!((snap.duration_s - 1.0).abs() < 0.01, "时长应约 1 秒");
        assert_eq!(snap.src_sample_rate, Some(44_100));
        assert_eq!(snap.src_channels, Some(2));
        assert_eq!(snap.src_bits, Some(16));
        assert_eq!(snap.src_codec.as_deref(), Some("PCM"));
        assert!(snap.rms_left.is_finite() && snap.rms_left >= 0.0);
        assert!(snap.rms_right.is_finite() && snap.rms_right >= 0.0);
        assert!(snap.correlation.is_finite() && (-1.0..=1.0).contains(&snap.correlation));
        assert_eq!(snap.spectrum_left.len(), N_BANDS);
        assert_eq!(snap.spectrum_right.len(), N_BANDS);
        assert_eq!(
            snap.waveform_left.len(),
            tuneux_corex::spectrum::WAVEFORM_LEN
        );
        assert_eq!(
            snap.waveform_right.len(),
            tuneux_corex::spectrum::WAVEFORM_LEN
        );
        let _ = std::fs::remove_file(&path);
    }

    /// 重播复现：同一曲目连播两次，记录每次播完的最终位置。
    /// 真机（arm64）实测第二次播放约 2.82s 提前 TrackFinished；
    /// 本测试在桌面引擎上复现同样流程，判定是否为引擎级问题。
    /// 需要真实音频输出设备，默认 ignore。
    #[test]
    #[ignore = "需要真实音频输出设备；手动：cargo test -p tuneux-ffilayerx -- --ignored"]
    fn desktop_replay_roundtrip() {
        use std::io::Write;

        struct Shared {
            events: Arc<StdMutex<Vec<String>>>,
        }
        impl EngineListener for Shared {
            fn on_event(&self, event: EngineEvent) {
                let name = match event {
                    EngineEvent::TrackFinished => "finished",
                    EngineEvent::TrackFailed => "failed",
                    EngineEvent::TrackSwitched => "switched",
                    EngineEvent::Error { .. } => "error",
                };
                if let Ok(mut guard) = self.events.lock() {
                    guard.push(name.to_string());
                }
            }
        }

        // 与真机样本同参数：44.1kHz / 16bit / 立体声 / 5 秒 220→880Hz 线性扫频。
        // 覆盖顺序：临时目录的 tuneux_replay_override.wav（回归 / 长时
        // 验证，不依赖环境变量传递）→ TUNEUX_REPLAY_PATH → 默认生成 5 秒样本。
        let override_path = std::env::temp_dir().join("tuneux_replay_override.wav");
        let path = if override_path.exists() {
            override_path
        } else {
            std::env::var("TUNEUX_REPLAY_PATH")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|_| std::env::temp_dir().join("tuneux_replay_5s_sweep.wav"))
        };
        let sample_rate = 44_100u32;
        let dur = 5.0f64;
        let frames = (sample_rate as f64 * dur) as usize;
        let data_len = (frames * 4) as u32;
        let mut wav: Vec<u8> = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_len).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&sample_rate.to_le_bytes());
        wav.extend_from_slice(&(sample_rate * 4).to_le_bytes());
        wav.extend_from_slice(&4u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_len.to_le_bytes());
        for i in 0..frames {
            let t = i as f64 / sample_rate as f64;
            let f = 220.0 + 660.0 * (t / dur);
            let v = (0.35
                * (std::f64::consts::TAU * f * t).sin()
                * (0.5 + 0.5 * (std::f64::consts::TAU * 0.5 * t).sin())
                * i16::MAX as f64) as i16;
            wav.extend_from_slice(&v.to_le_bytes());
            wav.extend_from_slice(&v.to_le_bytes());
        }
        if path.ends_with("tuneux_replay_5s_sweep.wav") {
            std::fs::File::create(&path)
                .and_then(|mut f| f.write_all(&wav))
                .expect("写测试 WAV");
        }

        let engine = FfiEngine::new(0.5).expect("本机应有可用输出设备");
        let collected = Arc::new(StdMutex::new(Vec::new()));
        engine.set_listener(Box::new(Shared {
            events: Arc::clone(&collected),
        }));

        let play_and_collect = |engine: &FfiEngine, collected: &Arc<StdMutex<Vec<String>>>| {
            let _ = collected.lock().map(|mut g| g.clear());
            engine.send(EngineCommand::Play {
                path: path.to_string_lossy().into_owned(),
            });
            // 先等时长就绪，再按「时长 + 10 秒」设上限（兼容长样本回归）。
            let mut dur = 0.0;
            for _ in 0..100 {
                dur = engine.snapshot().duration_s;
                if dur > 0.0 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            let deadline = std::time::Instant::now() + Duration::from_secs_f64(dur.max(5.0) + 10.0);
            let mut finished = false;
            while std::time::Instant::now() < deadline {
                if collected
                    .lock()
                    .map(|g| g.iter().any(|e| e == "finished"))
                    .unwrap_or(false)
                {
                    finished = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            assert!(finished, "应收到 TrackFinished 事件");
            engine.snapshot().position_s
        };

        let pos1 = play_and_collect(&engine, &collected);
        // 两次播放之间稍等，模拟用户间隔。
        std::thread::sleep(Duration::from_secs(1));
        let pos2 = play_and_collect(&engine, &collected);

        let dur = engine.snapshot().duration_s;
        println!("REPLAY pos1={:.4} pos2={:.4} dur={dur:.2}", pos1, pos2);
        // 两次都必须完整播完（±0.2s 容忍重采样尾巴与轮询粒度）。
        assert!(
            (pos1 - dur).abs() < 0.2,
            "首播应完整播完 {dur:.2} 秒，实际 {pos1}"
        );
        assert!(
            (pos2 - dur).abs() < 0.2,
            "重播应完整播完 {dur:.2} 秒，实际 {pos2}"
        );
        if std::env::var("TUNEUX_REPLAY_PATH").is_err() {
            let _ = std::fs::remove_file(&path);
        }
    }
}
