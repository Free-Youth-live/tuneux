//! # 音频引擎模块
//!
//! 整合解码、重采样与平台输出，提供统一的播放控制接口。
//! 采用**四线程模型**（另有一个瞬态的 ffmpeg stderr 读取线程，随子进程存亡）：
//!
//! ```text
//! 主线程（TUI）
//!   │  audio_cmd 通道
//!   ▼
//! 音频线程 ── 创建并持有平台 OutputStream（本线程独占）
//!   │            │ decoder_cmd 通道
//!   │            ▼
//!   │        解码线程（常驻）── producer ──▶ ringbuf（SPSC 无锁）
//!   │                                          │
//!   └── finished / failed 通道 ◀──（EOF/失败）─┘
//!                                             ▼
//!                                     平台回调线程（consumer.pop）
//!                                     实时 DSP / 频谱 / 电平 / 波形在此
//! ```
//!
//! ## 设计要点
//!
//! - **输出流必须在单一线程内创建并保活**：macOS 的 cpal Stream 非 Send。
//!   音频线程独占 Stream 的创建与重建；**音频回调在平台自有的回调线程执行**，
//!   实时纪律（零堆分配、零锁）约束的是这个回调线程，不是音频线程。
//! - **解码线程常驻**：不按需 spawn/stop。producer 一直在解码线程
//!   （ringbuf 的 Prod 不可 Clone，必须固定在一个线程）。换曲时音频线程
//!   通过 decoder_cmd 通道通知解码线程加载新文件。
//! - **ringbuf 是无锁 SPSC**：解码线程（唯一 producer）→ 平台回调线程（唯一 consumer），
//!   不会阻塞实时回调。
//! - **状态共享用原子变量**：进度、音量、播放状态跨线程读取，避免 Mutex
//!   （回调持锁有死锁/延迟风险）。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

use crossbeam_channel::{Receiver, Sender};

use self::playback_medium::PlaybackMedium;

// —— engine 子模块（DSP / 分析 / 线程）——
pub mod compressor;
pub(crate) mod diagnostic;
pub(crate) mod engine_thread;
pub mod equalizer;
pub mod filter;
pub mod meter;
pub(crate) mod output;
pub mod playback_medium;
pub(crate) mod resample;
pub(crate) mod rg;
pub mod spectrum;

/// 音量原子存储比例：u32 千分比（0-1000），避免 f32 原子操作缺失。
const VOLUME_SCALE: u32 = 1000;

/// 预载目标：整文件（区间全 None）或指定时间范围（cue 相邻曲目）。
///
/// 区间语义与 `AudioCmd::PlayRange` 对齐：预载时后端即 seek 到
/// `start_secs`，无缝切换后按 [start_secs, end_secs) 继续播。
#[derive(Debug, Clone, PartialEq)]
pub struct PreloadTarget {
    /// 音频文件路径。
    pub path: PathBuf,
    /// 区间起点（秒；None = 从文件头）。
    pub start_secs: Option<f64>,
    /// 区间终点（秒；None = 到文件末尾）。
    pub end_secs: Option<f64>,
}

impl PreloadTarget {
    /// 整文件预载（与原 `PreloadNext(path)` 语义等价）。
    pub fn whole(path: PathBuf) -> Self {
        Self {
            path,
            start_secs: None,
            end_secs: None,
        }
    }

    /// 区间预载（cue 相邻曲目 / 光盘镜像单曲目）。
    pub fn range(path: PathBuf, start_secs: f64, end_secs: Option<f64>) -> Self {
        Self {
            path,
            start_secs: Some(start_secs),
            end_secs,
        }
    }
}

/// 一次读齐的播放状态快照（消除多原子读的竞态窗口）。
///
/// position 为原始累计帧数换算（无平滑、不插值——时钟主权在 corex，
/// UI 侧平滑由前端自行外推）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlaybackStatus {
    /// 当前播放位置（秒；区间播放时仍为源文件绝对时间轴）。
    pub position: f64,
    /// 总时长（秒；0.0 = 未知）。
    pub duration: f64,
    /// 是否正在播放。
    pub playing: bool,
    /// 是否到达末尾（EOF）。
    pub at_eof: bool,
    /// 当前播放介质。
    pub medium: PlaybackMedium,
    /// 是否原生采样率直通（无重采样；DSP 仍生效，非 bit-perfect）。
    pub bitstream: bool,
    /// 当前曲目源参数（后端 open 实测）：采样率 Hz。元数据探测缺失时
    /// （FFmpeg 长尾格式）UI 技术参数行回落显示此值。
    pub src_sample_rate: Option<u32>,
    /// 源声道数（2 = 立体声）。
    pub src_channels: Option<u16>,
    /// 源位深（如 16/24/32）。
    pub src_bits: Option<u32>,
}

/// 主线程 → 音频线程 的控制命令。
///
/// `#[non_exhaustive]`：契约化保护——未来新增命令不破坏外部匹配。
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum AudioCmd {
    /// 加载并播放指定文件。
    Play(PathBuf),
    /// 加载并播放指定媒体源（移动端 SAF 描述符 / 内存流等）。
    /// 与 `Play` 同语义，仅音源获取方式不同；`Path` 态与本变体等价。
    PlaySource(super::MediaSource),
    /// 加载媒体源并在加载完成后自动 seek 到 `secs`（断点续播，与
    /// `PlayResume` 同语义，仅音源获取方式不同）。
    PlayResumeSource {
        /// 媒体源。
        source: super::MediaSource,
        /// 续播位置（秒）。
        secs: f64,
    },
    /// 只播放媒体源中的 [start_secs, end_secs) 区间（CUE 分轨）。
    PlayRangeSource {
        /// 媒体源。
        source: super::MediaSource,
        /// 区间起点（秒）。
        start_secs: f64,
        /// 区间终点（秒）；None = 文件末尾。
        end_secs: Option<f64>,
    },
    /// 加载并播放指定文件，加载完成后自动 seek 到 `secs`。
    /// 用于"接着上次听"——避免 Play+Seek 的竞态（Seek 在 Load 完成前到达会丢失）。
    PlayResume {
        /// 待播放的文件路径。
        path: PathBuf,
        /// 加载完成后 seek 的目标秒数。
        secs: f64,
    },
    /// 加载并只播放文件中的 [start_secs, end_secs) 区间
    ///（cue 分轨 / 光盘镜像单曲目 / 外部消费场景）。
    ///
    /// 播放位置到达 `end_secs` 后自然结束（draining 播完尾巴再 finished）；
    /// `end_secs` 为 None 时播到文件末尾。时长与进度按区间长度上报
    ///（进度沿用源文件绝对时间轴，时长按区间长度上报；终点在重采样前判定）。
    PlayRange {
        /// 待播放的文件路径。
        path: PathBuf,
        /// 区间起点（秒）。
        start_secs: f64,
        /// 区间终点（秒）；None = 文件末尾。
        end_secs: Option<f64>,
    },
    /// 暂停。
    Pause,
    /// 恢复播放。
    Resume,
    /// 停止并清空。
    Stop,
    /// Seek 到指定秒数。
    Seek(f64),
    /// 设置音量（0.0-1.0）。
    SetVolume(f32),
    /// 预载下一曲（Gapless 无缝播放）：解码线程提前打开下一曲后端并缓存；
    /// 当前曲 EOF 时若预载就绪且采样率一致，直接无缝切换（不 draining/不重发 Play）。
    /// None = 取消预载（手动切曲/seek/停止时下发）。
    /// 区间预载见 [`PreloadTarget::range`]（cue 相邻曲目）。
    PreloadNext(Option<PreloadTarget>),
}

