//! 移动端进程内 FFmpeg 工厂。
//!
//! C ABI 的不安全调用由 `tuneux-ffilayerx` 隔离；本模块只接收安全工厂函数，
//! 使 `corex` 继续保持零 unsafe。桌面平台的进程外后端不参与移动端构建。

use std::sync::OnceLock;

use super::decoder::{AudioParams, DecodeError, DecoderBackend};
pub(crate) use super::ffmpeg_common::is_ffmpeg_source;
use super::probe::ProbeTags;
use super::source::MediaSource;

/// 移动端 FFmpeg 后端工厂签名。
pub type MobileFfmpegFactory = fn(&MediaSource) -> Result<Box<dyn DecoderBackend>, DecodeError>;

static MOBILE_FFMPEG_FACTORY: OnceLock<MobileFfmpegFactory> = OnceLock::new();

/// 注册移动端进程内 FFmpeg 工厂；首次注册生效，后续调用保持幂等。
pub fn register_mobile_ffmpeg_factory(factory: MobileFfmpegFactory) -> bool {
    MOBILE_FFMPEG_FACTORY.set(factory).is_ok()
}

/// Android 旧名称的类型兼容别名。
pub type AndroidFfmpegFactory = MobileFfmpegFactory;

/// Android 旧名称的注册入口兼容包装。
pub fn register_android_ffmpeg_factory(factory: AndroidFfmpegFactory) -> bool {
    register_mobile_ffmpeg_factory(factory)
}

pub(crate) struct FfmpegBackend;

impl FfmpegBackend {
    pub(crate) fn open(source: &MediaSource) -> Result<Box<dyn DecoderBackend>, DecodeError> {
        let factory = MOBILE_FFMPEG_FACTORY.get().ok_or_else(|| {
            DecodeError::Unsupported("移动端 FFmpeg 动态库后端尚未注册".to_string())
        })?;
        factory(source)
    }
}

pub(crate) fn probe_sample_rate(source: &MediaSource) -> Option<u32> {
    FfmpegBackend::open(source)
        .ok()
        .and_then(|backend| backend.params().sample_rate)
}

pub(crate) fn probe_params(source: &MediaSource) -> Option<AudioParams> {
    FfmpegBackend::open(source)
        .ok()
        .map(|backend| backend.params().clone())
}

/// 移动端 FFmpeg 元数据工厂签名。
pub type MobileFfmpegMetadataFactory = fn(&MediaSource) -> Option<(AudioParams, ProbeTags)>;

static MOBILE_FFMPEG_METADATA_FACTORY: OnceLock<MobileFfmpegMetadataFactory> = OnceLock::new();

/// 注册移动端 FFmpeg 元数据工厂；首次注册生效，后续调用保持幂等。
pub fn register_mobile_ffmpeg_metadata_factory(factory: MobileFfmpegMetadataFactory) -> bool {
    MOBILE_FFMPEG_METADATA_FACTORY.set(factory).is_ok()
}

/// Android 旧名称的元数据工厂类型兼容别名。
pub type AndroidFfmpegMetadataFactory = MobileFfmpegMetadataFactory;

/// Android 旧名称的元数据注册入口兼容包装。
pub fn register_android_ffmpeg_metadata_factory(factory: AndroidFfmpegMetadataFactory) -> bool {
    register_mobile_ffmpeg_metadata_factory(factory)
}

pub(crate) fn probe_metadata(source: &MediaSource) -> Option<(AudioParams, ProbeTags)> {
    if !is_ffmpeg_source(source) || matches!(source.extension(), Some("dsf" | "dff")) {
        return None;
    }
    let factory = MOBILE_FFMPEG_METADATA_FACTORY.get()?;
    factory(source)
}
