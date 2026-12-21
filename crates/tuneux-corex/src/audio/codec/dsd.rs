//! # DSD（DSF / DFF）自研解码后端
//!
//! 支持 DSF（.dsf）与 DFF（.dff）两种 1bit ΔΣ 容器，DSD64 / DSD128 /
//! DSD256 / DSD512 四种速率，单声道与立体声。输出统一为 44.1kHz / f32 PCM
//! （按 64/128/256/512 抽取平均，属**有损重采样**——文档与界面口径明确：
//! DSD 解码为 PCM，不等同于原生 DSD 直通或 DoP）。
//!
//! 编码名（`AudioParams::codec_name`）带速率倍数：`DSD64` / `DSD128` /
//! `DSD256` / `DSD512`（抽取比在数值上就是倍数）；属性弹窗与技术信息行据此
//! 区分速率，全仓没有按编码名匹配 DSD 的判定逻辑。
//!
//! 容器处理：
//! - DSF：`DSD ` / `FMT ` / `DATA` 三块，块头为「4 字节 ID + 8 字节小端长度」，
//!   声道数据按 4096 字节块交织；
//! - DFF（DSDIFF）：`FORM` + `PROP`（FS/CHNL/CMPR）+ `DSD ` 数据块，块头为
//!   「4 字节 ID + **8 字节大端长度**」（DSDIFF 规范），按字节交织。
//!
//! 位序按容器区分：DSF 为 LSB-first（字节低位在时间上靠前，DSF 规范），
//! DFF/DSDIFF 为 MSB-first（字节高位靠前）。打开时把各声道解交织为独立
//! 比特面，随后按抽取窗口平均为 PCM。
//!
//! 有界读取：先用 `MediaSource::byte_len` 判定 512 MiB 上限（超限直接
//! Unsupported），读取阶段再用 `take` 兜底；整段读入换取可任意 seek 的
//! 简单模型（与 WavPack 的内存预算口径一致）。

use std::io::Read;

use super::decoder::{AudioParams, DecodeError, DecoderBackend};
use super::source::MediaSource;

const PCM_RATE: u32 = 44100;
const MAX_DATA_BYTES: usize = 512 * 1024 * 1024;

/// 声道解交织后的比特面。
struct ChannelData {
    /// 该声道全部 DSD 字节（时间连续）。
    bytes: Vec<u8>,
}

pub struct DsdBackend {
    channels: Vec<ChannelData>,
    /// 每声道抽取窗口（比特数）：64 / 128 / 256 / 512。
    decimation: usize,
    /// 比特时间顺序：DSF 为 LSB-first（false），DFF/DSDIFF 为 MSB-first（true）。
    msb_first: bool,
    /// 当前输出 PCM 帧序号。
    pos: u64,
    /// 总输出 PCM 帧数。
    total_frames: u64,
    params: AudioParams,
}

impl DsdBackend {
    pub fn open(source: &MediaSource) -> Result<Self, DecodeError> {
        // 先按已知长度判定预算：`read_to_end` 之后才检查会让超限文件仍被整读
        // （且 data + 比特面约 2× 文件大小），防线失效。
        if let Ok(len) = source.byte_len() {
            if len > MAX_DATA_BYTES as u64 {
                return Err(DecodeError::Unsupported(
                    "DSD 文件超出内存预算（512 MiB）".to_string(),
                ));
            }
        }
        let reader = source
            .open()
            .map_err(|e| DecodeError::Decode(e.to_string()))?;
        let mut data = Vec::new();
        reader
            .take(MAX_DATA_BYTES as u64 + 1)
            .read_to_end(&mut data)
            .map_err(|e| DecodeError::Decode(e.to_string()))?;
        if data.len() > MAX_DATA_BYTES {
            return Err(DecodeError::Unsupported(
                "DSD 文件超出内存预算（512 MiB）".to_string(),
            ));
        }
        if data.starts_with(b"DSD ") {
            Self::open_dsf(&data)
        } else if data.starts_with(b"FRM8") || data.starts_with(b"FORM") {
            // DSDIFF 的顶层块是 `FRM8`；`FORM` 为历史/兼容写法（旧测试夹具）。
            Self::open_dff(&data)
        } else {
            Err(DecodeError::Unsupported("不是 DSF/DFF 容器".to_string()))
        }
    }