/// 音频线程 → 解码线程 的命令。
///
/// 注意：`NewProducer` 含 `HeapProd<f32>`（不可 Clone/Debug），
/// 故整个枚举不派生 Clone/Debug。
/// pub(crate)：内部实现命令（ringbuf 类型不进公共契约）。
pub(crate) enum DecoderCmd {
    /// 加载新文件并开始解码。
    Load(PathBuf),
    /// 加载新媒体源并开始解码（SAF 描述符 / 内存流等）。
    LoadSource(super::MediaSource),
    /// 加载媒体源并立刻 seek 到 `secs`（SAF 断点续播）。
    LoadSourceAndSeek {
        /// 媒体源。
        source: super::MediaSource,
        /// 目标位置（秒）。
        secs: f64,
    },
    /// 加载媒体源并只播放其中 [start_secs, end_secs) 区间（CUE 分轨）。
    LoadSourceRange {
        /// 媒体源。
        source: super::MediaSource,
        /// 区间起点（秒）。
        start_secs: f64,
        /// 区间终点（秒）；None = 文件末尾。
        end_secs: Option<f64>,
    },
    /// 加载新文件，加载完立刻 seek 到 `secs`（用于 PlayResume 路径）。
    LoadAndSeek { path: PathBuf, secs: f64 },
    /// 加载新文件并只播放其中 [start_secs, end_secs) 区间（PlayRange 路径）：
    /// 终点判定按源文件时间轴在重采样前累计，时长按区间长度上报。
    LoadRange {
        path: PathBuf,
        start_secs: f64,
        end_secs: Option<f64>,
    },
    /// Seek 到秒数。
    Seek(f64),
    /// 停止当前解码。
    Stop,
    /// 预载下一曲后端（Gapless）：open 并缓存，不启动解码；
    /// 区间预载会先 seek 到 start_secs 再缓存。
    Preload(Option<PreloadTarget>),
    /// 更换 ringbuf 的 producer。
    /// 用于原生采样率直通：换曲时若采样率变化，音频线程会销毁旧 Stream、
    /// 重建 ringbuf（旧的 consumer 随旧 Stream drop），把新 producer 通过
    /// 此命令传给解码线程。解码线程 drop 旧 producer、用新的继续推数据。
    NewProducer(ringbuf::HeapProd<f32>),
    /// 退出线程。
    Exit,
}

/// 共享的播放状态。主线程读取用于 TUI，音频/解码线程更新。
///
/// 全部用原子变量，回调中读取/累加无锁。
/// 手动实现 Default（而非 derive），因为 spectrum_lr 是 N_BANDS 元素
/// 数组（当前 256），超过 Rust 标准库 Default 数组实现的 32 上限。
pub(super) struct SharedState {
    /// 进度基准秒数（Play/Seek 时设置，f64 位模式存 u64）。
    /// 实际进度 = position_base + frames_played / sample_rate。
    position_base: AtomicU64,
    /// 已播放帧数（音频回调累加）。
    frames_played: AtomicU64,
    /// 当前曲目总时长（秒）。未知为 0。
    duration_secs: AtomicU64,
    /// 音量（千分比 0-1000）。
    volume: AtomicU32,
    /// ReplayGain 线性增益（千分比，1000 = 1.0x；不启用时 1000）。
    /// 应用在音频回调（与音量相乘）。
    replay_gain: AtomicU32,
    /// ReplayGain 是否启用（默认关）。关时回调恒用 1.0 增益、解码线程不建
    /// 响度分析器（省 CPU），切曲也不会写入/读取测量缓存。
    replay_gain_enabled: AtomicBool,
    /// ReplayGain 测量结果（dB × 100，Q 定点；未测量时为 i32::MIN 哨兵）。
    /// 解码线程在曲目分析完成后写入，App 在播放结束时读取缓存。
    /// 必须用有符号整数：增益常为负（响度高于目标须衰减），无符号存储
    /// 读回时零扩展会丢符号（见 `take_measured_gain_db` 的往返说明）。
    measured_gain_db: AtomicI32,
    /// 是否正在播放。
    is_playing: AtomicBool,
    /// 换曲/seek 的"冲刷世代号"。每次换曲或 seek 时递增，
    /// 音频回调检测到变化时清空 consumer 缓冲（丢弃旧曲残留样本）。
    /// 用 AtomicU64 + 回调局部记忆实现"通知回调做某事"，无需回调持锁。
    flush_epoch: AtomicU64,
    /// 解码完成信号（decoder → audio）。解码线程遇到 EOF 或致命错误时
    /// 置 true，音频线程主循环每轮检查到后自动暂停流，避免播完继续吐静音。
    /// 用 AtomicBool 边沿触发：消费后立刻清零，防止重复触发。
    playback_finished: AtomicBool,
    /// 清环确认：`bump_flush` 复位，回调完成 `consumer.clear()` 后置位；
    /// audio_loop 发 Load 前等待（保证新数据不被首回调当旧数据清掉）。
    flush_ack: AtomicBool,
    /// 播放是否已停在末尾（EOF 排空完成 / 解码致命错误 / 加载失败）。
    /// `signal_playback_finished` 置位，解码恢复（Load / Seek / 无缝切换）清零。
    /// 与 playback_finished 的区别：后者是一次性边沿信号（音频线程消费即清），
    /// 本标志是持续状态——主线程据此区分「暂停在中途」与「停在末尾」：
    /// 末尾态下 Resume 无意义（解码器已耗尽、ring 已空），应重新起播。
    /// 无时长曲目（duration 上报 0，如 Opus / FFmpeg 后端）尤其依赖本标志——
    /// 进度判定（position ≥ duration）对其永远不成立。
    at_eof: AtomicBool,
    /// 实时左右声道电平（peak amplitude 0.0-1.0，f32 位模式存 u32）。
    /// 音频回调每 ~10ms 累计窗口内最大绝对值后写入。
    /// 主线程读出来画电平表（或指针表）。AtomicU32 避免 f32 原子操作缺失。
    level_lr: [AtomicU32; 2],
    /// 300ms 滑窗 RMS、立体声相关性与样本削波计数。
    meter: meter::MeterAtomics,
    /// 实时左右声道频谱（每通道 N_BANDS 个频段，dB 归一化 0.0-1.0）。
    /// 音频回调每 ~10ms 对窗口内样本做 FFT，按对数分布的频段取聚合
    /// 能量后写入。主线程读出来画频谱条。
    /// 维度：[channel][band]，channel 0=L, 1=R。
    spectrum_lr: [[AtomicU32; super::spectrum::N_BANDS]; 2],
    /// 实时左右声道时域波形（每通道 WAVEFORM_LEN 个采样点，f32 位模式存 u32）。
    /// 音频回调每 ~10ms 窗口结束时，把窗口内样本按步长降采样后覆盖写入。
    /// 主线程读出来画示波器。维度：[channel][point]，channel 0=L, 1=R。
    waveform_lr: [[AtomicU32; super::spectrum::WAVEFORM_LEN]; 2],
    /// 最近一次解码/打开错误信息。解码线程写、主线程读后清空。
    /// 必须用 Mutex 因为内容是 String（堆分配）。错误路径非热点，
    /// 不在音频回调里访问，不影响实时性。
    /// Mutex 不是 poison-proof 的，但跨线程仅 2 个持有者且都短锁，OK。
    last_error: Mutex<Option<String>>,
    /// 当前流的实际采样率（Hz）。换曲重建流时会更新，解码线程据此判断
    /// 是否需要软件重采样，而非用 spawn 时捕获的初始设备采样率。
    stream_sample_rate: AtomicU32,
    /// 当前流的实际通道数。spawn / 设备热切换重建时写入，解码线程读取
    ///（通道适配 / ring 交错 / 重采样器构建一律以此为准，不再用 spawn
    /// 捕获值——热切换后新旧设备布局不同也不会变速变调）。0 = 未设置。
    stream_channels: AtomicU32,
    /// 当前流的样本格式代码（0=F32 / 1=I16 / 2=U16，见 stream_builder 的
    /// fmt_code）。spawn / 重建时写入；换曲重建读它保持同流格式一致。
    stream_format: AtomicU8,
    /// 当前是否为「原生采样率直通」（流采样率 = 文件采样率，无重采样）。
    /// 注意：不等于 bit-perfect——RG / 介质 / EQ / 压缩 / 音量仍在回调内生效。
    /// true=直通（Stream 用文件采样率，无软件重采样）；
    /// false=降级（设备不支持文件采样率，走 rubato 软件重采样）。
    /// 音频线程换曲时设置，主线程读取用于 UI：直通时技术参数行亮色，降级暗色。
    bitstream: AtomicBool,
    /// 当前曲目源参数快照：后端 open 成功后由解码线程写入（实测值）。
    /// UI 技术参数行在元数据探测缺失时回落显示——FFmpeg 长尾格式在
    /// 文件探测层返回 None，真实参数只有解码后端知道（否则该行空白）。
    /// 锁只被解码线程（换曲瞬间）与主线程（status 读取）触碰，不进
    /// 实时回调路径。
    src_params: Mutex<Option<crate::audio::codec::decoder::AudioParams>>,
    /// 当前播放介质风格（判别值存 u32，见 `playback_medium::PlaybackMedium`）。
    /// 主线程设置（切换介质），音频回调读取后分发到对应效果器。
    medium: AtomicU32,
    /// 均衡器槽位池（v2 动态多槽位）：最多 EQ_SLOTS 个均衡器叠加，
    /// 每槽独立参数（Arc 共享给插件宿主薄适配写入）+ 占用标志（音频线程读）。
    eq_slots: [std::sync::Arc<self::equalizer::EqParams>; self::equalizer::EQ_SLOTS],
    filter_slots: [std::sync::Arc<self::filter::FilterParams>; self::filter::FILTER_SLOTS],
    /// 滤波器槽位占用标志；与参数是否启用分离，分配必须原子完成。
    filter_slot_used: [AtomicBool; self::filter::FILTER_SLOTS],
    eq_slot_used: [AtomicBool; self::equalizer::EQ_SLOTS],
    /// 压缩器槽位池：同均衡器。
    comp_slots: [std::sync::Arc<self::compressor::CompressorParams>; self::compressor::COMP_SLOTS],
    comp_slot_used: [AtomicBool; self::compressor::COMP_SLOTS],
    /// 新曲首批样本待确认标志；装载/定位时置位，解码线程消费。
    first_samples_pending: AtomicBool,
    /// 回调欠载次数与缺失帧数，仅累计，不在回调写日志。
    underrun_events: AtomicU64,
    underrun_frames: AtomicU64,
    /// 控制线程与解码线程共用的诊断日志；实时回调不访问。
    diagnostic: diagnostic::DiagnosticLogger,
}

