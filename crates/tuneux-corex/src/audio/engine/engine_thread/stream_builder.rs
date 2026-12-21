//! 输出流构建与实时回调。
//!
//! 平台设备经 [`OutputDevice`] 接入；本模块只负责环形缓冲、统一 f32 DSP、
//! 频谱和播放时钟。平台出口格式转换不进入内核数据面。

use std::sync::Arc;
use std::time::Duration;

use crossbeam_channel::Sender;
use ringbuf::{traits::*, HeapCons, HeapProd, HeapRb};

use super::super::compressor::CompressorEffect;
use super::super::equalizer::EqEffect;
use super::super::filter::FilterEffect;
use super::super::meter::WindowMeter;
use super::super::output::{
    OutputCallback, OutputConfig, OutputDevice, OutputSampleFormat, OutputStream,
};
use super::super::playback_medium::MediumEffects;
use super::super::spectrum;
use super::super::{DecoderCmd, SharedState};
use super::sample_utils::{accumulate_peak, accumulate_spectrum};

const RING_SECONDS: usize = 2;

pub(super) fn ring_capacity(sample_rate: u32, channels: usize) -> usize {
    (sample_rate.max(1) as usize * channels.max(1) * RING_SECONDS).max(4096)
}

fn level_window_frames(sample_rate: u32) -> u64 {
    ((sample_rate.max(1) as u64 * 10) / 1000).max(1)
}

/// 查询设备是否支持指定采样率。
pub(super) fn sample_rate_supported(device: &dyn OutputDevice, rate: u32) -> bool {
    device.supports_sample_rate(rate)
}

/// 重建 ringbuf + Stream（用于采样率切换 / 设备热切换）。
pub(super) fn rebuild_stream(
    device: &dyn OutputDevice,
    sample_rate: u32,
    channels: u16,
    sample_format: OutputSampleFormat,
    state: &Arc<SharedState>,
) -> Option<(Box<dyn OutputStream>, HeapProd<f32>)> {
    let ring = HeapRb::<f32>::new(ring_capacity(sample_rate, channels as usize));
    let (producer, consumer) = ring.split();
    let config = OutputConfig {
        sample_rate,
        channels,
        sample_format,
        buffer_size: None,
    };
    match build_stream(device, config, consumer, Arc::clone(state)) {
        Ok(stream) => {
            let actual = stream.config();
            state.set_stream_channels(actual.channels as u32);
            state.set_stream_format_code(actual.sample_format.code());
            state.set_stream_sample_rate(actual.sample_rate);
            Some((stream, producer))
        }
        Err(error) => {
            state.set_last_error(format!("创建输出流失败：{error}"));
            None
        }
    }
}

/// 播放前的「原生采样率直通 + 流重建（含失败回退）」。
pub(super) fn switch_stream_for_playback(
    source: &crate::audio::MediaSource,
    device: &dyn OutputDevice,
    device_sample_rate: u32,
    stream: &mut Option<Box<dyn OutputStream>>,
    current_stream_sr: &mut u32,
    dec_cmd_tx: &Sender<DecoderCmd>,
    state: &Arc<SharedState>,
) {
    switch_stream_for_playback_inner(
        source,
        device,
        device_sample_rate,
        stream,
        current_stream_sr,
        dec_cmd_tx,
        state,
        false,
    );
}

/// InvalidState 恢复必须强制替换失效流，即使目标采样率没有变化。
pub(super) fn rebuild_stream_for_retry(
    source: &crate::audio::MediaSource,
    device: &dyn OutputDevice,
    device_sample_rate: u32,
    stream: &mut Option<Box<dyn OutputStream>>,
    current_stream_sr: &mut u32,
    dec_cmd_tx: &Sender<DecoderCmd>,
    state: &Arc<SharedState>,
) {
    switch_stream_for_playback_inner(
        source,
        device,
        device_sample_rate,
        stream,
        current_stream_sr,
        dec_cmd_tx,
        state,
        true,
    );
}

