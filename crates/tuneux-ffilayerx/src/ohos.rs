//! HarmonyOS 的 Node-API/OHAudio 边界。
//!
//! UniFFI 当前不提供 ArkTS 绑定。本模块只承担 C ABI 所有权转换；业务命令、
//! 快照与 DSP 仍走 `FfiEngine` 和 corex。手写 unsafe 全部限制在本文件。

#![cfg(target_env = "ohos")]

use std::ffi::{c_char, c_void, CStr, CString};
use std::ptr::NonNull;
use std::sync::{Arc, Mutex, OnceLock};

use tuneux_corex::{
    OutputBackend, OutputCallback, OutputCallbackFactory, OutputConfig, OutputDevice,
    OutputSampleFormat, OutputStream,
};

use crate::{EngineCommand, FfiEngine};

#[repr(C)]
struct NativeConfig {
    sample_rate: i32,
    channels: i32,
    buffer_frames: i32,
}

#[repr(C)]
#[derive(Default)]
pub struct NativeSnapshot {
    position: f64,
    duration: f64,
    sample_rate: u32,
    channels: u16,
    playing: u8,
    at_eof: u8,
    bitstream: u8,
}

type WriteCallback = unsafe extern "C" fn(*mut c_void, *mut f32, usize);
type DropCallback = unsafe extern "C" fn(*mut c_void);

extern "C" {
    fn tuneux_ohos_native_create(requested: NativeConfig, actual: *mut NativeConfig)
        -> *mut c_void;
    fn tuneux_ohos_native_set_callback(
        stream: *mut c_void,
        userdata: *mut c_void,
        write: Option<WriteCallback>,
        drop: Option<DropCallback>,
    ) -> i32;
    fn tuneux_ohos_native_start(stream: *mut c_void) -> i32;
    fn tuneux_ohos_native_pause(stream: *mut c_void) -> i32;
    /// 只读诊断：返回 OH_AudioStream_State 数值；取不到为 -1。
    fn tuneux_ohos_native_state(stream: *mut c_void) -> i32;
    fn tuneux_ohos_native_destroy(stream: *mut c_void);
}

pub(crate) fn backend() -> Box<dyn OutputBackend> {
    Box::new(OhosBackend)
}

struct OhosBackend;
struct OhosDevice;

impl OutputBackend for OhosBackend {
    fn default_device(&self) -> Result<Box<dyn OutputDevice>, String> {
        Ok(Box::new(OhosDevice))
    }
}

impl OutputDevice for OhosDevice {
    fn name(&self) -> Option<String> {
        Some("OHAudio 默认输出".to_string())
    }

    fn default_output_config(&self) -> Result<OutputConfig, String> {
        Ok(OutputConfig {
            sample_rate: 48_000,
            channels: 2,
            sample_format: OutputSampleFormat::F32,
            buffer_size: Some(1024),
        })
    }

    fn supports_sample_rate(&self, sample_rate: u32) -> bool {
        (8_000..=192_000).contains(&sample_rate)
    }

    fn build_output(
        &self,
        config: OutputConfig,
        callback: OutputCallbackFactory,
    ) -> Result<Box<dyn OutputStream>, String> {
        if config.sample_format != OutputSampleFormat::F32 || config.channels == 0 {
            return Err("OHAudio 桥只接受非零声道的 f32 内核缓冲".to_string());
        }
        let requested = NativeConfig {
            sample_rate: config.sample_rate as i32,
            channels: i32::from(config.channels),
            buffer_frames: config.buffer_size.unwrap_or(1024) as i32,
        };
        let mut actual = NativeConfig {
            sample_rate: 0,
            channels: 0,
            buffer_frames: 0,
        };
        // SAFETY：requested 按值传递，actual 指向有效可写结构；返回句柄仅由
        // 当前音频线程持有，并在 NativeStream::drop 中释放一次。
        let raw = unsafe { tuneux_ohos_native_create(requested, &mut actual) };
        let raw = NonNull::new(raw).ok_or_else(|| "OHAudio 建流失败".to_string())?;
        if actual.sample_rate <= 0 || actual.channels <= 0 {
            // SAFETY：raw 刚由 native_create 返回且尚未启动。
            unsafe { tuneux_ohos_native_destroy(raw.as_ptr()) };
            return Err("OHAudio 返回了无效的设备参数".to_string());
        }
        let actual = OutputConfig {
            sample_rate: actual.sample_rate as u32,
            channels: actual.channels as u16,
            sample_format: OutputSampleFormat::F32,
            buffer_size: u32::try_from(actual.buffer_frames).ok(),
        };
        let process = callback(actual);
        let userdata = Box::into_raw(Box::new(process)) as *mut c_void;
        // SAFETY：userdata 来自 Box<OutputCallback>；write/drop 使用同一类型
        // 还原，destroy 在流停止后执行且只调用一次。
        let result = unsafe {
            tuneux_ohos_native_set_callback(raw.as_ptr(), userdata, Some(write_pcm), Some(drop_pcm))
        };
        if result != 0 {
            // SAFETY：回调未成功交给 native，所有权仍由本函数负责。
            unsafe { drop_pcm(userdata) };
            // SAFETY：raw 尚未启动，此处直接释放。
            unsafe { tuneux_ohos_native_destroy(raw.as_ptr()) };
            return Err(format!("OHAudio 注册 PCM 回调失败：{result}"));
        }
        Ok(Box::new(NativeStream {
            raw,
            config: actual,
        }))
    }
}