impl Default for SharedState {
    fn default() -> Self {
        Self {
            position_base: AtomicU64::new(0),
            frames_played: AtomicU64::new(0),
            duration_secs: AtomicU64::new(0),
            volume: AtomicU32::new(0),
            replay_gain: AtomicU32::new(VOLUME_SCALE),
            replay_gain_enabled: AtomicBool::new(false),
            measured_gain_db: AtomicI32::new(i32::MIN),
            is_playing: AtomicBool::new(false),
            flush_epoch: AtomicU64::new(0),
            playback_finished: AtomicBool::new(false),
            flush_ack: AtomicBool::new(true),
            at_eof: AtomicBool::new(false),
            level_lr: [AtomicU32::new(0), AtomicU32::new(0)],
            meter: meter::MeterAtomics::new(),
            spectrum_lr: [
                core::array::from_fn(|_| AtomicU32::new(0)),
                core::array::from_fn(|_| AtomicU32::new(0)),
            ],
            waveform_lr: [
                core::array::from_fn(|_| AtomicU32::new(0)),
                core::array::from_fn(|_| AtomicU32::new(0)),
            ],
            last_error: Mutex::new(None),
            stream_sample_rate: AtomicU32::new(0),
            stream_channels: AtomicU32::new(0),
            stream_format: AtomicU8::new(0),
            bitstream: AtomicBool::new(false),
            src_params: Mutex::new(None),
            medium: AtomicU32::new(PlaybackMedium::None.discriminant()),
            filter_slots: std::array::from_fn(|_| {
                std::sync::Arc::new(self::filter::FilterParams::default())
            }),
            filter_slot_used: std::array::from_fn(|_| AtomicBool::new(false)),
            eq_slots: std::array::from_fn(|_| {
                std::sync::Arc::new(self::equalizer::EqParams::default())
            }),
            eq_slot_used: std::array::from_fn(|_| AtomicBool::new(false)),
            comp_slots: std::array::from_fn(|_| {
                std::sync::Arc::new(self::compressor::CompressorParams::default())
            }),
            comp_slot_used: std::array::from_fn(|_| AtomicBool::new(false)),
            first_samples_pending: AtomicBool::new(false),
            underrun_events: AtomicU64::new(0),
            underrun_frames: AtomicU64::new(0),
            diagnostic: diagnostic::DiagnosticLogger::default(),
        }
    }
}

impl SharedState {
    pub(super) fn diagnostic_enabled(&self) -> bool {
        self.diagnostic.enabled()
    }

    pub(super) fn diagnostic_log(&self, event: &str, detail: &str) {
        self.diagnostic.log(event, detail);
    }

    pub(super) fn take_first_samples_pending(&self) -> bool {
        self.first_samples_pending.swap(false, Ordering::Relaxed)
    }

    pub(super) fn note_underrun(&self, frames: u64) {
        self.underrun_events.fetch_add(1, Ordering::Relaxed);
        self.underrun_frames.fetch_add(frames, Ordering::Relaxed);
    }

    pub(super) fn take_underrun_stats(&self) -> (u64, u64) {
        (
            self.underrun_events.swap(0, Ordering::Relaxed),
            self.underrun_frames.swap(0, Ordering::Relaxed),
        )
    }

    /// 设置进度基准（Play/Seek 时调用），同时清零帧计数。
    pub(super) fn reset_position(&self, base_secs: f64) {
        self.position_base
            .store(base_secs.to_bits(), Ordering::Relaxed);
        self.frames_played.store(0, Ordering::Relaxed);
        self.first_samples_pending.store(true, Ordering::Relaxed);
    }
    /// 累加已播放帧数（音频回调调用）。
    pub(super) fn add_frames(&self, frames: u64) {
        self.frames_played.fetch_add(frames, Ordering::Relaxed);
    }
    /// 已播放帧数（设备率帧；`reset_position` 清零）。
    pub(super) fn frames_played(&self) -> u64 {
        self.frames_played.load(Ordering::Relaxed)
    }
    /// 当前进度秒数 = base + frames / sample_rate。
    pub(super) fn position(&self, sample_rate: u32) -> f64 {
        let base = f64::from_bits(self.position_base.load(Ordering::Relaxed));
        let frames = self.frames_played.load(Ordering::Relaxed) as f64;
        base + frames / sample_rate.max(1) as f64
    }
    pub(super) fn set_duration(&self, secs: f64) {
        self.duration_secs.store(secs.to_bits(), Ordering::Relaxed);
    }
    pub(super) fn duration(&self) -> f64 {
        f64::from_bits(self.duration_secs.load(Ordering::Relaxed))
    }
    pub(super) fn set_volume(&self, vol: f32) {
        // NaN/Inf 拒绝：`f32::clamp` 对 NaN 原样返回，`NaN as u32` 饱和为 0
        // → 静音。与压缩器/均衡器 setter 的「拒绝非有限值」口径一致（保持原值）。
        if !vol.is_finite() {
            return;
        }
        let v = (vol.clamp(0.0, 1.0) * VOLUME_SCALE as f32) as u32;
        self.volume.store(v, Ordering::Relaxed);
    }
    pub(super) fn volume(&self) -> f32 {
        self.volume.load(Ordering::Relaxed) as f32 / VOLUME_SCALE as f32
    }

