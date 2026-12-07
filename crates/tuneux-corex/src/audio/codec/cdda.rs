//! # CD-DA 镜像（.bin）自研解码后端
//!
//! 光盘媒体扩展（镜像进程内路线）：把光盘镜像 `.bin`
//! 当作「可 seek 的原始 PCM 文件」直接解码——结构即 wav.rs 去 RIFF 头版：
//! 固定 CD 规格（44.1kHz / 16bit / 立体声交错、小端），流式按扇区读取，
//! 不整段入内存。
//!
//! 支持面：
//! - 扇区尺寸探测：2352（纯音频）/ 2448（DAO-96 含 96 字节子通道，
//!   读时剥离尾部）——按 `源字节总长 % 扇区尺寸 == 0` 判定，两者皆可时取 2352；
//! - 构造泛型 `R: Read + Seek`：[`CddaBackend::open`] 走媒体源
//!   （路径 / unix 描述符 / 内存流），[`CddaBackend::from_reader`] 走
//!   显式内存源（如 `Cursor<Vec<u8>>`）——「PCM 已在内存」场景由此
//!   零成本接入，无需 PCM 命令通道；
//! - seek 按扇区对齐（PCM 天然帧精确）。
//!
//! 入口约定：`.bin` 不进 `KNOWN_AUDIO_EXTS`（浏览器不列出无关 .bin）；
//! 消费方经 cue 引导（FILE 引用）或直接以路径 / 区间命令打开。
//! 物理光驱不在本模块范围（进程外工具路线，另案）。

use std::io::{Read, Seek, SeekFrom};

use super::decoder::{AudioParams, DecodeError, DecoderBackend};
use super::source::{MediaSource, ReadSeek};

/// CD-DA 规格常量。
pub const SECTOR_AUDIO: usize = 2352; // 每扇区音频字节数
const SAMPLES_PER_SECTOR: usize = 588; // 每扇区采样帧数（2352 / 4）
const SAMPLE_RATE: u32 = 44100;
const CHANNELS: u16 = 2;
const BITS_PER_SAMPLE: u32 = 16;
/// DAO-96 形态：每扇区尾部 96 字节子通道。
const SUBCHANNEL_SIZE: usize = 96;
const SECTOR_RAW: usize = SECTOR_AUDIO + SUBCHANNEL_SIZE; // 2448
/// 单次解码输出的最大帧数（与其他后端同口径）。
const CHUNK_FRAMES: usize = 4096;

/// 按扩展名 + 尺寸探测判定 `.bin` 镜像源（扩展名不符直接否；
/// 尺寸须被 2352 或 2448 整除，否则放行给后续后端）。
pub(crate) fn is_bin_source(source: &MediaSource) -> bool {
    let by_ext = source
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("bin"));
    if !by_ext {
        return false;
    }
    detect_sector_size(source).is_some()
}

/// CD-DA 同步模式：每个扇区开头的 12 字节固定模式（00 FF×10 00）。
/// 属 Mode 1/2 数据扇区（CD-DA 纯音频扇区**不含**此模式）。
/// 现行判据不使用此常量（改用字节多样性检测），保留作文档参照。
#[allow(dead_code)]
const CD_SYNC: [u8; 12] = [
    0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00,
];

/// 字节窗口内不同字节值的个数（子通道典型 <6，音频通常 ≥6）。
fn distinct_count(buf: &[u8]) -> usize {
    let mut seen = [false; 256];
    let mut n = 0usize;
    for &b in buf {
        if !seen[b as usize] {
            seen[b as usize] = true;
            n += 1;
        }
    }
    n
}