#[allow(clippy::too_many_arguments)]
fn switch_stream_for_playback_inner(
    source: &crate::audio::MediaSource,
    device: &dyn OutputDevice,
    device_sample_rate: u32,
    stream: &mut Option<Box<dyn OutputStream>>,
    current_stream_sr: &mut u32,
    dec_cmd_tx: &Sender<DecoderCmd>,
    state: &Arc<SharedState>,
    force_rebuild: bool,
) {
    let started_at = std::time::Instant::now();
    state.diagnostic_log("stream_switch_begin", &format!("{source:?}"));
    let channels = state.stream_channels().max(1) as u16;
    let sample_format = OutputSampleFormat::from_code(state.stream_format_code());
    let (target_sr, want_bitstream) =
        match crate::audio::codec::decoder::probe_sample_rate_source(source) {
            Some(sr) if sample_rate_supported(device, sr) => (sr, true),
            _ => (*current_stream_sr, false),
        };

    if force_rebuild || target_sr != *current_stream_sr || stream.is_none() {
        let _ = dec_cmd_tx.send(DecoderCmd::Stop);
        std::thread::sleep(Duration::from_millis(30));
        stream.take();
        match rebuild_stream(device, target_sr, channels, sample_format, state) {
            Some((new_stream, new_prod)) => {
                let _ = dec_cmd_tx.send(DecoderCmd::NewProducer(new_prod));
                *current_stream_sr = new_stream.config().sample_rate;
                *stream = Some(new_stream);
            }
            None => {
                *stream =
                    rebuild_stream(device, device_sample_rate, channels, sample_format, state).map(
                        |(s, p)| {
                            let _ = dec_cmd_tx.send(DecoderCmd::NewProducer(p));
                            *current_stream_sr = s.config().sample_rate;
                            s
                        },
                    );
                if stream.is_none() {
                    state.set_last_error("音频设备不可用：重建输出流失败，已保持静音".to_string());
                }
            }
        }
        if let Some(s) = stream.as_ref() {
            let _ = s.pause();
        }
    }

    let final_bitstream = want_bitstream && *current_stream_sr == target_sr;
    state.set_bitstream(final_bitstream);
    state.diagnostic_log(
        "stream_switch_done",
        &format!(
            "target_sr={target_sr} bitstream={final_bitstream} elapsed_ms={}",
            started_at.elapsed().as_millis()
        ),
    );
}

/// 实时回调管线状态。所有缓冲在建流时预分配，回调内不做堆分配和锁操作。
struct CallbackCtx {
    consumer: HeapCons<f32>,
    state: Arc<SharedState>,
    stream_channels: usize,
    stream_sample_rate: u32,
    level_window_frames: u64,
    last_flush: u64,
    window_frames: u64,
    window_peak_l: f32,
    window_peak_r: f32,
    meter: WindowMeter,
    l_buf: [f32; spectrum::FFT_SIZE_FOR_BUF],
    r_buf: [f32; spectrum::FFT_SIZE_FOR_BUF],
    buf_idx: usize,
    fft_planner: rustfft::FftPlanner<f32>,
    fft_buf_l: Box<[rustfft::num_complex::Complex<f32>]>,
    fft_buf_r: Box<[rustfft::num_complex::Complex<f32>]>,
    fft_plan_scratch_l: Box<[rustfft::num_complex::Complex<f32>]>,
    fft_plan_scratch_r: Box<[rustfft::num_complex::Complex<f32>]>,
    medium_effects: MediumEffects,
    eq_effects: [EqEffect; super::super::equalizer::EQ_SLOTS],
    comp_effects: [CompressorEffect; super::super::compressor::COMP_SLOTS],
    filter_effects: [FilterEffect; super::super::filter::FILTER_SLOTS],
    gain_smooth: f32,
    gain_coef: f32,
}