struct NativeStream {
    raw: NonNull<c_void>,
    config: OutputConfig,
}

impl OutputStream for NativeStream {
    fn config(&self) -> OutputConfig {
        self.config
    }

    fn play(&self) -> Result<(), String> {
        // SAFETY：句柄在 self 生命周期内有效，控制调用只在 corex 音频线程。
        let result = unsafe { tuneux_ohos_native_start(self.raw.as_ptr()) };
        if result == 0 {
            return Ok(());
        }
        // 失败时只读地取流的真实状态附入错误：用于区分「时机过早」与
        // 「该状态下不允许启动」——两者修法不同，不能靠猜。
        // SAFETY：同上；诊断调用不改变流状态。
        let state = unsafe { tuneux_ohos_native_state(self.raw.as_ptr()) };
        Err(format!(
            "OHAudio 状态码 {result}（启动失败时流状态={}）",
            state_name(state)
        ))
    }

    fn pause(&self) -> Result<(), String> {
        // SAFETY：同 play。
        let result = unsafe { tuneux_ohos_native_pause(self.raw.as_ptr()) };
        if result == 0 {
            return Ok(());
        }
        // SAFETY：同上；诊断调用不改变流状态。
        let state = unsafe { tuneux_ohos_native_state(self.raw.as_ptr()) };
        Err(format!(
            "OHAudio 状态码 {result}（暂停失败时流状态={}）",
            state_name(state)
        ))
    }
}

impl Drop for NativeStream {
    fn drop(&mut self) {
        // SAFETY：本对象独占句柄，Drop 只执行一次；native_destroy 负责停止、
        // 释放 OHAudio，再销毁回调所有权。
        unsafe { tuneux_ohos_native_destroy(self.raw.as_ptr()) };
    }
}

/// OH_AudioStream_State 数值转名称（native_audiostream_base.h 的枚举顺序）。
fn state_name(state: i32) -> &'static str {
    match state {
        0 => "NEW",
        1 => "PREPARED",
        2 => "RUNNING",
        3 => "STOPPED",
        4 => "RELEASED",
        5 => "PAUSED",
        _ => "未知",
    }
}

unsafe extern "C" fn write_pcm(userdata: *mut c_void, data: *mut f32, samples: usize) {
    if userdata.is_null() || data.is_null() {
        return;
    }
    // SAFETY：native 只在已启动且句柄存活期间调用；samples 是其为本回调
    // 预分配缓冲的元素数，控制面不会在回调进行时销毁本对象。
    let callback = unsafe { &mut *(userdata as *mut OutputCallback) };
    let data = unsafe { std::slice::from_raw_parts_mut(data, samples) };
    data.fill(0.0);
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| callback(data)));
}

unsafe extern "C" fn drop_pcm(userdata: *mut c_void) {
    if !userdata.is_null() {
        // SAFETY：与 build_output 的 Box::into_raw 配对，只还原一次。
        drop(unsafe { Box::from_raw(userdata as *mut OutputCallback) });
    }
}

static ENGINE: OnceLock<Mutex<Option<Arc<FfiEngine>>>> = OnceLock::new();
static LAST_ERROR: Mutex<Option<CString>> = Mutex::new(None);

fn engine_slot() -> &'static Mutex<Option<Arc<FfiEngine>>> {
    ENGINE.get_or_init(|| Mutex::new(None))
}

