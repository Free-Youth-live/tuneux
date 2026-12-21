//! 300ms 滑窗 RMS、立体声相关性与样本削波统计。

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// 当前 300ms 滑窗的测量快照。
#[derive(Debug, Clone, Copy, Default)]
pub struct MeterSnapshot {
    /// 左声道 RMS（0.0 起；DSP 后可超过 1.0）。
    pub rms_left: f32,
    /// 右声道 RMS（0.0 起；DSP 后可超过 1.0）。
    pub rms_right: f32,
    /// 立体声相关系数（-1.0 反相到 +1.0 同相；静音为 0.0）。
    pub correlation: f32,
    /// 左声道累计满幅样本数。
    pub clip_left: u64,
    /// 右声道累计满幅样本数。
    pub clip_right: u64,
}

#[derive(Debug, Default, Clone, Copy)]
struct Energy {
    left: f64,
    right: f64,
    cross: f64,
    frames: u64,
}

pub(crate) struct WindowMeter {
    block_frames: usize,
    current: Energy,
    blocks: [Energy; 3],
    next_block: usize,
    clip_left: u64,
    clip_right: u64,
}

impl WindowMeter {
    pub(crate) fn new(sample_rate: u32) -> Self {
        Self {
            block_frames: (sample_rate as usize / 10).max(1),
            current: Energy::default(),
            blocks: [Energy::default(); 3],
            next_block: 0,
            clip_left: 0,
            clip_right: 0,
        }
    }

    pub(crate) fn reset(&mut self) {
        self.current = Energy::default();
        self.blocks = [Energy::default(); 3];
        self.next_block = 0;
        self.clip_left = 0;
        self.clip_right = 0;
    }

    pub(crate) fn push(&mut self, samples: &[f32], channels: usize) -> Option<(f32, f32, f32)> {
        let channels = channels.max(1);
        let mut result = None;
        for frame in samples.chunks_exact(channels) {
            let left = finite(frame[0]);
            let right = frame.get(1).copied().map(finite).unwrap_or(left);
            self.current.left += f64::from(left * left);
            self.current.right += f64::from(right * right);
            self.current.cross += f64::from(left * right);
            self.current.frames += 1;
            self.clip_left += u64::from(left.abs() >= 1.0);
            self.clip_right += u64::from(right.abs() >= 1.0);
            if self.current.frames as usize >= self.block_frames {
                result = self.finish_block();
            }
        }
        result
    }

    fn finish_block(&mut self) -> Option<(f32, f32, f32)> {
        self.blocks[self.next_block] = self.current;
        self.next_block = (self.next_block + 1) % self.blocks.len();
        self.current = Energy::default();
        let total = self
            .blocks
            .iter()
            .fold(Energy::default(), |mut total, block| {
                total.left += block.left;
                total.right += block.right;
                total.cross += block.cross;
                total.frames += block.frames;
                total
            });
        if total.frames == 0 {
            return Some((0.0, 0.0, 0.0));
        }
        let frames = total.frames as f64;
        let rms_left = (total.left / frames).sqrt() as f32;
        let rms_right = (total.right / frames).sqrt() as f32;
        let denominator = (total.left * total.right).sqrt();
        let correlation = if denominator > f64::EPSILON {
            (total.cross / denominator).clamp(-1.0, 1.0) as f32
        } else {
            0.0
        };
        Some((rms_left, rms_right, correlation))
    }

    pub(crate) fn take_clip_counts(&mut self) -> (u64, u64) {
        let counts = (self.clip_left, self.clip_right);
        self.clip_left = 0;
        self.clip_right = 0;
        counts
    }
}

fn finite(sample: f32) -> f32 {
    if sample.is_finite() {
        sample
    } else {
        0.0
    }
}

pub(super) struct MeterAtomics {
    pub rms_lr: [AtomicU32; 2],
    pub correlation: AtomicU32,
    pub clip_lr: [AtomicU64; 2],
}

impl MeterAtomics {
    pub fn new() -> Self {
        Self {
            rms_lr: [AtomicU32::new(0), AtomicU32::new(0)],
            correlation: AtomicU32::new(0),
            clip_lr: [AtomicU64::new(0), AtomicU64::new(0)],
        }
    }