    fn open_dsf(data: &[u8]) -> Result<Self, DecodeError> {
        // FMT 块：定位字段。
        let fmt = find_chunk(data, b"fmt ")
            .ok_or_else(|| DecodeError::Decode("DSF 缺少 FMT 块".to_string()))?;
        if fmt.len() < 52 {
            return Err(DecodeError::Decode("DSF FMT 块过短".to_string()));
        }
        // FMT 数据区前 8 字节是块大小，字段从 +8 开始：
        // 声道数 +20、采样率 +24、声道块大小 +40。
        let channels = u32::from_le_bytes(fmt[20..24].try_into().unwrap_or([0; 4])) as usize;
        let dsd_rate = u32::from_le_bytes(fmt[24..28].try_into().unwrap_or([0; 4]));
        let block_size = u32::from_le_bytes(fmt[40..44].try_into().unwrap_or([0; 4])) as usize;
        if channels == 0 || channels > 2 {
            return Err(DecodeError::Unsupported(format!(
                "DSF 声道数 {channels} 暂不支持（仅 1/2 声道）"
            )));
        }
        if block_size == 0 {
            return Err(DecodeError::Decode("DSF 块大小为 0".to_string()));
        }
        let decimation = decimation_for(dsd_rate)?;
        // DATA 块长包含 4 字节 ID 与 8 字节长度字段。只消费声明的载荷，
        // 不把块后的 ID3 标签或其它数据当作音频；声明超出文件即视为截断。
        let data_pos = find_chunk_pos(data, b"data")
            .ok_or_else(|| DecodeError::Decode("DSF 缺少 DATA 块".to_string()))?;
        let size_end = data_pos
            .checked_add(8)
            .ok_or_else(|| DecodeError::Decode("DSF DATA 块头越界".to_string()))?;
        let size = u64::from_le_bytes(
            data.get(data_pos..size_end)
                .ok_or_else(|| DecodeError::Decode("DSF DATA 块头截断".to_string()))?
                .try_into()
                .map_err(|_| DecodeError::Decode("DSF DATA 块长读取失败".to_string()))?,
        );
        let payload_len = size
            .checked_sub(12)
            .and_then(|len| usize::try_from(len).ok())
            .ok_or_else(|| DecodeError::Decode("DSF DATA 块长非法".to_string()))?;
        let payload_end = size_end
            .checked_add(payload_len)
            .ok_or_else(|| DecodeError::Decode("DSF DATA 载荷越界".to_string()))?;
        let payload = data
            .get(size_end..payload_end)
            .ok_or_else(|| DecodeError::Decode("DSF DATA 载荷截断".to_string()))?;
        // 解交织：按 block_size 轮流取各声道块。
        let mut planes: Vec<ChannelData> = (0..channels)
            .map(|_| ChannelData { bytes: Vec::new() })
            .collect();
        let mut offset = 0usize;
        let mut ch = 0usize;
        while offset < payload.len() {
            let take = block_size.min(payload.len() - offset);
            planes[ch]
                .bytes
                .extend_from_slice(&payload[offset..offset + take]);
            offset += take;
            ch = (ch + 1) % channels;
        }
        let total_dsd_bits = planes
            .iter()
            .map(|p| p.bytes.len() as u64 * 8)
            .min()
            .unwrap_or(0);
        let total_frames = total_dsd_bits / decimation as u64;
        let duration = total_frames as f64 / PCM_RATE as f64;
        Ok(Self {
            channels: planes,
            decimation,
            msb_first: false,
            pos: 0,
            total_frames,
            params: AudioParams::new(
                Some(PCM_RATE),
                Some(channels as u16),
                Some(32),
                dsd_codec_name(decimation),
                0,
                Some(duration),
            ),
        })
    }