fn set_error(message: impl Into<String>) {
    if let Ok(mut slot) = LAST_ERROR.lock() {
        *slot = Some(CString::new(message.into().replace('\0', " ")).unwrap_or_default());
    }
}

fn with_engine(command: EngineCommand) -> i32 {
    let Ok(guard) = engine_slot().lock() else {
        set_error("引擎锁不可用");
        return -1;
    };
    let Some(engine) = guard.as_ref() else {
        set_error("引擎尚未启动");
        return -2;
    };
    engine.send(command);
    0
}

fn ensure_engine() -> i32 {
    let needs_create = engine_slot()
        .lock()
        .map(|guard| guard.is_none())
        .unwrap_or(false);
    if needs_create {
        match FfiEngine::new(0.7) {
            Ok(engine) => {
                if let Ok(mut guard) = engine_slot().lock() {
                    *guard = Some(engine);
                }
            }
            Err(error) => {
                set_error(error.to_string());
                return -3;
            }
        }
    }
    0
}

/// 原生壳加载后先核对的 FFI ABI 版本。
#[no_mangle]
pub extern "C" fn tuneux_ohos_ffi_abi() -> u32 {
    crate::FFI_ABI
}

/// 设置应用沙盒内的诊断日志路径并启用滚动日志。
///
/// # Safety
/// `path` 必须是当前调用期间有效的 NUL 结尾字符串。
#[no_mangle]
pub unsafe extern "C" fn tuneux_ohos_enable_log(path: *const c_char) -> i32 {
    if path.is_null() {
        set_error("日志路径为空");
        return -1;
    }
    // SAFETY：由本函数调用契约保证；字符串只在当前调用内借用。
    let path = unsafe { CStr::from_ptr(path) }
        .to_string_lossy()
        .into_owned();
    let ready = ensure_engine();
    if ready != 0 {
        return ready;
    }
    let Ok(guard) = engine_slot().lock() else {
        set_error("引擎锁不可用");
        return -1;
    };
    let Some(engine) = guard.as_ref() else {
        set_error("引擎尚未启动");
        return -2;
    };
    if engine.enable_diagnostic_log(path) {
        0
    } else {
        set_error("诊断日志创建失败");
        -4
    }
}

/// Node-API 起播入口；路径必须是应用进程可读的本地文件。
///
/// # Safety
/// `path` 必须是当前调用期间有效的 NUL 结尾字符串。
#[no_mangle]
pub unsafe extern "C" fn tuneux_ohos_play(path: *const c_char) -> i32 {
    if path.is_null() {
        set_error("播放路径为空");
        return -1;
    }
    // SAFETY：由本函数调用契约保证；字符串只在当前调用内借用。
    let path = unsafe { CStr::from_ptr(path) }
        .to_string_lossy()
        .into_owned();
    let ready = ensure_engine();
    if ready != 0 {
        return ready;
    }
    with_engine(EngineCommand::Play { path })
}

/// Node-API 描述符起播入口；描述符所有权随命令移交内核。
///
/// # Safety
/// `hint` 必须是当前调用期间有效的 NUL 结尾字符串，`fd` 必须处于打开状态。
#[no_mangle]
pub unsafe extern "C" fn tuneux_ohos_play_fd(fd: i32, hint: *const c_char) -> i32 {
    if fd < 0 {
        set_error("无效的文件描述符");
        return -1;
    }
    if hint.is_null() {
        set_error("音源名称为空");
        return -1;
    }
    // SAFETY：由本函数调用契约保证；名称只在当前调用内复制。
    let hint = unsafe { CStr::from_ptr(hint) }
        .to_string_lossy()
        .into_owned();
    let ready = ensure_engine();
    if ready != 0 {
        return ready;
    }
    with_engine(EngineCommand::PlayFd { fd, hint })
}

#[no_mangle]
pub extern "C" fn tuneux_ohos_pause() -> i32 {
    with_engine(EngineCommand::Pause)
}

#[no_mangle]
pub extern "C" fn tuneux_ohos_resume() -> i32 {
    with_engine(EngineCommand::Resume)
}

#[no_mangle]
pub extern "C" fn tuneux_ohos_stop() -> i32 {
    with_engine(EngineCommand::Stop)
}