impl CallbackCtx {
    fn new(
        consumer: HeapCons<f32>,
        state: Arc<SharedState>,
        stream_sample_rate: u32,
        stream_channels: usize,
    ) -> Self {
        use rustfft::num_complex::Complex;
        // 新环在创建时必然为空，不需要再清一次。记住创建时的世代，
        // 防止旧流已完成的清环确认放行后，新流首回调又清掉新曲数据。
        let last_flush = state.flush_epoch();
        // 新流可能先于首回调暂停；立即确认当前空环，避免解码线程无谓等待约 1 秒。
        state.ack_flush();
        state.reset_metering();
        Self {
            consumer,
            state,
            stream_channels,
            stream_sample_rate,
            level_window_frames: level_window_frames(stream_sample_rate),
            last_flush,
            window_frames: 0,
            window_peak_l: 0.0,
            window_peak_r: 0.0,
            meter: WindowMeter::new(stream_sample_rate),
            l_buf: [0.0; spectrum::FFT_SIZE_FOR_BUF],
            r_buf: [0.0; spectrum::FFT_SIZE_FOR_BUF],
            buf_idx: 0,
            fft_planner: {
                let mut p = rustfft::FftPlanner::<f32>::new();
                let _ = p.plan_fft_forward(spectrum::FFT_SIZE);
                p
            },
            fft_buf_l: vec![Complex::new(0.0, 0.0); spectrum::FFT_SIZE_FOR_BUF].into_boxed_slice(),
            fft_buf_r: vec![Complex::new(0.0, 0.0); spectrum::FFT_SIZE_FOR_BUF].into_boxed_slice(),
            fft_plan_scratch_l: vec![Complex::new(0.0, 0.0); spectrum::FFT_SIZE_FOR_BUF]
                .into_boxed_slice(),
            fft_plan_scratch_r: vec![Complex::new(0.0, 0.0); spectrum::FFT_SIZE_FOR_BUF]
                .into_boxed_slice(),
            medium_effects: MediumEffects::default(),
            eq_effects: std::array::from_fn(|_| EqEffect::default()),
            filter_effects: std::array::from_fn(|_| FilterEffect::default()),
            comp_effects: std::array::from_fn(|_| CompressorEffect::default()),
            gain_smooth: 0.0,
            gain_coef: {
                let sr = stream_sample_rate.max(1) as f32;
                1.0 - (-1.0 / (sr * 0.005)).exp()
            },
        }
    }