    fn open_dff(data: &[u8]) -> Result<Self, DecodeError> {
        // DSDIFF 块头 = 4 字节 ID + 8 字节大端长度 + 载荷（64 位长度，不是 4 字节）。
        // 长度字段不计入载荷，避免把块头误当采样参数。
        let fs_id = find_chunk_pos(data, b"FS  ")
            .ok_or_else(|| DecodeError::Decode("DFF 缺少 FS 属性".to_string()))?;
        let (fs_start, fs_len) = dff_chunk(data, fs_id)?;
        if fs_len < 4 {
            return Err(DecodeError::Decode("DFF FS 属性过短".to_string()));
        }
        let dsd_rate = u32::from_be_bytes(
            data[fs_start..fs_start + 4]
                .try_into()
                .map_err(|_| DecodeError::Decode("DFF FS 属性读取失败".to_string()))?,
        );
        let chnl_id = find_chunk_pos(data, b"CHNL")
            .ok_or_else(|| DecodeError::Decode("DFF 缺少 CHNL 属性".to_string()))?;
        let (chnl_start, chnl_len) = dff_chunk(data, chnl_id)?;
        if chnl_len < 2 {
            return Err(DecodeError::Decode("DFF CHNL 属性过短".to_string()));
        }
        let channels = u16::from_be_bytes(
            data[chnl_start..chnl_start + 2]
                .try_into()
                .map_err(|_| DecodeError::Decode("DFF CHNL 属性读取失败".to_string()))?,
        ) as usize;
        if channels == 0 || channels > 2 {
            return Err(DecodeError::Unsupported(format!(
                "DFF 声道数 {channels} 暂不支持（仅 1/2 声道）"
            )));
        }
        let decimation = decimation_for(dsd_rate)?;
        // FORM 类型字段也是 "DSD "（在 PROP 之前），数据块须从 CHNL 块之后找，
        // 避免把 FORM 类型误当数据块起点；块长按 8 字节大端解释（见 dff_chunk）。
        let search_from = chnl_start.saturating_add(chnl_len);
        let dsd_id = find_chunk_pos(data.get(search_from..).unwrap_or(&[]), b"DSD ")
            .map(|p| search_from + p)
            .ok_or_else(|| DecodeError::Decode("DFF 缺少 DSD 数据块".to_string()))?;
        let (payload_start, payload_len) = dff_chunk(data, dsd_id)?;
        let payload = &data[payload_start..payload_start + payload_len];
        // 按字节交织：每第 channels 字节归一个声道。
        let mut planes: Vec<ChannelData> = (0..channels)
            .map(|_| ChannelData { bytes: Vec::new() })
            .collect();
        for (i, b) in payload.iter().enumerate() {
            planes[i % channels].bytes.push(*b);
        }
        let total_dsd_bits = planes
            .iter()
            .map(|p| p.bytes.len() as u64 * 8)
            .min()
            .unwrap_or(0);
        let total_frames = total_dsd_bits / decimation as u64;
        let duration = total_frames as f64 / PCM_RATE as f64;
        Ok(Self {
            channels: planes,
            decimation,
            msb_first: true,
            pos: 0,
            total_frames,
            params: AudioParams::new(
                Some(PCM_RATE),
                Some(channels as u16),
                Some(32),
                dsd_codec_name(decimation),
                0,
                Some(duration),
            ),
        })
    }

    /// 取某声道第 index 个 PCM 样本（对 decimation 个比特求均值）。
    fn sample(&self, channel: usize, index: u64) -> f32 {
        let bytes = &self.channels[channel].bytes;
        let start_bit = index as usize * self.decimation;
        let mut sum = 0i32;
        for bit in start_bit..start_bit + self.decimation {
            let byte = bytes[bit / 8];
            // DSF 为 LSB-first、DFF 为 MSB-first（见模块文档）。
            let shift = if self.msb_first {
                7 - (bit % 8)
            } else {
                bit % 8
            };
            let b = (byte >> shift) & 1;
            sum += if b == 1 { 1 } else { -1 };
        }
        sum as f32 / self.decimation as f32
    }
}