    /// 设置 ReplayGain 线性增益（不启用传 1.0）。
    pub(super) fn set_replay_gain(&self, gain: f32) {
        // NaN/Inf 拒绝：`gain.clamp` 对 NaN 原样返回，NaN 会一路直达 DAC——
        // 末级 `clamp(-1.0, 1.0)` 同样不拦 NaN。与音量/压缩器/均衡器同口径。
        if !gain.is_finite() {
            return;
        }
        let g = gain.clamp(0.0, 16.0); // 保守上限：+24dB
        let v = (g * VOLUME_SCALE as f32) as u32;
        self.replay_gain.store(v, Ordering::Relaxed);
    }
    /// 当前 ReplayGain 线性增益；开关关闭时恒 1.0（不做任何增益改动）。
    pub(super) fn replay_gain(&self) -> f32 {
        if !self.replay_gain_enabled() {
            return 1.0;
        }
        self.replay_gain.load(Ordering::Relaxed) as f32 / VOLUME_SCALE as f32
    }
    /// ReplayGain 开关。
    pub(super) fn replay_gain_enabled(&self) -> bool {
        self.replay_gain_enabled.load(Ordering::Relaxed)
    }
    /// 设置 ReplayGain 开关（主线程调用）。
    pub(super) fn set_replay_gain_enabled(&self, on: bool) {
        self.replay_gain_enabled.store(on, Ordering::Relaxed);
    }

    /// 写入 ReplayGain 测量结果（dB × 100 定点；非有限值清哨兵）。
    /// 值域先钳到 i32：正常增益在 ±百 dB 量级，钳制只防畸形输入。
    ///
    /// 下界取 `i32::MIN + 1` 而非 `i32::MIN`：`i32::MIN` 是本字段的"未测量"
    /// 哨兵，合法值若能落到它上面就会与哨兵碰撞。按 `dB × 100` 换算：
    /// 哨兵 `i32::MIN` = −21 474 836.48 dB，钳制下界 `i32::MIN + 1` =
    /// −21 474 836.47 dB——两者都远不可达，但把哨兵排除出值域后，该碰撞在
    /// 类型层面就不可能发生。
    pub(super) fn set_measured_gain_db(&self, gain_db: f64) {
        let v = if gain_db.is_finite() {
            (gain_db * 100.0)
                .round()
                .clamp((i32::MIN + 1) as f64, i32::MAX as f64) as i32
        } else {
            i32::MIN
        };
        self.measured_gain_db.store(v, Ordering::Relaxed);
    }
    /// 读取并清除 ReplayGain 测量结果（dB）；未测量返回 None。
    ///
    /// 存取必须成对用有符号定点（i32）：增益常为负（目标 -14 LUFS，
    /// 现代母带普遍更响，须衰减），若用无符号 u32 存储、读回时零扩展，
    /// -8 dB 会还原成 +4290 万 dB，下游 `10^(dB/20)` 溢出为 inf 后
    /// 被 set_replay_gain 钳到 16 倍增益（爆音削波）。
    pub(super) fn take_measured_gain_db(&self) -> Option<f64> {
        let v = self.measured_gain_db.swap(i32::MIN, Ordering::Relaxed);
        if v == i32::MIN {
            None
        } else {
            Some(f64::from(v) / 100.0)
        }
    }
    pub(super) fn set_playing(&self, playing: bool) {
        self.is_playing.store(playing, Ordering::Relaxed);
    }
    pub(super) fn is_playing(&self) -> bool {
        self.is_playing.load(Ordering::Relaxed)
    }
    /// 递增冲刷世代（换曲/seek 时调用），通知回调清空缓冲；同时复位
    /// 清环确认标志——audio_loop 在发 Load 前应等回调 ack（bounded）。
    pub(super) fn bump_flush(&self) -> u64 {
        self.flush_ack.store(false, Ordering::Relaxed);
        self.flush_epoch.fetch_add(1, Ordering::Relaxed) + 1
    }
    /// 读取当前冲刷世代（回调对比检测变化）。
    pub(super) fn flush_epoch(&self) -> u64 {
        self.flush_epoch.load(Ordering::Relaxed)
    }
    /// 回调清环完成确认（flush 分支调用）。
    pub(super) fn ack_flush(&self) {
        self.flush_ack.store(true, Ordering::Relaxed);
    }
    /// 清环确认是否到位。
    pub(super) fn flush_acked(&self) -> bool {
        self.flush_ack.load(Ordering::Relaxed)
    }
    /// 通知音频线程"解码已结束"（EOF 或致命错误）。由解码线程调用。
    /// 同时置末尾态（`at_eof`）——所有「播放走到尽头」的路径都经本函数，
    /// 单点置位保证两处口径一致。
    pub(super) fn signal_playback_finished(&self) {
        self.playback_finished.store(true, Ordering::Relaxed);
        self.at_eof.store(true, Ordering::Relaxed);
    }
    /// 清除末尾态（解码恢复时调用：Load / LoadAndSeek / LoadRange / Seek /
    /// 无缝切换）。
    pub(super) fn clear_at_eof(&self) {
        self.at_eof.store(false, Ordering::Relaxed);
    }
    /// 播放是否停在末尾（持续状态；见 `at_eof` 字段说明）。
    pub(super) fn at_eof(&self) -> bool {
        self.at_eof.load(Ordering::Relaxed)
    }
    /// 音频线程主循环轮询：若解码完成标志已置位则清零并返回 true。
    /// 返回 true 表示"刚收到一次结束事件，应暂停流"。
    pub(super) fn take_playback_finished(&self) -> bool {
        self.playback_finished.swap(false, Ordering::Relaxed)
    }
    /// 写入左右声道电平（peak amplitude，0.0-1.0）。音频回调调用。
    pub(super) fn set_level_lr(&self, l: f32, r: f32) {
        self.level_lr[0].store(l.to_bits(), Ordering::Relaxed);
        self.level_lr[1].store(r.to_bits(), Ordering::Relaxed);
    }
    /// 读取左右声道电平。主线程调用。
    pub(super) fn level_lr(&self) -> (f32, f32) {
        (
            f32::from_bits(self.level_lr[0].load(Ordering::Relaxed)),
            f32::from_bits(self.level_lr[1].load(Ordering::Relaxed)),
        )
    }
    /// 写入 300ms RMS、相关性和本块样本削波计数。
    pub(super) fn set_metering(&self, left: f32, right: f32, correlation: f32, clips: (u64, u64)) {
        self.meter.write(left, right, correlation, clips);
    }
    /// 换曲或 seek 时清空计量窗口与削波计数。
    pub(super) fn reset_metering(&self) {
        self.meter.reset();
    }
    /// 读取当前计量快照。主线程调用。
    pub(super) fn metering(&self) -> meter::MeterSnapshot {
        self.meter.read()
    }
    /// 写入左右声道频谱（N_BANDS 个频段，dB 归一化 0.0-1.0）。
    /// 频谱在音频回调里每 10ms 算一次后调用（解码线程不涉频谱）。
    pub(super) fn set_spectrum_lr(&self, l: &[f32], r: &[f32]) {
        for (i, &v) in l.iter().enumerate().take(super::spectrum::N_BANDS) {
            self.spectrum_lr[0][i].store(v.to_bits(), Ordering::Relaxed);
        }
        for (i, &v) in r.iter().enumerate().take(super::spectrum::N_BANDS) {
            self.spectrum_lr[1][i].store(v.to_bits(), Ordering::Relaxed);
        }
    }
    /// 读取左右声道频谱。主线程调用。
    pub(super) fn spectrum_lr(&self) -> [[f32; super::spectrum::N_BANDS]; 2] {
        // std::array::from_fn 按索引闭包构造二维数组，避免手写下标循环
        // （needless_range_loop 警告），逻辑与逐下标赋值完全等价。
        std::array::from_fn(|ch| {
            std::array::from_fn(|i| f32::from_bits(self.spectrum_lr[ch][i].load(Ordering::Relaxed)))
        })
    }
    /// 写入左右声道时域波形（每通道 WAVEFORM_LEN 点）。音频回调调用。
    pub(super) fn set_waveform_lr(&self, l: &[f32], r: &[f32]) {
        for (i, &v) in l.iter().enumerate().take(super::spectrum::WAVEFORM_LEN) {
            self.waveform_lr[0][i].store(v.to_bits(), Ordering::Relaxed);
        }
        for (i, &v) in r.iter().enumerate().take(super::spectrum::WAVEFORM_LEN) {
            self.waveform_lr[1][i].store(v.to_bits(), Ordering::Relaxed);
        }
    }
    /// 读取左右声道时域波形。主线程调用。
    pub(super) fn waveform_lr(&self) -> [[f32; super::spectrum::WAVEFORM_LEN]; 2] {
        std::array::from_fn(|ch| {
            std::array::from_fn(|i| f32::from_bits(self.waveform_lr[ch][i].load(Ordering::Relaxed)))
        })
    }
    /// 写入最近一次错误（解码/打开失败）。覆盖式。
    /// 解码线程静默记录（运行期不 eprintln!，避免弄脏 raw-mode 屏幕），
    /// UI 能向用户显示"刚才跳过了什么"。
    pub(super) fn set_last_error(&self, msg: String) {
        self.diagnostic_log("playback_error", &msg);
        if let Ok(mut g) = self.last_error.lock() {
            *g = Some(msg);
        }
    }
    /// 读取并清空最近一次错误。主线程轮询。
    /// 边沿触发：每条错误只显示一次（不会因轮询而重复显示）。
    pub(super) fn take_last_error(&self) -> Option<String> {
        self.last_error.lock().ok().and_then(|mut g| g.take())
    }
    /// 设置当前流的实际采样率。音频线程换曲/重建流时调用。
    pub(super) fn set_stream_sample_rate(&self, sr: u32) {
        self.stream_sample_rate.store(sr, Ordering::Relaxed);
    }
    /// 读取当前流的采样率。解码线程据此判断是否需要重采样。
    pub(super) fn stream_sample_rate(&self) -> u32 {
        self.stream_sample_rate.load(Ordering::Relaxed)
    }
    /// 设置当前流的实际通道数。音频线程 spawn / 热切换重建时调用。
    pub(super) fn set_stream_channels(&self, ch: u32) {
        self.stream_channels.store(ch, Ordering::Relaxed);
    }
    /// 读取当前流的实际通道数（0 = 未设置，调用方回退 spawn 捕获值）。
    pub(super) fn stream_channels(&self) -> u32 {
        self.stream_channels.load(Ordering::Relaxed)
    }
    /// 设置当前流的样本格式代码。音频线程 spawn / 重建时调用。
    pub(super) fn set_stream_format_code(&self, code: u8) {
        self.stream_format.store(code, Ordering::Relaxed);
    }
    /// 读取当前流的样本格式代码（0 = F32 / 未设置）。
    pub(super) fn stream_format_code(&self) -> u8 {
        self.stream_format.load(Ordering::Relaxed)
    }
    /// 设置当前是否为原生采样率直通。音频线程换曲时调用。
    pub(super) fn set_bitstream(&self, on: bool) {
        self.bitstream.store(on, Ordering::Relaxed);
    }
    /// 读取直通状态。主线程 UI 据此决定技术参数行颜色。
    pub(super) fn bitstream(&self) -> bool {
        self.bitstream.load(Ordering::Relaxed)
    }

