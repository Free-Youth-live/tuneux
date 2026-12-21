//! # 音频引擎模块集合
//!
//! 内部分两层：
//!
//! - codec/：纯解码（字节解析 + 文件/进程 IO），零线程、零 cpal、零 DSP；
//! - engine/：实时线程 + DSP + 分析（平台输出回调、频谱、EQ、压缩、介质）。
//!
//! 分层纪律：codec 不依赖 engine（方向断言由 发布前检查与单测守护）；
//! engine 仅经 codec 的窄腰（AudioParams / DecodeError /
//! DecoderBackend / open_backend / probe_sample_rate）使用解码能力。

pub(crate) mod codec;
pub(crate) mod engine;

// —— lib.rs 公共白名单的唯一中继（audio 是唯一可见的中间层）——
pub use codec::decoder::{
    open_backend_source, probe_sample_rate_source, AudioParams, KNOWN_AUDIO_EXTS,
};
#[cfg(any(target_os = "android", target_os = "ios"))]
pub use codec::decoder::{DecodeError, DecoderBackend};
#[cfg(any(target_os = "android", target_os = "ios"))]
pub use codec::ffmpeg::{
    register_android_ffmpeg_factory, register_android_ffmpeg_metadata_factory,
    register_mobile_ffmpeg_factory, register_mobile_ffmpeg_metadata_factory, AndroidFfmpegFactory,
    AndroidFfmpegMetadataFactory, MobileFfmpegFactory, MobileFfmpegMetadataFactory,
};
pub use codec::probe::{probe_metadata, probe_metadata_source, ProbeTags};
pub use codec::source::{MediaSource, ReadSeek};
pub use engine::compressor::{
    CompressorParams, COMP_ATTACK_MAX_MS, COMP_ATTACK_MIN_MS, COMP_MAKEUP_MAX_DB,
    COMP_MAKEUP_MIN_DB, COMP_RATIO_MAX, COMP_RATIO_MIN, COMP_RELEASE_MAX_MS, COMP_RELEASE_MIN_MS,
    COMP_SLOTS, COMP_THRESHOLD_MAX_DB, COMP_THRESHOLD_MIN_DB,
};
pub use engine::equalizer::{
    EqParams, EQ_BANDS, EQ_FREQS, EQ_GAIN_MAX_DB, EQ_GAIN_MIN_DB, EQ_SLOTS,
};
pub use engine::filter::{FilterParams, FILTER_SLOTS};
pub use engine::meter::MeterSnapshot;
pub use engine::output::{
    OutputBackend, OutputCallback, OutputCallbackFactory, OutputConfig, OutputDevice,
    OutputSampleFormat, OutputStream,
};
pub use engine::playback_medium::PlaybackMedium;
pub use engine::spectrum;
pub use engine::{AudioCmd, Engine, PlaybackStatus, PreloadTarget};