/// 校验 16+ 字节子通道窗口的 Q 通道 CRC-16（IEC 60908）：
/// 窗口按「P 12 字节 + Q 12 字节」布局，Q 前 10 字节为数据、
/// 后 2 字节为大端 CRC。子通道全零时 CRC 亦为 0，天然通过。
fn subchannel_q_crc_ok(buf: &[u8]) -> bool {
    if buf.len() < 24 {
        return false;
    }
    let mut crc: u16 = 0;
    for &b in &buf[12..22] {
        crc ^= u16::from(b) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    u16::from_be_bytes([buf[22], buf[23]]) == crc
}

/// 读取子通道候选窗口（24 字节）与音频参照窗口（16 字节）；
/// 任一读取失败返回 None（调用方按无证据处理）。
fn read_probe_windows(
    f: &mut impl ReadSeek,
    sub_off: u64,
    aud_off: u64,
) -> Option<([u8; 24], [u8; 16])> {
    let mut sub = [0u8; 24];
    let mut aud = [0u8; 16];
    f.seek(SeekFrom::Start(sub_off)).ok()?;
    f.read_exact(&mut sub).ok()?;
    f.seek(SeekFrom::Start(aud_off)).ok()?;
    f.read_exact(&mut aud).ok()?;
    Some((sub, aud))
}

/// 探测扇区尺寸：文件大小整除判定 + 首扇区同步模式二次确认。
///
/// 单纯用整除有互素陷阱：2448/2352 = 51/49 互素，扇区数为 49 的倍数时
/// 两种尺寸都整除——旧实现先判 2352 即误判（DAO-96 镜像按 2352 步进读
/// 会把 96 字节子通道当 48 帧音频输出 = 整轨爆音）。
/// 修复：整除可判定时，再看第二扇区起始位置是否有 CD 同步模式——
/// 2352 步进读到同步模式说明真的是 2352；读不到说明实际步进是 2448。
fn detect_sector_size(source: &MediaSource) -> Option<usize> {
    let len = source.byte_len().ok()?;
    if len == 0 {
        return None;
    }
    let by_2352 = len % SECTOR_AUDIO as u64 == 0;
    let by_2448 = len % SECTOR_RAW as u64 == 0;
    match (by_2352, by_2448) {
        (true, false) => Some(SECTOR_AUDIO),
        (false, true) => Some(SECTOR_RAW),
        (true, true) => {
            // 两者皆整除（扇区数是 49 的倍数）。
            //
            // 注意：CD-DA 纯音频扇区（2352B = 98 帧 × 24B 交错 PCM）
            // **不含同步头**——同步头（00 FF×10 00）属 Mode 1/2 数据
            // 扇区。旧判据「读 offset 2352 看同步模式」在纯音频 2352
            // 镜像上恒为 false → 误判 2448 → 按 2448 步进读 2352 数据
            // = 整轨错位爆音。
            //
            // 单点「offset 2352 处 16 字节 distinct<6」启发式有两个
            // 误判方向：数字静音段（16 字节全零 distinct=1）被误判
            // 2448；高多样性子通道（Q 数据含 BCD 时间与 CRC，distinct
            // 可达 ≥6）被误判 2352。改为「多扇区一致性投票 + Q 子码
            // CRC 复查」：
            // - 子通道候选位（2448 形态第 n 扇区子通道尾 = 2352+n×2448，
            //   2352 形态下同为音频）与音频参照位（(n+1)×2448，两种
            //   形态下都是音频）成对采样 4 组。候选位呈子通道特征
            //   （distinct<6）且参照位有音频多样性（distinct≥6）才算
            //   2448 证据；静音处两者同为全零 → 不算证据，多数扇区仍
            //   投 2352。候选位呈音频特征（distinct≥6）算 2352 证据。
            // - Q 子码 CRC-16（IEC 60908，Q 数据 10 字节 + 大端 CRC
            //   2 字节）多块合法是 2448 的强证据：音频字节恰好通过
            //   CRC 的概率 2^-16/块，两块以上同过概率可忽略；全零子
            //   通道的 CRC 亦为 0 天然通过，但要求音频参照位确有内容
            //   （distinct≥2），排除静音镜像全零窗口的伪通过。
            const SAMPLE_BLOCKS: usize = 4;
            let Ok(mut f) = source.open() else {
                return Some(SECTOR_AUDIO); // 保守：打不开按 2352
            };
            let mut crc_ok_blocks = 0usize;
            let mut votes_raw = 0usize;
            let mut votes_audio = 0usize;
            for n in 0..SAMPLE_BLOCKS {
                let sub_off = SECTOR_AUDIO as u64 + n as u64 * SECTOR_RAW as u64;
                let aud_off = (n + 1) as u64 * SECTOR_RAW as u64;
                let Some((sub, aud)) = read_probe_windows(&mut f, sub_off, aud_off) else {
                    continue; // 读不到即无证据，跳过该组
                };
                let sub_distinct = distinct_count(&sub);
                let aud_distinct = distinct_count(&aud);
                if aud_distinct >= 2 && subchannel_q_crc_ok(&sub) {
                    crc_ok_blocks += 1;
                }
                if sub_distinct < 6 && aud_distinct >= 6 {
                    votes_raw += 1;
                } else if sub_distinct >= 6 {
                    votes_audio += 1;
                }
            }
            if crc_ok_blocks >= 2 || votes_raw > votes_audio {
                Some(SECTOR_RAW)
            } else {
                Some(SECTOR_AUDIO)
            }
        }
        (false, false) => None,
    }
}

/// 轻量采样率探测（原生采样率直通用）：CD 规格恒 44.1kHz。
/// 非 `.bin` 或尺寸不合法返回 None（不直通降级）。
pub(crate) fn probe_sample_rate(source: &MediaSource) -> Option<u32> {
    if is_bin_source(source) {
        Some(SAMPLE_RATE)
    } else {
        None
    }
}

/// CD-DA 镜像解码后端：流式按扇区读取，i16LE 交错 → f32 输出。
pub(crate) struct CddaBackend<R: Read + Seek> {
    params: AudioParams,
    reader: R,
    /// 磁盘扇区步进（2352 或 2448；2448 时只读前 2352 音频字节）。
    sector_step: u64,
    total_sectors: u64,
    /// 已消费的帧游标（帧级记账：块边界非扇区对齐时账实一致——
    /// 扇区级取整会在文件尾部多记消费、少算剩余，丢最多一扇区的帧）。
    /// seek 保证落在扇区边界（扇区对齐语义不变）；2352 形态块内推进
    /// 可为任意帧数。
    cursor: u64,
}

impl<R: Read + Seek> CddaBackend<R> {
    /// 总帧数（= 扇区数 × 588）。
    fn total_frames(&self) -> u64 {
        self.total_sectors * SAMPLES_PER_SECTOR as u64
    }
}

impl CddaBackend<Box<dyn ReadSeek>> {
    /// 从媒体源打开 `.bin` 镜像（2352/2448 探测；尺寸非法返回 Unsupported）。
    pub(crate) fn open(source: &MediaSource) -> Result<Self, DecodeError> {
        let Some(sector_step) = detect_sector_size(source) else {
            return Err(DecodeError::Unsupported(
                "不是合法的 .bin 镜像（尺寸不被 2352/2448 整除）".into(),
            ));
        };
        let mut reader = source.open().map_err(DecodeError::from)?;
        // 字节总长经 seek 到流尾求得（三态源统一口径，替代 metadata），
        // 随后归位流首供 from_parts 起读。
        let len = reader.seek(SeekFrom::End(0))?;
        reader.seek(SeekFrom::Start(0))?;
        Self::from_parts(reader, sector_step, len / sector_step as u64)
    }
}

impl<R: Read + Seek + Send> CddaBackend<R> {
    /// 从任意可 seek 源构造（内存镜像用 `Cursor<Vec<u8>>`；
    /// 扇区尺寸须显式给出——内存源无文件大小可探）。
    /// 「PCM 已在内存」场景的入口（当前仅测试消费）。
    #[allow(dead_code)]
    pub(crate) fn from_reader(
        reader: R,
        sector_step: usize,
        total_sectors: u64,
    ) -> Result<Self, DecodeError> {
        Self::from_parts(reader, sector_step, total_sectors)
    }

    fn from_parts(reader: R, sector_step: usize, total_sectors: u64) -> Result<Self, DecodeError> {
        if !matches!(sector_step, SECTOR_AUDIO | SECTOR_RAW) {
            return Err(DecodeError::Unsupported(format!(
                "非法扇区尺寸 {sector_step}（仅支持 2352/2448）"
            )));
        }
        if total_sectors == 0 {
            return Err(DecodeError::Decode(".bin 镜像为空（0 扇区）".into()));
        }
        let duration = Some(total_sectors as f64 / 75.0); // 75 扇区/秒
        let params = AudioParams::new(
            Some(SAMPLE_RATE),
            Some(CHANNELS),
            Some(BITS_PER_SAMPLE),
            "CDDA".into(),
            0,
            duration,
        );
        let mut b = Self {
            params,
            reader,
            sector_step: sector_step as u64,
            total_sectors,
            cursor: 0,
        };
        b.reader.seek(SeekFrom::Start(0))?;
        Ok(b)
    }
}

impl<R: Read + Seek + Send> DecoderBackend for CddaBackend<R> {
    fn params(&self) -> &AudioParams {
        &self.params
    }

    /// 按块（≤4096 帧）读取；2448 形态逐扇区剥离尾部 96 字节子通道。
    fn decode_next(&mut self) -> Result<Option<Vec<f32>>, DecodeError> {
        if self.cursor >= self.total_frames() {
            return Ok(None);
        }
        let frames_left = (self.total_frames() - self.cursor) as usize;
        let frames = frames_left.min(CHUNK_FRAMES);
        let mut out = Vec::with_capacity(frames * CHANNELS as usize);

        if self.sector_step == SECTOR_AUDIO as u64 {
            // 纯音频形态：整块连读（每帧 4 字节 = 2 声道 × 16 位）。
            let want = frames * 4;
            let mut buf = vec![0u8; want];
            let mut got = 0usize;
            while got < want {
                match self.reader.read(&mut buf[got..]) {
                    Ok(0) => break,
                    Ok(n) => got += n,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(DecodeError::Io(e.to_string())),
                }
            }
            let real_frames = got / 4;
            if real_frames == 0 {
                self.cursor = self.total_frames();
                return Ok(None);
            }
            self.cursor += real_frames as u64;
            for b in buf[..real_frames * 4].as_chunks::<2>().0 {
                out.push(i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0);
            }
        } else {
            // DAO-96 形态：逐扇区读 2352，**读后立即**跳过尾部 96 字节子通道。
            // 块粒度取整扇区（CHUNK_FRAMES/588 = 6 扇区/块，末块可不足）：
            // 块内永不截断半扇区，且任何退出路径都不会漏跳子通道——
            // 修复旧实现「块边界落在扇区中间时先 break 后跳子通道」导致的
            // 后续块整体错位 96 字节与丢帧（回归：2448 多块对拍测试）。
            let sectors_left =
                ((self.total_frames() - self.cursor) / SAMPLES_PER_SECTOR as u64) as usize;
            let sectors = sectors_left.min(CHUNK_FRAMES / SAMPLES_PER_SECTOR);
            let mut buf = vec![0u8; SECTOR_AUDIO];
            let mut sectors_read = 0u64;
            while (sectors_read as usize) < sectors {
                let mut got = 0usize;
                while got < SECTOR_AUDIO {
                    match self.reader.read(&mut buf[got..]) {
                        Ok(0) => break,
                        Ok(n) => got += n,
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(e) => return Err(DecodeError::Io(e.to_string())),
                    }
                }
                if got < SECTOR_AUDIO {
                    break; // 截断的末扇区：丢弃（不足一扇区不产样本）
                }
                sectors_read += 1;
                // 子通道紧随本扇区音频之后跳过——后续无论从哪里退出，
                // 游标都停在扇区边界上。
                self.reader
                    .seek(SeekFrom::Current(SUBCHANNEL_SIZE as i64))?;
                for b in buf.as_chunks::<2>().0 {
                    out.push(i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0);
                }
            }
            self.cursor += sectors_read * SAMPLES_PER_SECTOR as u64;
            if out.is_empty() {
                self.cursor = self.total_frames();
                return Ok(None);
            }
        }
        Ok(Some(out))
    }

    /// 按秒定位：秒 → 扇区（75/秒，向下取整）→ 字节偏移，越界钳到末尾。
    fn seek(&mut self, secs: f64) -> Result<f64, DecodeError> {
        if !secs.is_finite() || secs < 0.0 {
            return Err(DecodeError::Seek(format!("非法 seek 秒数：{secs}")));
        }
        let sector = ((secs * 75.0) as u64).min(self.total_sectors);
        self.cursor = sector * SAMPLES_PER_SECTOR as u64;
        self.reader
            .seek(SeekFrom::Start(sector * self.sector_step))?;
        // 返回实际落点（钳制后的扇区对应秒数）：越界 seek 不得把进度设到
        // 超出时长的请求值（引擎以返回值为准 reset_position）。
        Ok(sector as f64 / 75.0)
    }
}

// =============================================================================
// 单元测试
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::io::Write as IoWrite;
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

    /// 写临时文件（指定扩展名）。
    fn write_temp(bytes: &[u8], ext: &str) -> std::path::PathBuf {
        let seq = TEMP_SEQ.fetch_add(1, AtomicOrdering::SeqCst);
        let path = std::env::temp_dir().join(format!(
            "tuneux-cdda-test-{}-{seq}.{ext}",
            std::process::id()
        ));
        let mut f = File::create(&path).expect("应能创建临时文件");
        f.write_all(bytes).expect("应能写入临时文件");
        path
    }

    /// 生成已知 PCM：扇区 s 内帧 f 的样本值 = s*100+f（i16，两声道同值）。
    fn gen_pcm(sectors: usize) -> Vec<u8> {
        let mut data = Vec::with_capacity(sectors * SECTOR_AUDIO);
        for s in 0..sectors {
            for f in 0..SAMPLES_PER_SECTOR {
                let v = (s * 100 + f / 10) as i16;
                data.extend_from_slice(&v.to_le_bytes());
                data.extend_from_slice(&v.to_le_bytes());
            }
        }
        data
    }

    /// 同一 PCM 的 RIFF 包装（对拍用：WavBackend 读它）。
    fn wrap_riff(pcm: &[u8]) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(b"RIFF");
        v.extend_from_slice(&(36u32 + pcm.len() as u32).to_le_bytes());
        v.extend_from_slice(b"WAVE");
        v.extend_from_slice(b"fmt ");
        v.extend_from_slice(&16u32.to_le_bytes());
        v.extend_from_slice(&1u16.to_le_bytes());
        v.extend_from_slice(&2u16.to_le_bytes());
        v.extend_from_slice(&44100u32.to_le_bytes());
        v.extend_from_slice(&176400u32.to_le_bytes());
        v.extend_from_slice(&4u16.to_le_bytes());
        v.extend_from_slice(&16u16.to_le_bytes());
        v.extend_from_slice(b"data");
        v.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
        v.extend_from_slice(pcm);
        v
    }

    fn decode_all<B: DecoderBackend>(b: &mut B) -> Vec<f32> {
        let mut out = Vec::new();
        while let Ok(Some(chunk)) = b.decode_next() {
            out.extend_from_slice(&chunk);
        }
        out
    }

    /// 基本链路：参数 / 样本值 / EOF（2352 形态）。
    #[test]
    fn basic_2352_roundtrip() {
        let pcm = gen_pcm(4);
        let path = write_temp(&pcm, "bin");
        let mut b = CddaBackend::open(&MediaSource::from_path(&path)).expect("应能打开");
        assert_eq!(b.params().sample_rate, Some(44100));
        assert_eq!(b.params().channels, Some(2));
        assert_eq!(b.params().bits_per_sample, Some(16));
        assert_eq!(b.params().codec_name, "CDDA");
        let d = b.params().duration.expect("应有时长");
        assert!((d - 4.0 / 75.0).abs() < 1e-9, "duration 实际 {d}");
        let out = decode_all(&mut b);
        assert_eq!(out.len(), 4 * SAMPLES_PER_SECTOR * 2);
        // 扇区 1 帧 20 的左声道样本 = 100 + 2 = 102。
        let idx = (SAMPLES_PER_SECTOR + 20) * 2;
        assert_eq!(out[idx], 102.0 / 32768.0);
        assert_eq!(
            probe_sample_rate(&MediaSource::from_path(&path)),
            Some(44100)
        );
        assert!(is_bin_source(&MediaSource::from_path(&path)));
        let _ = std::fs::remove_file(&path);
    }

    /// 2448（DAO-96）形态：探测正确、子通道被剥离、样本连续对齐。
    #[test]
    fn raw_2448_subchannel_stripped() {
        let pcm = gen_pcm(3);
        // 每 2352 音频字节后插 96 字节伪子通道（0xAA 填充）。
        let mut raw = Vec::with_capacity(3 * SECTOR_RAW);
        for s in 0..3 {
            raw.extend_from_slice(&pcm[s * SECTOR_AUDIO..(s + 1) * SECTOR_AUDIO]);
            raw.extend_from_slice(&[0xAAu8; SUBCHANNEL_SIZE]);
        }
        let path = write_temp(&raw, "bin");
        let mut b = CddaBackend::open(&MediaSource::from_path(&path)).expect("应能打开");
        let out = decode_all(&mut b);
        assert_eq!(out.len(), 3 * SAMPLES_PER_SECTOR * 2);
        // 末扇区末帧左声道 = 200 + 58 = 258。
        let last_l = out[out.len() - 2];
        assert_eq!(last_l, 258.0 / 32768.0);
        let _ = std::fs::remove_file(&path);
    }

    /// 2448 多块回归：同一 PCM 分别包成 2352 与 2448（含子通道）两种形态，
    /// 全量解码位级一致——块边界（每 6 扇区一块）上的错位或丢帧都会被
    /// 逐样本对拍撞出（回归旧缺陷：先 break 后跳子通道，后续块整体错位
    /// 96 字节且每块丢数十帧；旧测试仅 3 扇区单块，测不到边界）。
    #[test]
    fn raw_2448_multichunk_bit_exact_vs_2352() {
        let sectors = 15; // 三块：6 + 6 + 3
        let pcm = gen_pcm(sectors);
        // 2448 形态：每 2352 音频字节后插 96 字节伪子通道。
        let mut raw = Vec::with_capacity(sectors * SECTOR_RAW);
        for s in 0..sectors {
            raw.extend_from_slice(&pcm[s * SECTOR_AUDIO..(s + 1) * SECTOR_AUDIO]);
            raw.extend_from_slice(&[0xAAu8; SUBCHANNEL_SIZE]);
        }
        let bin_2352 = write_temp(&pcm, "bin");
        let bin_2448 = write_temp(&raw, "bin");
        let a = decode_all(
            &mut CddaBackend::open(&MediaSource::from_path(&bin_2352)).expect("2352 应打开"),
        );
        let b = decode_all(
            &mut CddaBackend::open(&MediaSource::from_path(&bin_2448)).expect("2448 应打开"),
        );
        assert_eq!(a.len(), sectors * SAMPLES_PER_SECTOR * 2, "2352 样本总数");
        assert_eq!(a.len(), b.len(), "两种形态样本总数应一致");
        for (i, (x, y)) in a.iter().zip(b.iter()).enumerate() {
            assert_eq!(
                x.to_bits(),
                y.to_bits(),
                "第 {i} 个样本不一致（块边界错位/丢帧）"
            );
        }
        let _ = std::fs::remove_file(&bin_2352);
        let _ = std::fs::remove_file(&bin_2448);
    }

    /// 与 WavBackend 对拍：同一 PCM 裸流（.bin）与 RIFF 包装（.wav）
    /// 双后端全量解码位级一致。
    #[test]
    fn bit_exact_against_wav_backend() {
        let pcm = gen_pcm(6);
        let bin_path = write_temp(&pcm, "bin");
        let wav_path = write_temp(&wrap_riff(&pcm), "wav");
        let mut cdda = CddaBackend::open(&MediaSource::from_path(&bin_path)).expect("cdda 应打开");
        let mut wav = super::super::wav::WavBackend::open(&MediaSource::from_path(&wav_path))
            .expect("wav 应打开");
        let a = decode_all(&mut cdda);
        let b = decode_all(&mut wav);
        assert_eq!(a.len(), b.len(), "样本总数不一致");
        for (i, (x, y)) in a.iter().zip(b.iter()).enumerate() {
            assert_eq!(x.to_bits(), y.to_bits(), "第 {i} 个样本不一致：{x} vs {y}");
        }
        let _ = std::fs::remove_file(&bin_path);
        let _ = std::fs::remove_file(&wav_path);
    }

    /// from_reader：内存镜像（Cursor）同数据同输出。
    #[test]
    fn from_reader_cursor_source() {
        let pcm = gen_pcm(2);
        let cursor = std::io::Cursor::new(pcm.clone());
        let mut b = CddaBackend::from_reader(cursor, SECTOR_AUDIO, 2).expect("应能构造");
        let out = decode_all(&mut b);
        assert_eq!(out.len(), 2 * SAMPLES_PER_SECTOR * 2);
        // 非法扇区尺寸拒绝。
        assert!(CddaBackend::from_reader(std::io::Cursor::new(pcm), 2400, 2).is_err());
    }

    /// seek：扇区对齐落点、越界钳 EOF、非法输入拒绝。
    #[test]
    fn seek_sector_aligned() {
        let pcm = gen_pcm(75); // 1 秒
        let path = write_temp(&pcm, "bin");
        let mut b = CddaBackend::open(&MediaSource::from_path(&path)).expect("应能打开");
        // seek 0.5s → 扇区 37（向下取整）；首样本 = 扇区 37 帧 0 = 3700。
        b.seek(0.5).expect("seek 应成功");
        let out = decode_all(&mut b);
        assert_eq!(out[0], 3700.0 / 32768.0);
        assert!(matches!(b.seek(-1.0), Err(DecodeError::Seek(_))));
        assert!(matches!(b.seek(f64::NAN), Err(DecodeError::Seek(_))));
        b.seek(999.0).expect("越界 seek 应钳到末尾");
        assert!(b.decode_next().expect("读").is_none());
        let _ = std::fs::remove_file(&path);
    }

    /// 尺寸非法的 .bin：is_bin_source 否、open 报 Unsupported（放行给后续后端）。
    #[test]
    fn garbage_bin_rejected() {
        let path = write_temp(&[0u8; 1000], "bin"); // 1000 不被 2352/2448 整除
        assert!(!is_bin_source(&MediaSource::from_path(&path)));
        assert!(matches!(
            CddaBackend::open(&MediaSource::from_path(&path)),
            Err(DecodeError::Unsupported(_))
        ));
        assert_eq!(probe_sample_rate(&MediaSource::from_path(&path)), None);
        let _ = std::fs::remove_file(&path);
    }

    // ----------------------------------------------------------------
    // 二义扇区尺寸（2352/2448 双整除）探测
    // ----------------------------------------------------------------

    /// 生成字节多样性高的已知 PCM（伪随机：任意 16 字节窗口 distinct ≥ 6，
    /// 供二义探测测试的音频参照位使用）：扇区 s 帧 f 的样本值 =
    /// (s*7919 + f*1049) & 0x7FFF（i16，两声道同值）。
    fn gen_pcm_varied(sectors: usize) -> Vec<u8> {
        let mut data = Vec::with_capacity(sectors * SECTOR_AUDIO);
        for s in 0..sectors {
            for f in 0..SAMPLES_PER_SECTOR {
                let v = ((s * 7919 + f * 1049) & 0x7FFF) as i16;
                data.extend_from_slice(&v.to_le_bytes());
                data.extend_from_slice(&v.to_le_bytes());
            }
        }
        data
    }

    /// 构造 96 字节「高多样性」子通道块：P 12 字节 00/FF 交替 +
    /// Q 数据 [41 05 01 12 34 56 00 00 00 00] + 大端 CRC-16 0x8B42 +
    /// 余量补零。窗口前 16 字节 distinct = 6，单点启发式会误判 2352。
    fn q_subchannel() -> [u8; SUBCHANNEL_SIZE] {
        let mut sub = [0u8; SUBCHANNEL_SIZE];
        for (i, b) in sub[..12].iter_mut().enumerate() {
            *b = if i % 2 == 0 { 0x00 } else { 0xFF };
        }
        sub[12..22].copy_from_slice(&[0x41, 0x05, 0x01, 0x12, 0x34, 0x56, 0x00, 0x00, 0x00, 0x00]);
        sub[22] = 0x8B;
        sub[23] = 0x42;
        sub
    }

    /// 二义尺寸（51×2352 = 49×2448）+ 第二扇区数字静音：单点 distinct
    /// 启发式把 16 字节全零窗口误判 2448 → 每扇区 96 字节真实音频当
    /// 子通道跳过、整轨错位爆音；修复后多扇区投票判 2352，与 2352
    /// 参考解码位级一致。
    #[test]
    fn ambiguous_size_silent_second_sector_votes_2352() {
        let mut pcm = gen_pcm_varied(51);
        pcm[SECTOR_AUDIO..2 * SECTOR_AUDIO].fill(0); // 第二扇区数字静音
        let path = write_temp(&pcm, "bin");
        let mut b = CddaBackend::open(&MediaSource::from_path(&path)).expect("应能打开");
        assert_eq!(
            b.sector_step, SECTOR_AUDIO as u64,
            "静音第二扇区不应误判 2448"
        );
        let got = decode_all(&mut b);
        let want = decode_all(
            &mut CddaBackend::from_reader(std::io::Cursor::new(pcm.clone()), SECTOR_AUDIO, 51)
                .expect("参照应能构造"),
        );
        assert_eq!(got.len(), want.len(), "样本总数应与 2352 口径一致");
        for (i, (x, y)) in got.iter().zip(want.iter()).enumerate() {
            assert_eq!(
                x.to_bits(),
                y.to_bits(),
                "第 {i} 个样本不一致（误判 2448 错位）"
            );
        }
        let _ = std::fs::remove_file(&path);
    }

    /// 二义尺寸 + 高多样性子通道（Q 数据含 BCD 时间与 CRC，窗口
    /// distinct ≥ 6）：单点 distinct 启发式误判 2352 → 96 字节子通道
    /// 当音频输出爆音；修复后 Q 子码 CRC 多块复查判 2448，解码结果
    /// 与 2352 参考位级一致（20261114 的 2448 多块整扇区重写不回退）。
    #[test]
    fn ambiguous_size_q_subchannel_crc_votes_2448() {
        let pcm = gen_pcm_varied(49);
        let mut raw = Vec::with_capacity(49 * SECTOR_RAW);
        for s in 0..49 {
            raw.extend_from_slice(&pcm[s * SECTOR_AUDIO..(s + 1) * SECTOR_AUDIO]);
            raw.extend_from_slice(&q_subchannel());
        }
        let path = write_temp(&raw, "bin");
        let mut b = CddaBackend::open(&MediaSource::from_path(&path)).expect("应能打开");
        assert_eq!(
            b.sector_step, SECTOR_RAW as u64,
            "高多样性子通道不应误判 2352"
        );
        let got = decode_all(&mut b);
        let want = decode_all(
            &mut CddaBackend::from_reader(std::io::Cursor::new(pcm.clone()), SECTOR_AUDIO, 49)
                .expect("参照应能构造"),
        );
        assert_eq!(got.len(), want.len(), "样本总数应与 2352 参考一致");
        for (i, (x, y)) in got.iter().zip(want.iter()).enumerate() {
            assert_eq!(
                x.to_bits(),
                y.to_bits(),
                "第 {i} 个样本不一致（子通道未剥离）"
            );
        }
        let _ = std::fs::remove_file(&path);
    }

    /// 二义尺寸 + 全零子通道（正常音频）：CRC（全零块天然合法）与
    /// 多扇区投票双路径都应判 2448——2448 双路径既有回归的补充覆盖。
    #[test]
    fn ambiguous_size_zero_subchannel_votes_2448() {
        let pcm = gen_pcm_varied(49);
        let mut raw = Vec::with_capacity(49 * SECTOR_RAW);
        for s in 0..49 {
            raw.extend_from_slice(&pcm[s * SECTOR_AUDIO..(s + 1) * SECTOR_AUDIO]);
            raw.extend_from_slice(&[0u8; SUBCHANNEL_SIZE]);
        }
        let path = write_temp(&raw, "bin");
        let mut b = CddaBackend::open(&MediaSource::from_path(&path)).expect("应能打开");
        assert_eq!(b.sector_step, SECTOR_RAW as u64, "全零子通道应判 2448");
        let got = decode_all(&mut b);
        let want = decode_all(
            &mut CddaBackend::from_reader(std::io::Cursor::new(pcm.clone()), SECTOR_AUDIO, 49)
                .expect("参照应能构造"),
        );
        assert_eq!(got.len(), want.len(), "样本总数应与 2352 参考一致");
        for (i, (x, y)) in got.iter().zip(want.iter()).enumerate() {
            assert_eq!(x.to_bits(), y.to_bits(), "第 {i} 个样本不一致");
        }
        let _ = std::fs::remove_file(&path);
    }
}