    /// 写入/清除源参数快照（换曲时解码线程调用；None = 无有效源）。
    pub(super) fn set_src_params(&self, p: Option<crate::audio::codec::decoder::AudioParams>) {
        if let Ok(mut g) = self.src_params.lock() {
            *g = p;
        }
    }

    /// 读源参数快照（主线程 status() 用；克隆小结构，短锁）。
    pub(super) fn src_params(&self) -> Option<crate::audio::codec::decoder::AudioParams> {
        self.src_params.lock().ok().and_then(|g| g.clone())
    }
    /// 设置当前播放介质风格（主线程调用）。
    pub(super) fn set_medium(&self, medium: PlaybackMedium) {
        self.medium.store(medium.discriminant(), Ordering::Relaxed);
    }
    /// 读取当前播放介质风格（音频回调调用）。
    pub(super) fn medium(&self) -> PlaybackMedium {
        PlaybackMedium::from_discriminant(self.medium.load(Ordering::Relaxed))
    }
    /// 均衡器槽位参数（音频线程读取执行 DSP；按槽位索引）。
    pub(super) fn eq_slot(&self, slot: usize) -> &self::equalizer::EqParams {
        self.eq_slots[slot].as_ref()
    }
    /// 均衡器槽位是否被占用（音频线程读，决定是否执行该槽 DSP）。
    pub(super) fn eq_slot_used(&self, slot: usize) -> bool {
        self.eq_slot_used[slot].load(Ordering::Relaxed)
    }
    /// 压缩器槽位参数。
    /// 滤波器槽位是否已分配；参数是否启用只决定 DSP 是否生效。
    pub(super) fn filter_slot_used(&self, slot: usize) -> bool {
        self.filter_slot_used[slot].load(Ordering::Relaxed)
    }

    /// 取滤波器槽位参数只读引用。
    pub(super) fn filter_slot(&self, slot: usize) -> &self::filter::FilterParams {
        self.filter_slots[slot].as_ref()
    }