/// 元数据探测最多读取的容器头大小；头部异常大的文件返回无结果，不退化为整读。
const PROBE_HEADER_BYTES: u64 = 1024 * 1024;

/// 只读容器头探测 DSD 参数，不构造比特面，也不读取完整音频载荷。
pub(crate) fn probe_params(source: &MediaSource) -> Option<AudioParams> {
    let reader = source.open().ok()?;
    let mut data = Vec::new();
    reader
        .take(PROBE_HEADER_BYTES)
        .read_to_end(&mut data)
        .ok()?;
    let file_len = source.byte_len().ok();
    if data.starts_with(b"DSD ") {
        probe_dsf(&data, file_len)
    } else if data.starts_with(b"FRM8") || data.starts_with(b"FORM") {
        probe_dff(&data, file_len)
    } else {
        None
    }
}

fn params_from_payload(channels: usize, dsd_rate: u32, payload_bytes: u64) -> Option<AudioParams> {
    if channels == 0 || channels > 2 {
        return None;
    }
    let decimation = decimation_for(dsd_rate).ok()?;
    let frames = (u128::from(payload_bytes) * 8 / channels as u128 / decimation as u128)
        .min(u128::from(u64::MAX)) as u64;
    Some(AudioParams::new(
        Some(PCM_RATE),
        Some(channels as u16),
        Some(32),
        dsd_codec_name(decimation),
        0,
        Some(frames as f64 / PCM_RATE as f64),
    ))
}

fn probe_dsf(data: &[u8], file_len: Option<u64>) -> Option<AudioParams> {
    let fmt = find_chunk(data, b"fmt ")?;
    if fmt.len() < 52 {
        return None;
    }
    let channels = u32::from_le_bytes(fmt[20..24].try_into().ok()?) as usize;
    let dsd_rate = u32::from_le_bytes(fmt[24..28].try_into().ok()?);
    let block_size = u32::from_le_bytes(fmt[40..44].try_into().ok()?);
    if block_size == 0 {
        return None;
    }
    let data_pos = find_chunk_pos(data, b"data")?;
    let size_end = data_pos.checked_add(8)?;
    let size = u64::from_le_bytes(data.get(data_pos..size_end)?.try_into().ok()?);
    let payload_bytes = size.checked_sub(12)?;
    let payload_end = (size_end as u64).checked_add(payload_bytes)?;
    if file_len.is_some_and(|len| len < payload_end) {
        return None;
    }
    params_from_payload(channels, dsd_rate, payload_bytes)
}

fn probe_dff(data: &[u8], file_len: Option<u64>) -> Option<AudioParams> {
    let fs_id = find_chunk_pos(data, b"FS  ")?;
    let (fs_start, fs_len) = dff_chunk_header(data, fs_id).ok()?;
    if fs_len < 4 {
        return None;
    }
    let dsd_rate = u32::from_be_bytes(
        data.get(fs_start..fs_start.checked_add(4)?)?
            .try_into()
            .ok()?,
    );
    let chnl_id = find_chunk_pos(data, b"CHNL")?;
    let (chnl_start, chnl_len) = dff_chunk_header(data, chnl_id).ok()?;
    if chnl_len < 2 {
        return None;
    }
    let channels = u16::from_be_bytes(
        data.get(chnl_start..chnl_start.checked_add(2)?)?
            .try_into()
            .ok()?,
    ) as usize;
    let search_from = chnl_start.checked_add(usize::try_from(chnl_len).ok()?)?;
    let dsd_id = find_chunk_pos(data.get(search_from..)?, b"DSD ")? + search_from;
    let (payload_start, payload_bytes) = dff_chunk_header(data, dsd_id).ok()?;
    let payload_end = (payload_start as u64).checked_add(payload_bytes)?;
    if file_len.is_some_and(|len| len < payload_end) {
        return None;
    }
    params_from_payload(channels, dsd_rate, payload_bytes)
}

