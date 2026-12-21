//! Android/iOS 移动端 FFmpeg 动态库边界。
//!
//! 所有原始指针和 C 内存释放都集中在这一文件；`corex` 只接收安全工厂。

use std::ffi::{c_char, CStr, CString};
use std::ptr::NonNull;

use tuneux_corex::{AudioParams, DecodeError, DecoderBackend, MediaSource, ProbeTags};

#[repr(C)]
struct TxFfmpegDecoder {
    _private: [u8; 0],
}

#[repr(C)]
#[derive(Default)]
struct TxFfmpegParams {
    duration_seconds: f64,
    sample_rate: u32,
    bits_per_sample: u32,
    track_id: u32,
    channels: u16,
}

const _: [(); 24] = [(); std::mem::size_of::<TxFfmpegParams>()];

#[cfg_attr(target_os = "android", link(name = "tuneux_ffmpeg_bridge"))]
#[cfg_attr(
    target_os = "ios",
    link(name = "tuneux_ffmpeg_bridge", kind = "framework")
)]
extern "C" {
    fn tx_ffmpeg_open_fd(
        fd: i32,
        hint: *const c_char,
        params: *mut TxFfmpegParams,
        error: *mut c_char,
        error_capacity: usize,
    ) -> *mut TxFfmpegDecoder;
    fn tx_ffmpeg_codec_name(decoder: *const TxFfmpegDecoder) -> *const c_char;
    fn tx_ffmpeg_next(
        decoder: *mut TxFfmpegDecoder,
        samples: *mut *mut f32,
        sample_count: *mut usize,
        error: *mut c_char,
        error_capacity: usize,
    ) -> i32;
    fn tx_ffmpeg_seek(
        decoder: *mut TxFfmpegDecoder,
        seconds: f64,
        error: *mut c_char,
        error_capacity: usize,
    ) -> i32;
    fn tx_ffmpeg_tag(decoder: *mut TxFfmpegDecoder, key: *const c_char) -> *mut c_char;
    fn tx_ffmpeg_cover(
        decoder: *mut TxFfmpegDecoder,
        data: *mut *mut u8,
        sample_count: *mut usize,
        mime: *mut c_char,
        mime_capacity: usize,
    ) -> i32;
    fn tx_ffmpeg_free_buffer(data: *mut c_char);
    fn tx_ffmpeg_free_samples(samples: *mut f32);
    fn tx_ffmpeg_close(decoder: *mut TxFfmpegDecoder);
}

pub(crate) fn install() {
    let _ = tuneux_corex::register_mobile_ffmpeg_factory(open);
    let _ = tuneux_corex::register_mobile_ffmpeg_metadata_factory(probe_metadata);
}

struct NativeFfmpegBackend {
    handle: NonNull<TxFfmpegDecoder>,
    params: AudioParams,
    tags: ProbeTags,
}

// SAFETY：句柄只由解码线程独占使用，不在线程间共享；移动所有权不会并发访问。
unsafe impl Send for NativeFfmpegBackend {}

fn take_error(buffer: &[c_char]) -> String {
    if buffer.first().copied().unwrap_or(0) == 0 {
        return "FFmpeg 未提供错误详情".to_string();
    }
    // SAFETY：桥接函数始终用 vsnprintf 写入有界 NUL 结尾缓冲。
    unsafe { CStr::from_ptr(buffer.as_ptr()) }
        .to_string_lossy()
        .into_owned()
}

fn read_tag(handle: NonNull<TxFfmpegDecoder>, key: &'static [u8]) -> Option<String> {
    let pointer = unsafe { tx_ffmpeg_tag(handle.as_ptr(), key.as_ptr().cast()) };
    let pointer = NonNull::new(pointer)?;
    // SAFETY：标签由桥复制为 NUL 结尾字符串；复制后立即归还同一分配器。
    let text = unsafe { CStr::from_ptr(pointer.as_ptr()) }
        .to_string_lossy()
        .into_owned();
    unsafe { tx_ffmpeg_free_buffer(pointer.as_ptr()) };
    (!text.trim().is_empty()).then_some(text)
}