    pub(super) fn comp_slot(&self, slot: usize) -> &self::compressor::CompressorParams {
        self.comp_slots[slot].as_ref()
    }
    /// 压缩器槽位是否被占用。
    pub(super) fn comp_slot_used(&self, slot: usize) -> bool {
        self.comp_slot_used[slot].load(Ordering::Relaxed)
    }
    /// 分配一个均衡器槽位：返回 (槽位号, 参数句柄)。无空槽返回 None。
    /// 用原子 compare_exchange 标记占用，主线程安全。
    pub(super) fn alloc_eq_slot(&self) -> Option<(u32, std::sync::Arc<self::equalizer::EqParams>)> {
        for (i, flag) in self.eq_slot_used.iter().enumerate() {
            if flag
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
            {
                return Some((i as u32, self.eq_slots[i].clone()));
            }
        }
        None
    }
    /// 分配一个压缩器槽位。
    pub(super) fn alloc_comp_slot(
        &self,
    ) -> Option<(u32, std::sync::Arc<self::compressor::CompressorParams>)> {
        for (i, flag) in self.comp_slot_used.iter().enumerate() {
            if flag
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
            {
                return Some((i as u32, self.comp_slots[i].clone()));
            }
        }
        None
    }
    /// 分配一个滤波器槽位：以原子占用标志防止并发重复分配。
    pub(super) fn alloc_filter_slot(
        &self,
    ) -> Option<(u32, std::sync::Arc<self::filter::FilterParams>)> {
        for (i, flag) in self.filter_slot_used.iter().enumerate() {
            if flag
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
            {
                return Some((i as u32, self.filter_slots[i].clone()));
            }
        }
        None
    }
    /// 释放均衡器槽位（卸载插件时调用）：标记未占用并重置参数。
    pub(super) fn free_eq_slot(&self, slot: u32) {
        if (slot as usize) < self.eq_slots.len() {
            self.eq_slots[slot as usize].reset();
            self.eq_slot_used[slot as usize].store(false, Ordering::Relaxed);
        }
    }
    /// 释放压缩器槽位。
    pub(super) fn free_comp_slot(&self, slot: u32) {
        if (slot as usize) < self.comp_slots.len() {
            self.comp_slots[slot as usize].reset();
            self.comp_slot_used[slot as usize].store(false, Ordering::Relaxed);
        }
    }
    /// 释放滤波器槽位：复位参数后开放重新分配。
    pub(super) fn free_filter_slot(&self, slot: u32) {
        if (slot as usize) < self.filter_slots.len() {
            self.filter_slots[slot as usize].reset();
            self.filter_slot_used[slot as usize].store(false, Ordering::Relaxed);
        }
    }
}

/// 音频引擎句柄。主线程持有，用于下发命令和读取状态。
///
/// 内部线程在 Engine 被 drop 时通过 close 信号自动退出。
/// `#[non_exhaustive]`：契约化保护（字段全私有，外部经 Engine::new 构造）。
#[non_exhaustive]
pub struct Engine {
    /// audio_cmd 发送端（主 → 音频线程）。
    cmd_tx: Sender<AudioCmd>,
    /// 共享状态。
    state: Arc<SharedState>,
    /// 设备采样率（计算进度用）。
    sample_rate: u32,
    /// EOF 事件接收端（音频/解码线程 → 主线程）。
    finished_rx: Receiver<()>,
    /// 播放失败事件接收端（打开/解码/重采样失败 → 主线程，强制跳下一首）。
    failed_rx: Receiver<()>,
    /// Gapless 无缝切曲事件接收端（解码线程通知"已无缝切换到预载曲目"）。
    track_switched_rx: Receiver<()>,
    /// 关闭信号。
    close: Arc<AtomicBool>,
}

impl Engine {
    /// 启动音频引擎（创建音频线程与解码线程），立即返回。
    pub fn new(initial_volume: f32) -> Result<Self, Box<dyn std::error::Error>> {
        #[cfg(not(target_env = "ohos"))]
        {
            Self::new_with_backend(initial_volume, output::default_backend())
        }
        #[cfg(target_env = "ohos")]
        {
            let _ = initial_volume;
            Err("鸿蒙需要由原生壳提供 OHAudio 输出后端".into())
        }
    }

    /// 使用平台输出后端启动同一解码与 DSP 引擎。
    ///
    /// 桌面和 Android 的 `new` 使用 cpal；鸿蒙原生壳在此注入 OHAudio。
    pub fn new_with_backend(
        initial_volume: f32,
        backend: Box<dyn output::OutputBackend>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let state = Arc::new(SharedState::default());
        state.set_volume(initial_volume);
        state.set_playing(false);

        let (cmd_tx, cmd_rx) = crossbeam_channel::unbounded();
        let (finished_tx, finished_rx) = crossbeam_channel::unbounded();
        let (failed_tx, failed_rx) = crossbeam_channel::unbounded();
        let (track_switched_tx, track_switched_rx) = crossbeam_channel::unbounded();
        let close = Arc::new(AtomicBool::new(false));

        // 启动音频线程（内部再 spawn 解码线程）
        let sample_rate = self::engine_thread::spawn_threads(
            backend,
            cmd_rx,
            Arc::clone(&state),
            finished_tx,
            failed_tx,
            track_switched_tx,
            Arc::clone(&close),
        )?;

        Ok(Self {
            cmd_tx,
            state,
            sample_rate,
            finished_rx,
            failed_rx,
            track_switched_rx,
            close,
        })
    }

    /// 下发命令（非阻塞）。
    ///
    /// 发送失败（音频线程已退出）不再静默：写入 last_error 供上层感知
    /// 「命令未送达」——引擎异常遇退出时，UI 能显示原因而非无声无息。
    pub fn send(&self, cmd: AudioCmd) {
        if self.state.diagnostic_enabled() {
            self.state
                .diagnostic_log("command_enqueue", &format!("{cmd:?}"));
        }
        if self.cmd_tx.send(cmd).is_err() {
            self.state
                .set_last_error("音频线程已退出，命令未送达".to_string());
        }
    }

    /// 启用本地滚动诊断日志；失败不影响已有播放状态。
    pub fn enable_diagnostic_log(&self, path: &std::path::Path) -> std::io::Result<()> {
        self.state.diagnostic.configure(path)?;
        self.diagnostic_log("log_enabled", &path.display().to_string());
        Ok(())
    }

    /// 记录产品层操作或平台生命周期事件。
    pub fn diagnostic_log(&self, event: &str, detail: &str) {
        self.state.diagnostic_log(event, detail);
    }

    /// 写入一个输入校验或平台边界错误，不发起播放动作。
    /// 供 FFI 在构造描述符等所有权对象之前拒绝非法输入。
    pub fn report_error(&self, message: impl Into<String>) {
        self.state.set_last_error(message.into());
    }

    /// 当前播放进度（秒）。
    pub fn position(&self) -> f64 {
        // 优先用当前流的真实采样率：原生采样率直通会重建流（如 44.1kHz），
        // 此时 frames 必须除以流采样率才是正确秒数；用构造时的初始值
        // （如 48000）会把进度算慢约 8%。0 表示尚未播放过，回退初始值。
        let sr = self.state.stream_sample_rate();
        let sr = if sr > 0 { sr } else { self.sample_rate };
        self.state.position(sr)
    }
    /// 总时长（秒），未知返回 0.0。
    pub fn duration(&self) -> f64 {
        self.state.duration()
    }
    /// 音量（0.0-1.0）。
    pub fn volume(&self) -> f32 {
        self.state.volume()
    }
    /// 是否正在播放。
    pub fn is_playing(&self) -> bool {
        self.state.is_playing()
    }
    /// 一次读齐全部播放状态（进度 / 时长 / 播放中 / 末尾 / 介质 / 直通）。
    ///
    /// 消除三端各自多次读原子量的竞态窗口（读 position 后 duration 已变），
    /// 同时减少每帧原子读次数。position 为原始累计帧数换算，无平滑。
    pub fn status(&self) -> PlaybackStatus {
        let src = self.state.src_params();
        PlaybackStatus {
            position: self.position(),
            duration: self.duration(),
            playing: self.is_playing(),
            at_eof: self.at_eof(),
            medium: self.medium(),
            bitstream: self.bitstream(),
            src_sample_rate: src.as_ref().and_then(|p| p.sample_rate),
            src_channels: src.as_ref().and_then(|p| p.channels),
            src_bits: src.as_ref().and_then(|p| p.bits_per_sample),
        }
    }

    /// 当前曲目源编码名（如 "FLAC" / "dsd_lsbf_planar"）；无有效源为 None。
    /// 与 `status()` 分设：PlaybackStatus 保持 Copy（全 Copy 字段），
    /// String 走单独访问器。
    pub fn src_codec(&self) -> Option<String> {
        self.state.src_params().map(|p| p.codec_name)
    }