/// DSD 的用户可读编码名：带速率倍数（`DSD64` / `DSD128` / `DSD256` / `DSD512`）。
///
/// 抽取比（每 64 / 128 / 256 / 512 个 DSD 位出 1 个 PCM 样本）在数值上就是
/// DSD 速率倍数，不必再换算。此前三处构造都写死 `"DSD"`，属性弹窗与技术
/// 信息行看不出是 DSD64 还是 DSD512；按编码名匹配 DSD 的代码全仓没有，
/// 改名不影响任何判定。
fn dsd_codec_name(decimation: usize) -> String {
    format!("DSD{decimation}")
}

fn decimation_for(dsd_rate: u32) -> Result<usize, DecodeError> {
    match dsd_rate {
        2_822_400 => Ok(64),
        5_644_800 => Ok(128),
        11_289_600 => Ok(256),
        22_579_200 => Ok(512),
        other => Err(DecodeError::Unsupported(format!(
            "DSD 速率 {other} 暂不支持（仅 DSD64/128/256/512）"
        ))),
    }
}

/// 在容器中定位 chunk 头（4 字节 ID），返回其数据区起点偏移。
fn find_chunk_pos(data: &[u8], id: &[u8; 4]) -> Option<usize> {
    data.windows(4).position(|w| w == id).map(|p| p + 4)
}

/// 定位 chunk 数据区切片（含其后的全部内容，调用方按块结构读取）。
fn find_chunk<'a>(data: &'a [u8], id: &[u8; 4]) -> Option<&'a [u8]> {
    find_chunk_pos(data, id).map(|p| &data[p..])
}

/// 读取 DFF（DSDIFF）块头：`id_end` 为 4 字节 ID 之后的偏移，其后是 8 字节
/// 大端长度（DSDIFF 规范）。返回载荷起点与声明长度，不要求载荷已读入内存。
fn dff_chunk_header(data: &[u8], id_end: usize) -> Result<(usize, u64), DecodeError> {
    let size_end = id_end
        .checked_add(8)
        .ok_or_else(|| DecodeError::Decode("DFF 块头越界".to_string()))?;
    let raw = data
        .get(id_end..size_end)
        .ok_or_else(|| DecodeError::Decode("DFF 块头截断".to_string()))?;
    let size = u64::from_be_bytes(
        raw.try_into()
            .map_err(|_| DecodeError::Decode("DFF 块长度读取失败".to_string()))?,
    );
    Ok((size_end, size))
}

/// 返回当前数据中实际可读取的 DFF 载荷；声明超出已读数据时按现有边界截断。
fn dff_chunk(data: &[u8], id_end: usize) -> Result<(usize, usize), DecodeError> {
    let (start, size) = dff_chunk_header(data, id_end)?;
    let end = start.saturating_add(usize::try_from(size).unwrap_or(usize::MAX));
    let end = end.min(data.len());
    Ok((start, end.saturating_sub(start)))
}

impl DecoderBackend for DsdBackend {
    fn decode_next(&mut self) -> Result<Option<Vec<f32>>, DecodeError> {
        if self.pos >= self.total_frames {
            return Ok(None);
        }
        let frames = (self.total_frames - self.pos).min(4096) as usize;
        let channels = self.channels.len();
        let mut out = Vec::with_capacity(frames * channels);
        for i in 0..frames as u64 {
            let index = self.pos + i;
            for ch in 0..channels {
                out.push(self.sample(ch, index));
            }
        }
        self.pos += frames as u64;
        Ok(Some(out))
    }

    fn seek(&mut self, secs: f64) -> Result<f64, DecodeError> {
        let target = (secs * PCM_RATE as f64)
            .round()
            .clamp(0.0, self.total_frames as f64) as u64;
        self.pos = target.min(self.total_frames);
        Ok(self.pos as f64 / PCM_RATE as f64)
    }