/// 取一次快照；不跨线程回调 ArkTS。
///
/// # Safety
/// `out` 必须为空或指向有效的 `NativeSnapshot` 可写内存。
#[no_mangle]
pub unsafe extern "C" fn tuneux_ohos_snapshot(out: *mut NativeSnapshot) -> i32 {
    if out.is_null() {
        return -1;
    }
    let Ok(guard) = engine_slot().lock() else {
        return -2;
    };
    let Some(engine) = guard.as_ref() else {
        return -3;
    };
    let snapshot = engine.snapshot();
    // SAFETY：由本函数调用契约保证 out 可写，字段均为固定宽度 POD。
    unsafe {
        out.write(NativeSnapshot {
            position: snapshot.position_s,
            duration: snapshot.duration_s,
            sample_rate: snapshot.src_sample_rate.unwrap_or(0),
            channels: snapshot.src_channels.unwrap_or(0),
            playing: u8::from(snapshot.playing),
            at_eof: u8::from(snapshot.at_eof),
            bitstream: u8::from(snapshot.bitstream),
        });
    }
    0
}

/// 复制并清除最近错误；返回 0 表示无错误，1 表示已取出错误，负数为参数错误。
///
/// # Safety
/// `buffer` 必须为空或指向容量至少为 `capacity` 的可写内存。
#[no_mangle]
pub unsafe extern "C" fn tuneux_ohos_take_error(buffer: *mut c_char, capacity: usize) -> i32 {
    if buffer.is_null() || capacity == 0 {
        return -1;
    }
    // SAFETY：由调用方提供容量，首字节始终写 NUL。
    unsafe { buffer.write(0) };
    // 锁序固定为「引擎 → 错误槽」（与 with_engine 一致）：先取引擎错误并
    // 释放引擎锁，再锁错误槽；此前本函数持错误槽再取引擎锁，与 with_engine
    // 的加锁顺序相反，并发时互锁。
    let engine_error = engine_slot()
        .lock()
        .ok()
        .and_then(|guard| guard.as_ref().and_then(|engine| engine.take_last_error()));
    let Ok(mut last) = LAST_ERROR.lock() else {
        return -2;
    };
    let error = last
        .take()
        .map(|value| value.to_string_lossy().into_owned())
        .or(engine_error);
    let Some(error) = error else {
        return 0;
    };
    let bytes = error.replace('\0', " ").into_bytes();
    let count = bytes.len().min(capacity - 1);
    // SAFETY：源字节有效，目标容量已检查，目标与源不重叠。
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), buffer.cast::<u8>(), count);
        buffer.add(count).write(0);
    }
    1
}

/// 文件内部标签（C ABI）。字符串由本层分配，调用方用完必须经 `tuneux_ohos_free_tags`
/// 归还；读取失败时各指针为空，释放同样安全。
#[repr(C)]
pub struct NativeTags {
    title: *mut c_char,
    artist: *mut c_char,
    album: *mut c_char,
    track_number: i32,
}

fn tags_c_string(value: Option<String>) -> *mut c_char {
    value
        .and_then(|text| CString::new(text).ok())
        .map_or(std::ptr::null_mut(), CString::into_raw)
}

/// 把探测结果写入调用方的结构；无论成败都先把结构清零，保证释放安全。
fn fill_tags(out: *mut NativeTags, metadata: Option<crate::TrackMetadata>) -> i32 {
    if out.is_null() {
        return -1;
    }
    // SAFETY：由本函数调用契约保证 out 可写；全零结构对调用方是合法的「空标签」。
    unsafe { out.write(std::mem::zeroed()) };
    let Some(metadata) = metadata else {
        return -2;
    };
    let tags = NativeTags {
        title: tags_c_string(metadata.title),
        artist: tags_c_string(metadata.artist),
        album: tags_c_string(metadata.album),
        track_number: metadata
            .track_number
            .and_then(|number| i32::try_from(number).ok())
            .unwrap_or(0),
    };
    // SAFETY：out 已检查非空且可写。
    unsafe { out.write(tags) };
    0
}

/// 读取本地路径文件的内部标签（只读容器头与标签，不解码音频）。0 表示已读取，负数为失败。
///
/// # Safety
/// `path` 必须是当前调用期间有效的 NUL 结尾字符串，`out` 必须指向可写的 `NativeTags`。
#[no_mangle]
pub unsafe extern "C" fn tuneux_ohos_probe_path(path: *const c_char, out: *mut NativeTags) -> i32 {
    let metadata = if path.is_null() {
        None
    } else {
        // SAFETY：由本函数调用契约保证；字符串只在当前调用内借用。
        let path = unsafe { CStr::from_ptr(path) }
            .to_string_lossy()
            .into_owned();
        crate::probe_track(path)
    };
    fill_tags(out, metadata)
}