    /// 当前曲目源参数完整快照（后端 open 实测的 `AudioParams` 克隆）；
    /// 无有效源为 None。UI 属性弹窗引擎回落用（时长等字段在
    /// PlaybackStatus 之外，整包取走免逐字段加访问器）。
    pub fn src_params(&self) -> Option<crate::audio::codec::decoder::AudioParams> {
        self.state.src_params()
    }

    /// 枚举系统可用的音频输出设备名（当前设备在前）。
    ///
    /// 读取系统设备列表，不触碰音频线程；UI 设置菜单用。
    /// 无可用设备时返回空列表。
    pub fn output_devices() -> Vec<String> {
        #[cfg(not(target_env = "ohos"))]
        {
            use cpal::traits::{DeviceTrait, HostTrait};
            let host = cpal::default_host();
            let mut names: Vec<String> = host
                .output_devices()
                .map(|devices| devices.filter_map(|d| d.name().ok()).collect())
                .unwrap_or_default();
            if let Some(default) = host.default_output_device() {
                if let Ok(name) = default.name() {
                    names.retain(|n| n != &name);
                    names.insert(0, name);
                }
            }
            names
        }
        #[cfg(target_env = "ohos")]
        {
            Vec::new()
        }
    }

    /// 播放是否已停在末尾（EOF 排空完成 / 解码错误后未恢复）。
    ///
    /// 与 `is_playing() == false` 联合区分「暂停在中途」与「播完停在末尾」：
    /// 末尾态下 Resume 不出声（解码器已耗尽），调用方应重新起播
    /// （Play / PlayRange）。无时长曲目（`duration()` 为 0）只能靠本标志
    /// 判定末尾——进度比较对其永远不成立。
    pub fn at_eof(&self) -> bool {
        self.state.at_eof()
    }
    /// 左右声道实时电平（peak amplitude，0.0-1.0）。
    /// 供界面绘制电平表 / 指针表使用。未播放时为 (0.0, 0.0)。
    pub fn level_lr(&self) -> (f32, f32) {
        self.state.level_lr()
    }
    /// 300ms 滑窗 RMS、立体声相关性与累计样本削波计数。
    pub fn metering(&self) -> meter::MeterSnapshot {
        self.state.metering()
    }
    /// 左右声道实时频谱（dB 归一化 0.0-1.0，每通道 N_BANDS 段）。
    /// 供 TUI 绘制频谱条使用。未播放时全 0。
    pub fn spectrum_lr(&self) -> [[f32; super::spectrum::N_BANDS]; 2] {
        self.state.spectrum_lr()
    }
    /// 左右声道实时时域波形（每通道 WAVEFORM_LEN 点，-1.0~1.0）。
    /// 供 TUI 绘制示波器使用。未播放时全 0。
    pub fn waveform_lr(&self) -> [[f32; super::spectrum::WAVEFORM_LEN]; 2] {
        self.state.waveform_lr()
    }
    /// 当前是否为「原生采样率直通」（无重采样；DSP 仍生效，非 bit-perfect）。
    /// UI 据此决定技术参数行的颜色：直通亮色，降级暗色。
    pub fn bitstream(&self) -> bool {
        self.state.bitstream()
    }

    /// 设置播放介质风格（磁带 / 黑胶；`None` 为原始输出）。
    pub fn set_medium(&self, medium: PlaybackMedium) {
        self.state.set_medium(medium);
    }

    /// 读取当前播放介质风格。
    pub fn medium(&self) -> PlaybackMedium {
        self.state.medium()
    }

    /// 取均衡器槽位参数数组（8 槽，Arc 共享）：插件宿主（pinx）持此数组，
    /// eq_set(slot, …) 按槽位索引写参数。
    /// 取全部滤波器槽位参数引用（只读快照）。
    pub fn filter_slots(
        &self,
    ) -> [std::sync::Arc<self::filter::FilterParams>; self::filter::FILTER_SLOTS] {
        std::array::from_fn(|i| self.state.filter_slots[i].clone())
    }

    /// 分配一个空闲滤波器槽位（返回槽位号 + 参数引用）。
    pub fn alloc_filter_slot(&self) -> Option<(u32, std::sync::Arc<self::filter::FilterParams>)> {
        self.state.alloc_filter_slot()
    }

    /// 取全部均衡器槽位参数引用（只读快照）。
    pub fn eq_slots(
        &self,
    ) -> [std::sync::Arc<self::equalizer::EqParams>; self::equalizer::EQ_SLOTS] {
        std::array::from_fn(|i| self.state.eq_slots[i].clone())
    }

    /// 取压缩器槽位参数数组。
    pub fn compressor_slots(
        &self,
    ) -> [std::sync::Arc<self::compressor::CompressorParams>; self::compressor::COMP_SLOTS] {
        std::array::from_fn(|i| self.state.comp_slots[i].clone())
    }

    /// 分配均衡器槽位：返回 (槽位号, 参数句柄)，无空槽返回 None。
    /// 插件宿主（pinx）加载均衡器插件时申请。
    pub fn alloc_eq_slot(&self) -> Option<(u32, std::sync::Arc<self::equalizer::EqParams>)> {
        self.state.alloc_eq_slot()
    }

    /// 分配压缩器槽位。
    pub fn alloc_compressor_slot(
        &self,
    ) -> Option<(u32, std::sync::Arc<self::compressor::CompressorParams>)> {
        self.state.alloc_comp_slot()
    }

    /// 释放均衡器槽位（卸载插件时调用）：标记未占用并重置参数。
    pub fn free_eq_slot(&self, slot: u32) {
        self.state.free_eq_slot(slot);
    }

    /// 释放压缩器槽位。
    pub fn free_compressor_slot(&self, slot: u32) {
        self.state.free_comp_slot(slot);
    }

    /// 释放滤波器槽位：复位参数后开放重新分配。
    pub fn free_filter_slot(&self, slot: u32) {
        self.state.free_filter_slot(slot);
    }

    /// 写某均衡器槽位某段增益（dB，钳制 ±12）；越界返回 false。
    pub fn set_eq_band(&self, slot: u32, band: u32, gain_db: f32) -> bool {
        let Ok(slot) = usize::try_from(slot) else {
            return false;
        };
        if slot >= self::equalizer::EQ_SLOTS {
            return false;
        }
        self.state.eq_slot(slot).set_band(band as usize, gain_db)
    }

    /// 设置某均衡器槽位启用（false = 直通）。
    pub fn set_eq_enabled(&self, slot: u32, on: bool) {
        if let Ok(slot) = usize::try_from(slot) {
            if slot < self::equalizer::EQ_SLOTS {
                self.state.eq_slot(slot).set_enabled(on);
            }
        }
    }

    /// 设置 ReplayGain 线性增益（不启用传 1.0）。
    pub fn set_replay_gain(&self, gain: f32) {
        self.state.set_replay_gain(gain);
    }

    /// 设置 ReplayGain 开关（主线程调用；默认关）。
    pub fn set_replay_gain_enabled(&self, on: bool) {
        self.state.set_replay_gain_enabled(on);
    }

    /// 读取并清除 ReplayGain 测量结果（dB）；未测量返回 None。
    pub fn take_measured_gain_db(&self) -> Option<f64> {
        self.state.take_measured_gain_db()
    }

    /// 测试用：手动注入频谱（绕过真实音频回调 + FFT）。
    /// TUI snapshot 测试用，生产代码不应调用。
    #[cfg(any(test, feature = "test-helpers"))]
    pub fn set_spectrum_lr_for_test(&self, l: &[f32], r: &[f32]) {
        self.state.set_spectrum_lr(l, r);
    }
    /// 取最近一次解码/打开错误（如"打开失败：xxx"），并清空。
    /// 错误显示后由 TUI 调用一次就清，避免重复显示。
    pub fn take_last_error(&self) -> Option<String> {
        self.state.take_last_error()
    }
    /// 测试用：手动注入电平（绕过真实音频回调）。
    /// TUI snapshot 测试用，生产代码不应调用。
    #[cfg(any(test, feature = "test-helpers"))]
    pub fn set_level_lr_for_test(&self, l: f32, r: f32) {
        self.state.set_level_lr(l, r);
    }