    fn process_f32(&mut self, data: &mut [f32]) {
        let stream_channels = self.stream_channels;
        let stream_sample_rate = self.stream_sample_rate;

        let cur_epoch = self.state.flush_epoch();
        if cur_epoch != self.last_flush {
            self.consumer.clear();
            self.last_flush = cur_epoch;
            self.state.ack_flush();
            self.window_frames = 0;
            self.window_peak_l = 0.0;
            self.window_peak_r = 0.0;
            self.meter.reset();
            self.state.reset_metering();
            self.l_buf.fill(0.0);
            self.r_buf.fill(0.0);
            self.buf_idx = 0;
            self.gain_smooth = 0.0;
            self.medium_effects.reset();
            for e in &mut self.eq_effects {
                e.reset();
            }
            for c in &mut self.comp_effects {
                c.reset();
            }
            for f in &mut self.filter_effects {
                f.reset();
            }
        }

        let n = self.consumer.pop_slice(data);
        if n == 0 && self.state.is_playing() && !self.state.at_eof() {
            self.state
                .note_underrun((data.len() / stream_channels.max(1)) as u64);
        }
        let rg = self.state.replay_gain();
        for s in data[..n].iter_mut() {
            *s *= rg;
        }
        self.medium_effects.apply(
            self.state.medium(),
            &mut data[..n],
            stream_channels.max(1),
            stream_sample_rate,
        );
        for (i, e) in self.eq_effects.iter_mut().enumerate() {
            if self.state.eq_slot_used(i) {
                e.process(
                    &mut data[..n],
                    stream_channels.max(1),
                    stream_sample_rate,
                    self.state.eq_slot(i),
                );
            }
        }
        for (i, c) in self.comp_effects.iter_mut().enumerate() {
            if self.state.comp_slot_used(i) {
                c.process(
                    &mut data[..n],
                    stream_channels.max(1),
                    stream_sample_rate,
                    self.state.comp_slot(i),
                );
            }
        }
        for (i, f) in self.filter_effects.iter_mut().enumerate() {
            if self.state.filter_slot_used(i) && self.state.filter_slot(i).enabled() {
                f.process(
                    &mut data[..n],
                    stream_channels.max(1),
                    stream_sample_rate,
                    self.state.filter_slot(i),
                );
            }
        }

        if let Some((left, right, correlation)) = self.meter.push(&data[..n], stream_channels) {
            let clips = self.meter.take_clip_counts();
            self.state.set_metering(left, right, correlation, clips);
        }

        accumulate_peak(
            &data[..n],
            stream_channels,
            &mut self.window_peak_l,
            &mut self.window_peak_r,
        );

        let vol = self.state.volume();
        let coef = self.gain_coef;
        let mut gs = self.gain_smooth;
        for s in data[..n].iter_mut() {
            gs += (vol - gs) * coef;
            let sample = *s * gs;
            *s = if sample.is_finite() {
                sample.clamp(-1.0, 1.0)
            } else {
                0.0
            };
        }
        self.gain_smooth = gs;
        for s in data[n..].iter_mut() {
            *s = 0.0;
        }
        let frames = (n / stream_channels.max(1)) as u64;
        self.state.add_frames(frames);

        accumulate_spectrum(
            &data[..n],
            stream_channels,
            &mut self.buf_idx,
            &mut self.l_buf,
            &mut self.r_buf,
        );

        self.window_frames += frames;
        if self.window_frames >= self.level_window_frames {
            self.state
                .set_level_lr(self.window_peak_l.min(1.0), self.window_peak_r.min(1.0));
            let mut l_sorted = [0.0f32; spectrum::FFT_SIZE_FOR_BUF];
            let mut r_sorted = [0.0f32; spectrum::FFT_SIZE_FOR_BUF];
            for i in 0..spectrum::FFT_SIZE_FOR_BUF {
                l_sorted[i] = self.l_buf[(self.buf_idx + i) % spectrum::FFT_SIZE_FOR_BUF];
                r_sorted[i] = self.r_buf[(self.buf_idx + i) % spectrum::FFT_SIZE_FOR_BUF];
            }
            let bands_l = spectrum::compute_spectrum_bands(
                &l_sorted,
                stream_sample_rate,
                &mut self.fft_planner,
                &mut self.fft_buf_l,
                &mut self.fft_plan_scratch_l,
            );
            let bands_r = spectrum::compute_spectrum_bands(
                &r_sorted,
                stream_sample_rate,
                &mut self.fft_planner,
                &mut self.fft_buf_r,
                &mut self.fft_plan_scratch_r,
            );
            self.state.set_spectrum_lr(&bands_l, &bands_r);

            let step = spectrum::FFT_SIZE_FOR_BUF / spectrum::WAVEFORM_LEN;
            let mut wf_l = [0.0f32; spectrum::WAVEFORM_LEN];
            let mut wf_r = [0.0f32; spectrum::WAVEFORM_LEN];
            for i in 0..spectrum::WAVEFORM_LEN {
                wf_l[i] = l_sorted[i * step];
                wf_r[i] = r_sorted[i * step];
            }
            self.state.set_waveform_lr(&wf_l, &wf_r);

            self.window_frames = 0;
            self.window_peak_l = 0.0;
            self.window_peak_r = 0.0;
        }
    }
}

