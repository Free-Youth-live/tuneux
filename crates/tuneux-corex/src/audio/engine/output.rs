//! 平台音频输出边界。
//!
//! corex 统一产出交错 f32 PCM；平台实现负责建立输出流、协商设备参数和
//! 出口格式转换。回调工厂只在建流时调用一次，实时回调不跨越 FFI 控制面。

/// 平台消费的全缓冲 PCM 回调。
pub type OutputCallback = Box<dyn FnMut(&mut [f32]) + Send + 'static>;

/// 设备参数确定后创建回调；实际参数必须传入 `CallbackCtx`，不能在起播后偷换。
pub type OutputCallbackFactory = Box<dyn FnOnce(OutputConfig) -> OutputCallback + Send + 'static>;

/// corex 支持的出口样本格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputSampleFormat {
    /// 32 位浮点。
    F32,
    /// 16 位有符号整数。
    I16,
    /// 16 位无符号整数。
    U16,
}

impl OutputSampleFormat {
    /// `SharedState` 的紧凑存储代码。
    pub(crate) fn code(self) -> u8 {
        match self {
            Self::F32 => 0,
            Self::I16 => 1,
            Self::U16 => 2,
        }
    }

    /// 从存储代码恢复，未知值沿用历史默认 F32。
    pub(crate) fn from_code(code: u8) -> Self {
        match code {
            1 => Self::I16,
            2 => Self::U16,
            _ => Self::F32,
        }
    }
}

/// 一次输出流的请求参数或设备实际参数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutputConfig {
    /// 采样率 Hz。
    pub sample_rate: u32,
    /// 交错声道数。
    pub channels: u16,
    /// 出口样本格式。
    pub sample_format: OutputSampleFormat,
    /// 平台缓冲帧数；None 使用平台默认值。
    pub buffer_size: Option<u32>,
}

/// 一条已建立的输出流；生命周期由 corex 音频线程独占。
pub trait OutputStream {
    /// 设备实际接受的参数。
    fn config(&self) -> OutputConfig;
    /// 开始或恢复消费回调。
    fn play(&self) -> Result<(), String>;
    /// 暂停消费回调。
    fn pause(&self) -> Result<(), String>;
}

/// 可建流的输出设备。设备句柄可跨控制线程移动，流不强制 Send。
pub trait OutputDevice: Send {
    /// 稳定设备名，用于热切换检测。
    fn name(&self) -> Option<String>;
    /// 默认输出参数。
    fn default_output_config(&self) -> Result<OutputConfig, String>;
    /// 是否可以直接以指定采样率建流。
    fn supports_sample_rate(&self, sample_rate: u32) -> bool;
    /// 建立输出流。实现必须先确定实际参数，再调用回调工厂。
    fn build_output(
        &self,
        config: OutputConfig,
        callback: OutputCallbackFactory,
    ) -> Result<Box<dyn OutputStream>, String>;
}

/// 输出后端，负责默认设备发现与热切换后的重新获取。
pub trait OutputBackend: Send {
    /// 获取当前默认输出设备。
    fn default_device(&self) -> Result<Box<dyn OutputDevice>, String>;
}

#[cfg(not(target_env = "ohos"))]
mod cpal_output {
    use super::*;
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

    struct CpalBackend;

    struct CpalDevice(cpal::Device);

    struct CpalStream {
        stream: cpal::Stream,
        config: OutputConfig,
    }

    impl OutputStream for CpalStream {
        fn config(&self) -> OutputConfig {
            self.config
        }

        fn play(&self) -> Result<(), String> {
            self.stream.play().map_err(|e| e.to_string())
        }

        fn pause(&self) -> Result<(), String> {
            self.stream.pause().map_err(|e| e.to_string())
        }
    }

    fn convert_sample_format(format: cpal::SampleFormat) -> Option<OutputSampleFormat> {
        match format {
            cpal::SampleFormat::F32 => Some(OutputSampleFormat::F32),
            cpal::SampleFormat::I16 => Some(OutputSampleFormat::I16),
            cpal::SampleFormat::U16 => Some(OutputSampleFormat::U16),
            _ => None,
        }
    }

    fn cpal_config(config: OutputConfig) -> cpal::StreamConfig {
        cpal::StreamConfig {
            channels: config.channels,
            sample_rate: cpal::SampleRate(config.sample_rate),
            buffer_size: config.buffer_size.map_or_else(
                || {
                    if cfg!(target_os = "android") {
                        cpal::BufferSize::Fixed(4096)
                    } else {
                        cpal::BufferSize::Default
                    }
                },
                cpal::BufferSize::Fixed,
            ),
        }
    }