    /// 尝试取出 EOF 事件（非阻塞）。
    /// 返回 Some(()) 表示当前曲目已播完，主线程据此切下一曲。
    pub fn poll_finished(&self) -> Option<()> {
        self.finished_rx.try_recv().ok()
    }

    /// 尝试取出播放失败事件（非阻塞）。
    /// 返回 Some(()) 表示当前曲目打开/解码/重采样失败、无法播放，
    /// 主线程据此**强制跳下一首**（单曲循环也不重复失败曲）。
    pub fn poll_failed(&self) -> Option<()> {
        self.failed_rx.try_recv().ok()
    }

    /// 尝试取出 Gapless 无缝切曲事件（非阻塞）。
    /// 返回 Some(()) 表示解码线程已无缝切换到预载的下一曲
    /// （前端应只更新 UI/当前曲目索引，**不要**重发 Play）。
    pub fn poll_track_switched(&self) -> Option<()> {
        self.track_switched_rx.try_recv().ok()
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.close.store(true, Ordering::Relaxed);
        let _ = self.cmd_tx.send(AudioCmd::Stop);
    }
}

#[cfg(test)]
mod tests {
    use super::SharedState;

    /// ReplayGain 测量增益的 set/take 往返：负 dB（响度高于目标的常见情形）
    /// 必须无损还原。回归旧缺陷：u32 存储 + 读回零扩展会把 -8 dB 还原成
    /// +4290 万 dB，开启响度归一后响曲目被钳到 16 倍增益（爆音削波）。
    #[test]
    fn measured_gain_db_roundtrip_signed() {
        let st = SharedState::default();
        for db in [-23.47, -12.34, -8.0, -0.5, 0.0, 3.21, 76.0] {
            st.set_measured_gain_db(db);
            let back = st.take_measured_gain_db().expect("已写入应能读出");
            assert!((back - db).abs() < 1e-9, "往返失真：{db} -> {back}");
        }
        // 非有限值（静默曲目的 -inf 增益）：清哨兵，读出 None。
        st.set_measured_gain_db(f64::NEG_INFINITY);
        assert!(st.take_measured_gain_db().is_none());
        // take 即清：同一值第二次读为 None。
        st.set_measured_gain_db(-8.0);
        let _ = st.take_measured_gain_db();
        assert!(st.take_measured_gain_db().is_none());
    }

    /// 音量与 ReplayGain 拒绝非有限值：NaN/Inf 不写入（保持原值）。
    /// 回归旧缺陷：`clamp` 对 NaN 原样返回、`NaN as u32` 饱和为 0 → 静音；
    /// ReplayGain 的 NaN 则直达 DAC（末级 clamp 不拦 NaN）。
    #[test]
    fn volume_and_replay_gain_reject_non_finite() {
        let st = SharedState::default();

        // 音量：有限值写入，NaN/Inf 拒绝并保持原值。
        st.set_volume(0.5);
        assert!((st.volume() - 0.5).abs() < 1e-6);
        st.set_volume(f32::NAN);
        assert!((st.volume() - 0.5).abs() < 1e-6, "NaN 不应覆盖音量");
        st.set_volume(f32::INFINITY);
        assert!((st.volume() - 0.5).abs() < 1e-6, "Inf 不应覆盖音量");
        // 边界仍正常钳制：>1 钳到 1，<0 钳到 0。
        st.set_volume(2.0);
        assert!((st.volume() - 1.0).abs() < 1e-6);

        // ReplayGain：需开启开关才读得到增益值。
        st.set_replay_gain_enabled(true);
        st.set_replay_gain(2.0);
        assert!((st.replay_gain() - 2.0).abs() < 1e-6);
        st.set_replay_gain(f32::NAN);
        assert!((st.replay_gain() - 2.0).abs() < 1e-6, "NaN 不应覆盖增益");
        st.set_replay_gain(f32::NEG_INFINITY);
        assert!((st.replay_gain() - 2.0).abs() < 1e-6, "-Inf 不应覆盖增益");
        // 上限钳制仍生效。
        st.set_replay_gain(99.0);
        assert!((st.replay_gain() - 16.0).abs() < 1e-6, "超上限应钳到 16");
    }

    /// 末尾态标志往返：signal 置位、边沿信号消费后仍在（持续状态）、
    /// clear 复位——无时长曲目 EOF 后空格重播的判定基础。
    #[test]
    fn at_eof_state_roundtrip() {
        let st = SharedState::default();
        assert!(!st.at_eof(), "初始不在末尾态");
        st.signal_playback_finished();
        assert!(st.at_eof(), "结束信号应同时置末尾态");
        assert!(st.take_playback_finished(), "边沿信号可读");
        assert!(st.at_eof(), "边沿信号被消费后末尾态仍在（持续状态）");
        st.clear_at_eof();
        assert!(!st.at_eof(), "解码恢复应清除末尾态");
    }

    /// 槽位分配/释放往返（插件「插入↔拔出」的数据面语义）：
    /// 分配后占用置位；释放后占用清除、参数重置为默认，槽位可复用。
    #[test]
    fn eq_slot_alloc_free_roundtrip() {
        let st = SharedState::default();
        let (slot, params) = st.alloc_eq_slot().expect("首槽可分配");
        assert!(st.eq_slot_used(slot as usize));

        // 写入非默认值后释放：释放应重置为默认（0 dB、启用）。
        params.set_band(0, 6.0);
        params.set_enabled(false);
        st.free_eq_slot(slot);

        assert!(!st.eq_slot_used(slot as usize));
        assert_eq!(params.band(0), 0.0);
        assert!(params.enabled(), "释放后应回到默认启用");

        // 释放后应能重新分配到同一槽位。
        let (slot2, _) = st.alloc_eq_slot().expect("释放后可复用");
        assert_eq!(slot2, slot);
    }

    /// 压缩器槽位分配/释放往返（同均衡器）。
    #[test]
    fn comp_slot_alloc_free_roundtrip() {
        let st = SharedState::default();
        let (slot, params) = st.alloc_comp_slot().expect("首槽可分配");
        assert!(st.comp_slot_used(slot as usize));

        params.set_threshold(-10.0);
        params.set_ratio(8.0);
        params.set_enabled(false);
        st.free_comp_slot(slot);

        assert!(!st.comp_slot_used(slot as usize));
        assert_eq!(params.threshold(), -20.0);
        assert_eq!(params.ratio(), 4.0);
        assert!(params.enabled(), "释放后应回到默认启用");

        let (slot2, _) = st.alloc_comp_slot().expect("释放后可复用");
        assert_eq!(slot2, slot);
    }

    #[test]
    fn filter_slot_alloc_free_uses_independent_occupancy() {
        let st = SharedState::default();
        let (first, params) = st.alloc_filter_slot().expect("首个滤波槽位");
        let (second, _) = st.alloc_filter_slot().expect("第二个滤波槽位");
        assert_ne!(first, second, "分配不能落到同一槽位");
        params.set_enabled(false);
        st.free_filter_slot(first);
        assert!(!st.filter_slot_used(first as usize));
        assert!(!params.enabled(), "释放后参数应恢复默认关闭");
        let (reused, _) = st.alloc_filter_slot().expect("释放后可复用");
        assert_eq!(reused, first);
    }
}