/// 读取已打开文件描述符的内部标签；描述符所有权随调用移交本层（无论成败都会关闭）。
/// 0 表示已读取，负数为失败。
///
/// # Safety
/// `hint` 必须是当前调用期间有效的 NUL 结尾字符串（可为空指针），`fd` 处于打开状态，
/// `out` 必须指向可写的 `NativeTags`。
#[no_mangle]
pub unsafe extern "C" fn tuneux_ohos_probe_fd(
    fd: i32,
    hint: *const c_char,
    out: *mut NativeTags,
) -> i32 {
    if fd < 0 {
        return fill_tags(out, None);
    }
    let hint = if hint.is_null() {
        String::new()
    } else {
        // SAFETY：由本函数调用契约保证；名称只在当前调用内复制。
        unsafe { CStr::from_ptr(hint) }
            .to_string_lossy()
            .into_owned()
    };
    if hint.is_empty() {
        use std::os::fd::{FromRawFd, OwnedFd};
        // SAFETY：所有权由调用方移交；没有名称无法判定格式，直接归还描述符。
        drop(unsafe { OwnedFd::from_raw_fd(fd) });
        return fill_tags(out, None);
    }
    fill_tags(out, crate::probe_track_fd(fd, hint))
}

/// 归还 `tuneux_ohos_probe_path` / `tuneux_ohos_probe_fd` 输出的字符串；
/// 传入全零结构同样安全。
///
/// # Safety
/// `tags` 必须是上述函数写入的结构，且尚未经本函数释放过。
#[no_mangle]
pub unsafe extern "C" fn tuneux_ohos_free_tags(tags: NativeTags) {
    for pointer in [tags.title, tags.artist, tags.album] {
        if !pointer.is_null() {
            // SAFETY：指针来自 CString::into_raw，与 from_raw 配对且只在此处释放一次。
            drop(unsafe { CString::from_raw(pointer) });
        }
    }
}

static FINGERPRINT: Mutex<(bool, Option<String>)> = Mutex::new((false, None));

/// 后台计算与桌面相同的 corex 解码指纹；ArkUI 只轮询结果，不阻塞主线程。
///
/// # Safety
/// `path` 必须是当前调用期间有效的 NUL 结尾字符串。
#[no_mangle]
pub unsafe extern "C" fn tuneux_ohos_fingerprint_start(path: *const c_char) -> i32 {
    if path.is_null() {
        return -1;
    }
    // SAFETY：由本函数调用契约保证，随后立即转为拥有所有权的字符串。
    let path = unsafe { CStr::from_ptr(path) }
        .to_string_lossy()
        .into_owned();
    let Ok(mut state) = FINGERPRINT.lock() else {
        return -2;
    };
    if state.0 {
        return -3;
    }
    state.0 = true;
    state.1 = None;
    drop(state);
    std::thread::spawn(move || {
        let result = match crate::decode_fingerprint(path) {
            Ok(value) => format!("{} / {} 样本", value.hash, value.samples),
            Err(error) => format!("指纹计算失败：{error}"),
        };
        if let Ok(mut state) = FINGERPRINT.lock() {
            state.0 = false;
            state.1 = Some(result);
        }
    });
    0
}

/// 取后台指纹结果：1 = 完成，0 = 尚无结果，-1 = 计算中。
///
/// # Safety
/// `buffer` 必须为空或指向容量至少为 `capacity` 的可写内存。
#[no_mangle]
pub unsafe extern "C" fn tuneux_ohos_fingerprint_result(
    buffer: *mut c_char,
    capacity: usize,
) -> i32 {
    if buffer.is_null() || capacity == 0 {
        return -2;
    }
    // SAFETY：调用方保证至少 capacity 字节可写。
    unsafe { buffer.write(0) };
    let Ok(mut state) = FINGERPRINT.lock() else {
        return -3;
    };
    if state.0 {
        return -1;
    }
    let Some(result) = state.1.take() else {
        return 0;
    };
    let bytes = result.into_bytes();
    let count = bytes.len().min(capacity - 1);
    // SAFETY：目标容量已检查，源字符串在本次调用中保持有效。
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), buffer.cast::<u8>(), count);
        buffer.add(count).write(0);
    }
    1
}