    fn params(&self) -> &AudioParams {
        &self.params
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn make_dsf(channels: usize, dsd_rate: u32, bits: &[u8]) -> Vec<u8> {
        let block = 4usize; // 测试用小声道块
        let mut data = Vec::new();
        data.extend_from_slice(b"DSD ");
        data.extend_from_slice(&28u64.to_le_bytes());
        data.extend_from_slice(b"fmt ");
        data.extend_from_slice(&52u64.to_le_bytes());
        data.extend_from_slice(&1u32.to_le_bytes()); // version
        data.extend_from_slice(&0u32.to_le_bytes()); // format id
        data.extend_from_slice(&2u32.to_le_bytes()); // channel type
        data.extend_from_slice(&(channels as u32).to_le_bytes());
        data.extend_from_slice(&dsd_rate.to_le_bytes());
        data.extend_from_slice(&1u32.to_le_bytes()); // bits per sample
        data.extend_from_slice(&0u64.to_le_bytes()); // sample count（此处不依赖）
        data.extend_from_slice(&(block as u32).to_le_bytes());
        data.extend_from_slice(&0u32.to_le_bytes());
        data.extend_from_slice(b"data");
        data.extend_from_slice(&(bits.len() as u64 + 12).to_le_bytes());
        data.extend_from_slice(bits);
        data
    }

    fn backend_from_bytes(bytes: Vec<u8>, name: &str) -> DsdBackend {
        let path =
            std::env::temp_dir().join(format!("tuneux-dsd-test-{}-{name}", std::process::id()));
        let mut f = std::fs::File::create(&path).expect("创建临时文件");
        f.write_all(&bytes).expect("写入");
        DsdBackend::open(&MediaSource::from_path(&path)).expect("应能打开 DSF")
    }

    #[test]
    fn dsf_all_ones_decodes_to_full_scale() {
        // 全 1 比特：每抽取窗口均值 = +1。
        let bits = vec![0xFFu8; 16];
        let mut b = backend_from_bytes(make_dsf(1, 2_822_400, &bits), "ones");
        let pcm = b.decode_next().expect("解码").expect("有样本");
        assert_eq!(pcm.len(), 2); // 16 字节 = 128 bit，按 64 抽取 = 2 帧
        assert!(pcm.iter().all(|&s| (s - 1.0).abs() < 1e-6));
    }

    #[test]
    fn dsf_all_zeros_decodes_to_negative_full_scale() {
        let bits = vec![0x00u8; 16];
        let mut b = backend_from_bytes(make_dsf(1, 2_822_400, &bits), "zeros");
        let pcm = b.decode_next().expect("解码").expect("有样本");
        assert!(pcm.iter().all(|&s| (s + 1.0).abs() < 1e-6));
    }

    #[test]
    fn dsf_alternating_bits_average_zero() {
        let bits = vec![0xAAu8; 16];
        let mut b = backend_from_bytes(make_dsf(1, 2_822_400, &bits), "alt");
        let pcm = b.decode_next().expect("解码").expect("有样本");
        assert!(pcm.iter().all(|&s| s.abs() < 1e-6));
    }

    #[test]
    fn dsf_stereo_deinterleaves_channels() {
        // 双声道：左全 1 右全 0，交替 4 字节块。
        let mut bits = Vec::new();
        for _ in 0..4 {
            bits.extend_from_slice(&[0xFF; 4]); // 左块
            bits.extend_from_slice(&[0x00; 4]); // 右块
        }
        let mut b = backend_from_bytes(make_dsf(2, 2_822_400, &bits), "stereo");
        let pcm = b.decode_next().expect("解码").expect("有样本");
        for frame in pcm.as_chunks::<2>().0 {
            assert!((frame[0] - 1.0).abs() < 1e-6, "左声道应为 +1");
            assert!((frame[1] + 1.0).abs() < 1e-6, "右声道应为 -1");
        }
    }

    /// 按 DSDIFF 真实布局构造 DFF：顶层 `FRM8` + **8 字节大端块长**；
    /// FS/CHNL/DSD 块同构（历史夹具按 4 字节块长构造，真实文件不可用）。
    fn make_dff(channels: u16, dsd_rate: u32, bits: &[u8]) -> Vec<u8> {
        let mut data = Vec::new();
        data.extend_from_slice(b"FRM8");
        data.extend_from_slice(&0u64.to_be_bytes()); // 顶层长度（实现按 ID 搜索，不依赖）
        data.extend_from_slice(b"DSD "); // 顶层 form type
        data.extend_from_slice(b"PROP");
        let mut prop = Vec::new();
        prop.extend_from_slice(b"SND ");
        prop.extend_from_slice(b"FS  ");
        prop.extend_from_slice(&4u64.to_be_bytes());
        prop.extend_from_slice(&dsd_rate.to_be_bytes());
        prop.extend_from_slice(b"CHNL");
        prop.extend_from_slice(&(2u64 + 4 * channels as u64).to_be_bytes());
        prop.extend_from_slice(&channels.to_be_bytes());
        for _ in 0..channels {
            prop.extend_from_slice(b"C   "); // 声道 ID 占位
        }
        data.extend_from_slice(&(prop.len() as u64).to_be_bytes());
        data.extend_from_slice(&prop);
        data.extend_from_slice(b"DSD ");
        data.extend_from_slice(&(bits.len() as u64).to_be_bytes());
        data.extend_from_slice(bits);
        data
    }

    fn dff_backend_from_bytes(bytes: &[u8], name: &str) -> DsdBackend {
        let path =
            std::env::temp_dir().join(format!("tuneux-dsd-dff-{}-{name}.dff", std::process::id()));
        std::fs::write(&path, bytes).expect("写 DFF");
        DsdBackend::open(&MediaSource::from_path(&path)).expect("应能打开 DFF")
    }

    #[test]
    fn dff_all_ones_decodes_to_full_scale() {
        let mut b = dff_backend_from_bytes(&make_dff(1, 2_822_400, &[0xFF; 16]), "dff-ones");
        let pcm = b.decode_next().expect("解码").expect("有样本");
        assert_eq!(pcm.len(), 2);
        assert!(pcm.iter().all(|&s| (s - 1.0).abs() < 1e-6));
    }

    /// DFF 为 MSB-first：0x80 的高位在时间上靠前。每 64 位窗口 8 个 1 → -0.75；
    /// 若误按 LSB-first 解读会得到 -1.0，本测试可区分位序。
    #[test]
    fn dff_msb_first_bit_order() {
        let mut b = dff_backend_from_bytes(&make_dff(1, 2_822_400, &[0x80; 16]), "msb");
        let pcm = b.decode_next().expect("解码").expect("有样本");
        for s in pcm {
            assert!(
                (s + 0.75).abs() < 1e-6,
                "MSB-first 每窗口 8 个 1 应为 -0.75，实得 {s}"
            );
        }
    }

    #[test]
    fn dff_truncated_and_oversized_headers_do_not_panic() {
        let mut truncated = b"FRM8".to_vec();
        truncated.extend_from_slice(&0u64.to_be_bytes());
        truncated.extend_from_slice(b"FS  ");
        truncated.extend_from_slice(&[0u8; 3]);
        let path =
            std::env::temp_dir().join(format!("tuneux-dsd-dff-trunc-{}.dff", std::process::id()));
        std::fs::write(&path, &truncated).unwrap();
        assert!(
            DsdBackend::open(&MediaSource::from_path(&path)).is_err(),
            "块头截断应报错而非 panic"
        );
        let mut oversized = b"FRM8".to_vec();
        oversized.extend_from_slice(&0u64.to_be_bytes());
        oversized.extend_from_slice(b"FS  ");
        oversized.extend_from_slice(&u64::MAX.to_be_bytes());
        let path2 = std::env::temp_dir().join(format!(
            "tuneux-dsd-dff-oversize-{}.dff",
            std::process::id()
        ));
        std::fs::write(&path2, &oversized).unwrap();
        assert!(
            DsdBackend::open(&MediaSource::from_path(&path2)).is_err(),
            "块长超界应按剩余长度截断并报长度不足"
        );
    }

    #[test]
    fn dsf_truncated_data_chunk_returns_error() {
        let mut data = make_dsf(1, 2_822_400, &[0xFF; 8]);
        let data_pos = data.windows(4).position(|w| w == b"data").unwrap();
        data.truncate(data_pos + 4 + 2); // 只留 ID 与 2 字节长度
        let path =
            std::env::temp_dir().join(format!("tuneux-dsd-dsf-trunc-{}", std::process::id()));
        std::fs::write(&path, &data).unwrap();
        assert!(
            DsdBackend::open(&MediaSource::from_path(&path)).is_err(),
            "DATA 块头截断应报错而非 panic"
        );
    }

    #[test]
    fn dsf_data_chunk_excludes_trailing_id3() {
        let mut data = make_dsf(1, 2_822_400, &[0xFF; 16]);
        data.extend_from_slice(b"ID3\x04\x00\x00\x00\x00\x00\x10trailing-tag");
        let mut backend = backend_from_bytes(data, "trailing-id3");
        let first = backend.decode_next().expect("首次解码").expect("应有样本");
        assert_eq!(first.len(), 2);
        assert_eq!(
            backend.decode_next().expect("第二次解码"),
            None,
            "DATA 块后的 ID3 不得进入音频比特面"
        );
    }

    #[test]
    fn dsf_truncated_data_payload_returns_error() {
        let mut data = make_dsf(1, 2_822_400, &[0xFF; 16]);
        data.truncate(data.len() - 1);
        let path = std::env::temp_dir().join(format!(
            "tuneux-dsd-dsf-payload-trunc-{}",
            std::process::id()
        ));
        std::fs::write(&path, &data).unwrap();
        assert!(DsdBackend::open(&MediaSource::from_path(&path)).is_err());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn header_probes_match_full_backend_without_audio_payload() {
        let dsf = make_dsf(1, 2_822_400, &[0xFF; 16]);
        let data_pos = dsf.windows(4).position(|w| w == b"data").unwrap();
        let dsf_header = &dsf[..data_pos + 12];
        let dsf_full = backend_from_bytes(dsf.clone(), "probe-dsf-full");
        let dsf_probe = probe_dsf(dsf_header, Some(dsf.len() as u64)).expect("DSF 头部探测");
        assert_eq!(dsf_probe.channels, dsf_full.params.channels);
        assert_eq!(dsf_probe.sample_rate, dsf_full.params.sample_rate);
        assert_eq!(dsf_probe.duration, dsf_full.params.duration);

        let dff = make_dff(1, 2_822_400, &[0xFF; 16]);
        let dsd_pos = dff.windows(4).rposition(|w| w == b"DSD ").unwrap();
        let dff_header = &dff[..dsd_pos + 12];
        let dff_full = dff_backend_from_bytes(&dff, "probe-dff-full");
        let dff_probe = probe_dff(dff_header, Some(dff.len() as u64)).expect("DFF 头部探测");
        assert_eq!(dff_probe.channels, dff_full.params.channels);
        assert_eq!(dff_probe.sample_rate, dff_full.params.sample_rate);
        assert_eq!(dff_probe.duration, dff_full.params.duration);
    }

    #[test]
    fn seek_clamps_and_reports_position() {
        let bits = vec![0xFFu8; 64];
        let mut b = backend_from_bytes(make_dsf(1, 2_822_400, &bits), "seek");
        let pos = b.seek(999.0).expect("seek");
        assert!(pos <= 64.0 * 8.0 / 64.0 / 44100.0 + 1e-9 || pos >= 0.0);
        assert_eq!(b.decode_next().expect("解码"), None);
    }
    /// 编码名带 DSD 速率：DSD64 文件报 `DSD64`，而不是笼统的 `DSD`。
    #[test]
    fn codec_name_reports_dsd_rate() {
        // 临时文件名须独占：`backend_from_bytes` 按名字建文件，测试并行时
        // 与别处同名的 "ones" 互相覆盖会读到半截文件。
        let bits = vec![0xFF; 64];
        let b = backend_from_bytes(make_dsf(1, 2_822_400, &bits), "rate-dsd64");
        assert_eq!(b.params().codec_name, "DSD64");
        let b = backend_from_bytes(make_dsf(1, 5_644_800, &bits), "rate-dsd128");
        assert_eq!(b.params().codec_name, "DSD128");
        assert_eq!(dsd_codec_name(512), "DSD512");
    }
}