/// 按多个候选键名读取标签：各容器对同一语义的键名写法不一
///（ID3 用下划线、APE 用空格、WMA 用 `WM/` 前缀等），取第一个非空值。
fn read_tag_any(handle: NonNull<TxFfmpegDecoder>, keys: &[&'static [u8]]) -> Option<String> {
    keys.iter().find_map(|key| read_tag(handle, key))
}

/// 取字符串开头的十进制数字（`1/2` → 1）；与 corex 的解析同口径。
fn parse_leading_u32(value: &str) -> Option<u32> {
    value
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .ok()
}

/// 碟号原文拆成（碟号, 碟数）：`1/2` → (1, 2)；无 `/` 时碟数留空。
fn disc_parts(value: &str) -> (Option<u32>, Option<u32>) {
    match value.split_once('/') {
        Some((number, total)) => (parse_leading_u32(number), parse_leading_u32(total)),
        None => (parse_leading_u32(value), None),
    }
}

/// 从日期原文里解析年份：逐段看数字串，取每段前四位，落在 1000–9999（含边界）。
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

fn read_cover(handle: NonNull<TxFfmpegDecoder>) -> Option<(Vec<u8>, String)> {
    let mut data = std::ptr::null_mut();
    let mut sample_count = 0usize;
    let mut mime = [0 as c_char; 32];
    // SAFETY：句柄有效，三个输出对象在调用期间都可写。
    let result = unsafe {
        tx_ffmpeg_cover(
            handle.as_ptr(),
            &mut data,
            &mut sample_count,
            mime.as_mut_ptr(),
            mime.len(),
        )
    };
    if result <= 0 {
        return None;
    }
    let data = NonNull::new(data)?;
    // SAFETY：桥保证 data 指向 sample_count 个有效字节；复制后用桥函数释放。
    let bytes = unsafe { std::slice::from_raw_parts(data.as_ptr(), sample_count) }.to_vec();
    unsafe { tx_ffmpeg_free_buffer(data.as_ptr().cast()) };
    let mime = unsafe { CStr::from_ptr(mime.as_ptr()) }
        .to_string_lossy()
        .into_owned();
    Some((bytes, mime))
}

fn open_backend(source: &MediaSource) -> Result<NativeFfmpegBackend, DecodeError> {
    let owned = source.open_owned_fd()?;
    let hint = CString::new(source.hint())
        .map_err(|_| DecodeError::Unsupported("音源名称包含 NUL 字符".to_string()))?;
    let mut raw_params = TxFfmpegParams::default();
    let mut error = [0 as c_char; 512];
    use std::os::fd::IntoRawFd;
    // SAFETY：owned 的所有权移交给桥；无论打开成败，桥都会关闭该副本。
    // raw_params 与 error 在调用期间可写且布局与 C 声明一致。
    let handle = unsafe {
        tx_ffmpeg_open_fd(
            owned.into_raw_fd(),
            hint.as_ptr(),
            &mut raw_params,
            error.as_mut_ptr(),
            error.len(),
        )
    };
    let handle = NonNull::new(handle).ok_or_else(|| {
        DecodeError::Unsupported(format!("移动端 FFmpeg 打开失败：{}", take_error(&error)))
    })?;
    // SAFETY：打开成功后句柄有效，编码名由该句柄持有且以 NUL 结尾。
    let codec_name = unsafe { CStr::from_ptr(tx_ffmpeg_codec_name(handle.as_ptr())) }
        .to_string_lossy()
        .into_owned();
    let params = AudioParams::new(
        Some(raw_params.sample_rate),
        Some(raw_params.channels),
        (raw_params.bits_per_sample > 0).then_some(raw_params.bits_per_sample),
        codec_name,
        raw_params.track_id,
        (raw_params.duration_seconds >= 0.0 && raw_params.duration_seconds.is_finite())
            .then_some(raw_params.duration_seconds),
    );
    // 扩展标签与原生探测对齐：专辑艺术家、碟号 / 碟数、日期 / 年份、作曲、指挥、演奏者。
    // 此前只有 title / artist / genre / album / track / lyrics / cover，
    // APE、WMA 等只能走 FFmpeg 的格式在属性弹窗里缺这些字段。
    let (disc_number, disc_total) = read_tag_any(handle, &[b"disc\0", b"discnumber\0", b"TPOS\0"])
        .map(|value| disc_parts(&value))
        .unwrap_or((None, None));
    let disc_total = disc_total.or_else(|| {
        read_tag_any(handle, &[b"disctotal\0"]).and_then(|value| parse_leading_u32(&value))
    });
    let date = read_tag_any(
        handle,
        &[b"date\0", b"originaldate\0", b"year\0", b"WM/Year\0"],
    );
    let year = read_tag_any(handle, &[b"year\0", b"TYER\0"])
        .and_then(|value| year_from_date(&value))
        .or_else(|| date.as_deref().and_then(year_from_date));
    let tags = ProbeTags {
        title: read_tag(handle, b"title\0"),
        artist: read_tag(handle, b"artist\0").or_else(|| read_tag(handle, b"albumartist\0")),
        genre: read_tag(handle, b"genre\0"),
        album: read_tag(handle, b"album\0"),
        track_number: read_tag(handle, b"track\0")
            .or_else(|| read_tag(handle, b"tracknumber\0"))
            .and_then(|value| {
                value
                    .split('/')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .parse::<u32>()
                    .ok()
            }),
        lyrics: read_tag(handle, b"lyrics\0").or_else(|| read_tag(handle, b"unsyncedlyrics\0")),
        cover: read_cover(handle),
        album_artist: read_tag_any(
            handle,
            &[
                b"albumartist\0",
                b"album_artist\0",
                b"album artist\0",
                b"WM/AlbumArtist\0",
            ],
        ),
        disc_number,
        disc_total,
        date,
        year,
        composer: read_tag_any(handle, &[b"composer\0", b"WM/Composer\0", b"TCOM\0"]),
        conductor: read_tag_any(handle, &[b"conductor\0", b"TPE3\0"]),
        performer: read_tag_any(handle, &[b"performer\0", b"TPE1\0"]),
        ..ProbeTags::default()
    };
    Ok(NativeFfmpegBackend {
        handle,
        params,
        tags,
    })
}

fn open(source: &MediaSource) -> Result<Box<dyn DecoderBackend>, DecodeError> {
    open_backend(source).map(|backend| Box::new(backend) as Box<dyn DecoderBackend>)
}

fn probe_metadata(source: &MediaSource) -> Option<(AudioParams, ProbeTags)> {
    let backend = open_backend(source).ok()?;
    Some((backend.params.clone(), backend.tags.clone()))
}

impl DecoderBackend for NativeFfmpegBackend {
    fn params(&self) -> &AudioParams {
        &self.params
    }

    fn decode_next(&mut self) -> Result<Option<Vec<f32>>, DecodeError> {
        let mut samples = std::ptr::null_mut();
        let mut sample_count = 0usize;
        let mut error = [0 as c_char; 512];
        // SAFETY：句柄有效且由 self 独占；两个输出指针指向有效局部变量。
        let result = unsafe {
            tx_ffmpeg_next(
                self.handle.as_ptr(),
                &mut samples,
                &mut sample_count,
                error.as_mut_ptr(),
                error.len(),
            )
        };
        if result < 0 {
            return Err(DecodeError::Decode(take_error(&error)));
        }
        if result == 0 || sample_count == 0 {
            return Ok(None);
        }
        let samples = NonNull::new(samples)
            .ok_or_else(|| DecodeError::Decode("FFmpeg 返回了空 PCM 指针".to_string()))?;
        // SAFETY：桥保证 samples 指向 sample_count 个有效 f32；复制后立即用桥
        // 提供的释放函数回收，Rust Vec 使用自己的分配器，不发生跨分配器释放。
        let output = unsafe { std::slice::from_raw_parts(samples.as_ptr(), sample_count) }.to_vec();
        unsafe { tx_ffmpeg_free_samples(samples.as_ptr()) };
        Ok(Some(output))
    }

    fn seek(&mut self, secs: f64) -> Result<f64, DecodeError> {
        if !secs.is_finite() || secs < 0.0 {
            return Err(DecodeError::Seek("Seek 秒数必须是非负有限值".to_string()));
        }
        let mut error = [0 as c_char; 512];
        // SAFETY：句柄有效且由 self 独占；错误缓冲在调用期间有效。
        let result =
            unsafe { tx_ffmpeg_seek(self.handle.as_ptr(), secs, error.as_mut_ptr(), error.len()) };
        if result < 0 {
            return Err(DecodeError::Seek(take_error(&error)));
        }
        Ok(secs)
    }
}

impl Drop for NativeFfmpegBackend {
    fn drop(&mut self) {
        // SAFETY：句柄只在 Drop 释放一次，此后不再访问。
        unsafe { tx_ffmpeg_close(self.handle.as_ptr()) };
    }
}