/// 建输出流并接线统一 f32 回调。
pub(super) fn build_stream(
    device: &dyn OutputDevice,
    config: OutputConfig,
    consumer: HeapCons<f32>,
    state: Arc<SharedState>,
) -> Result<Box<dyn OutputStream>, String> {
    let callback = Box::new(move |actual: OutputConfig| {
        let mut ctx = CallbackCtx::new(
            consumer,
            state,
            actual.sample_rate,
            actual.channels as usize,
        );
        Box::new(move |data: &mut [f32]| ctx.process_f32(data)) as OutputCallback
    });
    device.build_output(config, callback)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn high_sample_rates_keep_realtime_work_and_buffer_duration_stable() {
        assert_eq!(level_window_frames(48_000), 480);
        assert_eq!(level_window_frames(44_100), 441);
        assert_eq!(level_window_frames(192_000), 1920);
        assert_eq!(ring_capacity(48_000, 2), 192_000);
        assert_eq!(ring_capacity(192_000, 2), 768_000);
    }

    #[test]
    fn callback_pipeline_applies_volume_and_silence_tail() {
        let ring = HeapRb::<f32>::new(4096);
        let (mut prod, cons) = ring.split();
        let state = Arc::new(SharedState::default());
        state.set_volume(0.5);
        for _ in 0..512 {
            let _ = prod.push_slice(&[1.0, -1.0, 0.5, 1.0]);
        }
        let _ = prod.push_slice(&[1.0, -1.0, 0.5]);
        let mut ctx = CallbackCtx::new(cons, state, 48000, 2);
        let mut out = [9.0f32; 8];
        for _ in 0..256 {
            ctx.process_f32(&mut out);
        }
        ctx.process_f32(&mut out);
        assert!((out[0] - 0.5).abs() < 0.01, "out[0]={}", out[0]);
        assert!((out[1] + 0.5).abs() < 0.01, "out[1]={}", out[1]);
        assert!((out[2] - 0.25).abs() < 0.01, "out[2]={}", out[2]);
        assert!(out[3..].iter().all(|&s| s == 0.0));
    }

    #[test]
    fn callback_pipeline_replaces_non_finite_samples_with_silence() {
        let ring = HeapRb::<f32>::new(16);
        let (mut prod, cons) = ring.split();
        let state = Arc::new(SharedState::default());
        state.set_volume(1.0);
        let _ = prod.push_slice(&[f32::NAN, f32::INFINITY, 0.25, -0.25]);
        let mut ctx = CallbackCtx::new(cons, state, 48_000, 2);
        let mut out = [1.0f32; 4];
        ctx.process_f32(&mut out);
        assert!(out.iter().all(|s| s.is_finite()));
        assert_eq!(out, [0.0, 0.0, out[2], out[3]]);
        assert!(out[2].abs() < 0.01 && out[3].abs() < 0.01);
    }

    #[test]
    fn fresh_stream_acknowledges_empty_ring_without_callback() {
        let state = Arc::new(SharedState::default());
        state.bump_flush();
        assert!(!state.flush_acked());
        let ring = HeapRb::<f32>::new(8);
        let (_prod, cons) = ring.split();
        let _ctx = CallbackCtx::new(cons, state.clone(), 48_000, 2);
        assert!(state.flush_acked(), "新空环不得等首回调才确认");
    }

    #[test]
    fn fresh_stream_does_not_clear_new_track_samples() {
        let state = Arc::new(SharedState::default());
        state.set_volume(1.0);
        // 模拟旧流已经完成本世代的清环确认，随后才创建新环。
        state.bump_flush();
        state.ack_flush();
        let ring = HeapRb::<f32>::new(8);
        let (mut prod, cons) = ring.split();
        let samples = [0.25f32; 4];
        let _ = prod.push_slice(&samples);
        let mut ctx = CallbackCtx::new(cons, state, 48_000, 2);
        ctx.gain_smooth = 1.0;
        let mut out = [0.0f32; 4];
        ctx.process_f32(&mut out);
        assert_eq!(out, samples, "新流首回调不得清空已就位的新曲样本");
    }
}