    pub fn write(&self, left: f32, right: f32, correlation: f32, clips: (u64, u64)) {
        self.rms_lr[0].store(left.to_bits(), Ordering::Relaxed);
        self.rms_lr[1].store(right.to_bits(), Ordering::Relaxed);
        self.correlation
            .store(correlation.to_bits(), Ordering::Relaxed);
        self.clip_lr[0].fetch_add(clips.0, Ordering::Relaxed);
        self.clip_lr[1].fetch_add(clips.1, Ordering::Relaxed);
    }

    pub fn reset(&self) {
        self.rms_lr[0].store(0, Ordering::Relaxed);
        self.rms_lr[1].store(0, Ordering::Relaxed);
        self.correlation.store(0, Ordering::Relaxed);
        self.clip_lr[0].store(0, Ordering::Relaxed);
        self.clip_lr[1].store(0, Ordering::Relaxed);
    }

    pub fn read(&self) -> MeterSnapshot {
        MeterSnapshot {
            rms_left: f32::from_bits(self.rms_lr[0].load(Ordering::Relaxed)),
            rms_right: f32::from_bits(self.rms_lr[1].load(Ordering::Relaxed)),
            correlation: f32::from_bits(self.correlation.load(Ordering::Relaxed)),
            clip_left: self.clip_lr[0].load(Ordering::Relaxed),
            clip_right: self.clip_lr[1].load(Ordering::Relaxed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constant_signal_has_exact_rms_and_positive_correlation() {
        let mut meter = WindowMeter::new(1000);
        let samples = vec![0.5f32; 600];
        let mut result = None;
        for chunk in samples.chunks(200) {
            result = meter.push(chunk, 2);
        }
        let (left, right, correlation) = result.expect("应完成窗口");
        assert!((left - 0.5).abs() < 1e-6);
        assert!((right - 0.5).abs() < 1e-6);
        assert!((correlation - 1.0).abs() < 1e-6);
    }

    #[test]
    fn sliding_window_uses_only_the_latest_three_blocks() {
        let mut meter = WindowMeter::new(1000);
        let _ = meter.push(&[0.5f32; 600], 2);
        let (left, right, _) = meter.push(&[0.0f32; 200], 2).expect("应完成窗口");
        let expected = (0.25f32 * 2.0 / 3.0).sqrt();
        assert!((left - expected).abs() < 1e-6);
        assert!((right - expected).abs() < 1e-6);
        let (left, right, correlation) = meter.push(&[0.0f32; 400], 2).expect("应完成窗口");
        assert_eq!((left, right, correlation), (0.0, 0.0, 0.0));
    }

    #[test]
    fn large_callback_counts_every_frame_and_multiple_blocks() {
        let mut meter = WindowMeter::new(1000);
        let samples = vec![1.0f32; 600];
        let (left, right, correlation) = meter.push(&samples, 2).expect("应完成窗口");
        assert_eq!((left, right, correlation), (1.0, 1.0, 1.0));
        assert_eq!(meter.take_clip_counts(), (300, 300));
    }

    #[test]
    fn inverted_channels_have_negative_correlation() {
        let mut meter = WindowMeter::new(1000);
        let samples: Vec<f32> = (0..200)
            .map(|index| if index % 2 == 0 { 0.5 } else { -0.5 })
            .collect();
        let (_, _, correlation) = meter.push(&samples, 2).expect("应完成窗口");
        assert!((correlation + 1.0).abs() < 1e-6);
    }

    #[test]
    fn clips_and_non_finite_values_are_counted_safely() {
        let mut meter = WindowMeter::new(1000);
        let samples = [1.0, -1.0, 0.5, f32::NAN, f32::INFINITY, 0.0];
        let _ = meter.push(&samples, 2);
        assert_eq!(meter.take_clip_counts(), (1, 1));
        assert_eq!(meter.take_clip_counts(), (0, 0));
    }

    #[test]
    fn reset_clears_window_and_clip_counts() {
        let mut meter = WindowMeter::new(1000);
        let _ = meter.push(&[1.0; 200], 2);
        meter.reset();
        assert_eq!(meter.take_clip_counts(), (0, 0));
        assert_eq!(meter.push(&[0.0; 200], 2), Some((0.0, 0.0, 0.0)));
    }
}