    fn converted<T: cpal::Sample>(
        data: &mut [T],
        scratch: &mut [f32],
        callback: &mut OutputCallback,
        convert: fn(f32) -> T,
    ) {
        if data.len() > scratch.len() {
            data.fill(T::EQUILIBRIUM);
            return;
        }
        callback(&mut scratch[..data.len()]);
        for (out, sample) in data.iter_mut().zip(scratch.iter()) {
            *out = convert(*sample);
        }
    }

    impl OutputDevice for CpalDevice {
        fn name(&self) -> Option<String> {
            DeviceTrait::name(&self.0).ok()
        }

        fn default_output_config(&self) -> Result<OutputConfig, String> {
            let supported = self.0.default_output_config().map_err(|e| e.to_string())?;
            let sample_format = convert_sample_format(supported.sample_format())
                .ok_or_else(|| "默认输出样本格式不受支持".to_string())?;
            let buffer_size = if cfg!(target_os = "android") {
                Some(4096)
            } else {
                None
            };
            Ok(OutputConfig {
                sample_rate: supported.sample_rate().0,
                channels: supported.channels(),
                sample_format,
                buffer_size,
            })
        }

        fn supports_sample_rate(&self, sample_rate: u32) -> bool {
            self.0
                .supported_output_configs()
                .map(|mut configs| {
                    configs.any(|c| {
                        sample_rate >= c.min_sample_rate().0 && sample_rate <= c.max_sample_rate().0
                    })
                })
                .unwrap_or(false)
        }

        fn build_output(
            &self,
            config: OutputConfig,
            callback: OutputCallbackFactory,
        ) -> Result<Box<dyn OutputStream>, String> {
            let native = cpal_config(config);
            let stream = match config.sample_format {
                OutputSampleFormat::F32 => {
                    let mut process = callback(config);
                    self.0.build_output_stream::<f32, _, _>(
                        &native,
                        move |data, _| process(data),
                        |_| {},
                        None,
                    )
                }
                OutputSampleFormat::I16 => {
                    let mut process = callback(config);
                    let mut scratch = vec![0.0; 65_536];
                    self.0.build_output_stream::<i16, _, _>(
                        &native,
                        move |data, _| {
                            converted(data, &mut scratch, &mut process, |v| {
                                (v * 32767.0).round() as i16
                            });
                        },
                        |_| {},
                        None,
                    )
                }
                OutputSampleFormat::U16 => {
                    let mut process = callback(config);
                    let mut scratch = vec![0.0; 65_536];
                    self.0.build_output_stream::<u16, _, _>(
                        &native,
                        move |data, _| {
                            converted(data, &mut scratch, &mut process, |v| {
                                ((v + 1.0) * 0.5 * 65535.0).round() as u16
                            });
                        },
                        |_| {},
                        None,
                    )
                }
            }
            .map_err(|e| e.to_string())?;
            Ok(Box::new(CpalStream { stream, config }))
        }
    }

    impl OutputBackend for CpalBackend {
        fn default_device(&self) -> Result<Box<dyn OutputDevice>, String> {
            cpal::default_host()
                .default_output_device()
                .map(|device| Box::new(CpalDevice(device)) as Box<dyn OutputDevice>)
                .ok_or_else(|| "找不到音频输出设备".to_string())
        }
    }

    pub(super) fn backend() -> Box<dyn OutputBackend> {
        Box::new(CpalBackend)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn output_format_code_roundtrip() {
            for format in [
                OutputSampleFormat::F32,
                OutputSampleFormat::I16,
                OutputSampleFormat::U16,
            ] {
                assert_eq!(OutputSampleFormat::from_code(format.code()), format);
            }
            assert_eq!(OutputSampleFormat::from_code(200), OutputSampleFormat::F32);
        }

        #[test]
        fn integer_conversion_matches_previous_output_contract() {
            let input = [-1.0, 0.0, 1.0];
            let mut callback: OutputCallback = Box::new(move |data| data.copy_from_slice(&input));
            let mut scratch = [0.0; 3];
            let mut signed = [0i16; 3];
            converted(&mut signed, &mut scratch, &mut callback, |v| {
                (v * 32767.0).round() as i16
            });
            assert_eq!(signed, [-32767, 0, 32767]);
            let mut unsigned = [0u16; 3];
            converted(&mut unsigned, &mut scratch, &mut callback, |v| {
                ((v + 1.0) * 0.5 * 65535.0).round() as u16
            });
            assert_eq!(unsigned, [0, 32768, 65535]);

            let mut too_large = [1i16; 2];
            converted(&mut too_large, &mut [], &mut callback, |v| v as i16);
            assert_eq!(too_large, [0, 0]);
        }
    }
}

#[cfg(not(target_env = "ohos"))]
pub(super) fn default_backend() -> Box<dyn OutputBackend> {
    cpal_output::backend()
}
