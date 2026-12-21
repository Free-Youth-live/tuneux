//! 解码线程：常驻解码循环 + 文件加载与状态机。
//!
//! 从 engine_thread.rs 拆分。解码线程独占 HeapProd（不可 Clone，必须固定线程），
//! 持 current/resampler/analyzer/preloaded 跨迭代状态；SharedState 以 Arc 共享。
//!
//! - try_load：Load / LoadAndSeek 共用（建解码器 + 重采样器）
//! - decoder_loop：主循环（解码 → 通道适配 → 重采样 → push_all → ReplayGain 分析）

use std::sync::atomic::{AtomicBool, Ordering};

use std::sync::Arc;
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender};
use ringbuf::{traits::*, HeapProd};

use super::super::resample::Resample;
use super::super::{DecoderCmd, SharedState};
use super::sample_utils::{adapt_channels, push_all};
use super::CurrentTrack;
use crate::audio::codec::{open_backend, DecoderBackend};

/// ReplayGain 目标响度（LUFS）：-14 为流媒体兼容标准（Spotify 等）。
const RG_TARGET_LUFS: f64 = -14.0;

/// Gapless 预载槽位元素：路径 + 解码后端 + 可选区间（start_secs, end_secs；
/// 整文件预载为 None）。路径随槽位保留：无缝切换后经「当前曲目」通知
/// 同步给音频线程（其设备热切换 reload 需要新曲路径/区间）。
type PreloadedSlot = (
    std::path::PathBuf,
    Box<dyn DecoderBackend>,
    Option<(f64, Option<f64>)>,
);

/// ReplayGain 分析器用的有效采样率：优先取流的真实采样率（原生采样率直通
/// 会在重建流时改变它），未设置（0）时回退 spawn 捕获值。与 try_load 的
/// 重采样判定同口径，保证 K 加权滤波器/块长与推入样本的实际速率一致。
fn analyzer_rate(state: &Arc<SharedState>, device_sample_rate: u32) -> u32 {
    let s = state.stream_sample_rate();
    if s > 0 {
        s
    } else {
        device_sample_rate
    }
}

/// 当前流通道数：优先 SharedState（spawn / 设备热切换重建时写入），
/// 未设置（0）回退 spawn 捕获值。解码线程的通道适配 / ring 交错 /
/// 重采样器构建 / 响度分析器一律以此为准——热切换后与流同源，
/// 不会变速变调。
fn current_channels(state: &SharedState, fallback: usize) -> usize {
    let c = state.stream_channels();
    if c > 0 {
        c as usize
    } else {
        fallback
    }
}

/// 无缝切换时仍留在环中的旧曲帧数：尝试推入量须先扣除放弃样本，
/// 再减去回调已消费量；任一步都饱和，异常计数不得下溢。
fn tail_frames_after_drops(
    pushed: u64,
    dropped_samples: usize,
    channels: usize,
    played: u64,
) -> u64 {
    let dropped_frames = (dropped_samples / channels.max(1)) as u64;
    pushed.saturating_sub(dropped_frames).saturating_sub(played)
}

pub(super) fn try_load(
    path: &std::path::Path,
    current: &mut Option<Box<dyn DecoderBackend>>,
    resampler: &mut Option<Resample>,
    state: &Arc<SharedState>,
    failed_tx: &Sender<()>,
    device_sample_rate: u32,
    device_channels: usize,
) -> bool {
    try_load_source(
        &crate::audio::MediaSource::from_path(path),
        current,
        resampler,
        state,
        failed_tx,
        device_sample_rate,
        device_channels,
    )
}

/// 媒体源版装载（SAF 描述符 / 内存流等）：与 Path 版共用同一条
/// 解码/重采样/状态同步链路，仅打开方式改为 MediaSource 工厂。
pub(super) fn try_load_source(
    source: &crate::audio::MediaSource,
    current: &mut Option<Box<dyn DecoderBackend>>,
    resampler: &mut Option<Resample>,
    state: &Arc<SharedState>,
    failed_tx: &Sender<()>,
    device_sample_rate: u32,
    device_channels: usize,
) -> bool {
    let started_at = std::time::Instant::now();
    state.diagnostic_log("decoder_load_begin", source.hint());
    let loaded = try_load_source_inner(
        source,
        current,
        resampler,
        state,
        failed_tx,
        device_sample_rate,
        device_channels,
    );
    state.diagnostic_log(
        "decoder_load_done",
        &format!(
            "source={} loaded={loaded} elapsed_ms={}",
            source.hint(),
            started_at.elapsed().as_millis()
        ),
    );
    loaded
}

fn try_load_source_inner(
    source: &crate::audio::MediaSource,
    current: &mut Option<Box<dyn DecoderBackend>>,
    resampler: &mut Option<Resample>,
    state: &Arc<SharedState>,
    failed_tx: &Sender<()>,
    device_sample_rate: u32,
    device_channels: usize,
) -> bool {
    match crate::audio::open_backend_source(source) {
        Ok(dec) => {
            // 取当前流的实际采样率（SharedState.stream_sample_rate）。
            // 此值由音频线程在流初始化/重建时写入——解码线程不能用
            // spawn 时捕获的 device_sample_rate 判断是否需要重采样，
            // 因为原生采样率直通功能会在换曲时重建流、改变采样率。
            // 初始值为 0（尚未设置）时用 spawn 捕获值兜底。
            let stream_sr = state.stream_sample_rate();
            let effective_device_sr = if stream_sr > 0 {
                stream_sr
            } else {
                device_sample_rate
            };
            let file_sample_rate = dec.params().sample_rate.unwrap_or(effective_device_sr);
            // 文件通道数不在此处读取：通道适配与重采样通道数一律以设备通道数为准
            //（解码循环里 adapt_channels 恒输出 device_channels 路交错，单声道已上混）。
            // 若文件采样率 ≠ 设备采样率，必须建重采样器；建失败
            // 不能降级（直接播会变调变速），按"无法播放"处理。
            let need_resample = file_sample_rate != effective_device_sr;
            let (new_resampler, init_ok) = if need_resample {
                // 重采样器通道数必须与送入数据的实际通道数一致：解码循环里
                // adapt_channels 恒输出当前流通道数路交错（单声道已上混），
                // 若按文件通道数建重采样器，滤波窗口会跨越 L/R 交替样本造成串扰。
                let dev_ch = current_channels(state, device_channels);
                match Resample::new(file_sample_rate, effective_device_sr, dev_ch, 1024) {
                    Ok(r) => (Some(r), true),
                    Err(_) => (None, false),
                }
            } else {
                (None, true)
            };
            if init_ok {
                *resampler = new_resampler;
                // 推时长到 SharedState，让 UI 在播放前就能显示时长。
                if let Some(dur) = dec.params().duration {
                    state.set_duration(dur);
                } else {
                    // 无时长元数据（如 Opus 后端，或 FFmpeg 探测失败的回退路径）：
                    // 清零，避免残留上一曲时长。
                    state.set_duration(0.0);
                }
                // 源参数快照前传：UI 技术参数行在元数据探测缺失时回落显示
                //（FFmpeg 长尾格式在文件探测层返回 None）。
                state.set_src_params(Some(dec.params().clone()));
                *current = Some(dec);
                true
            } else {
                // 初始化失败：清空状态并通知主线程，与打开失败
                // 走同一条"无法播放"路径（finished 事件）
                *current = None;
                // 重采样器一并清空，维持"失败即清空"的状态不变量
                // （否则残留的上一曲 resampler 会在下次 Load 前被
                // decode 分支读到——虽然 current=None 使其不可达，
                // 但保持显式清理更不易出错）。
                *resampler = None;
                state.set_src_params(None);
                // 错误信息用实际生效的设备采样率（直通后可能与初始值不同），
                // 与上方 effective_device_sr 的取值口径一致。
                state.set_last_error(format!(
                    "重采样器初始化失败（{file_sample_rate}→{effective_device_sr} Hz）"
                ));
                state.signal_playback_finished();
                let _ = failed_tx.send(());
                false
            }
        }
        Err(e) => {
            *current = None;
            *resampler = None; // 同上：失败即清空
            state.set_src_params(None); // 同上：源参数快照一并清空
                                        // 把错误暴露给 UI：让用户知道"刚才那首被跳过了"，
                                        // 而不是默默下一首。path 用 file_name() 截短避免整路径刷屏。
                                        // 源名截短避免整路径刷屏（Path 取文件名，Fd/Memory 取 hint）。
            let fname = source.hint().to_string();
            state.set_last_error(format!("打开失败 [{fname}]：{e}"));
            state.signal_playback_finished(); // 通知音频线程暂停
            let _ = failed_tx.send(()); // 通知主线程（无法播放）
            false
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn decoder_loop(
    mut producer: HeapProd<f32>,
    dec_cmd_rx: Receiver<DecoderCmd>,
    state: Arc<SharedState>,
    finished_tx: Sender<()>,
    failed_tx: Sender<()>,
    track_switched_tx: Sender<()>,
    cur_track_tx: Sender<Option<CurrentTrack>>,
    close: Arc<AtomicBool>,
    device_sample_rate: u32,
    device_channels: usize,
) {
    // 当前打开的解码器与重采样器。文件采样率/通道数仅在 Load 时使用，
    // 不需要跨命令保持（重采样器内部已封装这些信息）。
    let mut current: Option<Box<dyn DecoderBackend>> = None;
    let mut resampler: Option<Resample> = None;
    // 是否应继续解码当前文件
    let mut decoding: bool = false;
    // 是否处于"EOF 后排空等待"状态：解码已结束，但 ringbuf 里还有
    // 未播出的样本（容量约 2 秒、背压让它常态接近满），必须等回调
    // 消费完（occupied_len == 0）才上报"播放结束"。
    // 不能 EOF 就立即 signal_playback_finished / finished_tx——否则音频
    // 线程会 pause 流、回调停止消费，ringbuf 里那 ~2 秒尾巴永远播不出来，
    // 换曲时又被 consumer.clear() 直接丢弃（每首歌结尾被吞 2 秒）。
    let mut draining: bool = false;
    // Gapless 预载槽：EOF 时若就绪且采样率一致，无缝切换到该后端继续解码。
    // 手动 Play/Seek/Stop 会清空预载（避免陈旧预载误切换）。
    let mut preloaded: Option<PreloadedSlot> = None;
    // 当前文件的采样率（Load 时记录，用于无缝切换的采样率一致性判断）。
    let mut current_rate: Option<u32> = None;
    // ReplayGain 流式响度分析器：Load 时创建，feed 解码样本，曲目结束取增益。
    let mut analyzer: Option<super::super::rg::LoudnessAnalyzer> = None;
    // PlayRange 区间状态（LoadRange 设置；Load / LoadAndSeek / Stop 清空）：
    // 终点按「重采样前、文件采样率」在源文件时间轴累计——cue 的 INDEX 时间
    // 是源率口径，若在重采样后按设备率累计会偏差约 8.8%（44.1k→48k 时）。
    let mut range_end: Option<f64> = None;
    // 区间起点（秒；= seek 后的 start_secs，不从 0 起算）。
    let mut range_base: f64 = 0.0;
    // 已解码的文件帧数（重采样前、文件通道计）。
    let mut range_decoded_frames: u64 = 0;
    // 已推入 ringbuf 的设备帧数（重采样后）：finished 路径的 flush 尾巴
    // 按区间设备帧长截断，防 position 越过区间终点。
    let mut range_pushed_frames: u64 = 0;
    // push_all 因重试超限放弃的样本数（排空判定据此扣减有效推入帧）。
    let mut dropped_total: usize = 0;
    // Load/Seek 后、首次推入前须等回调完成 flush 清环（bounded ~1s）。
    // cpal 回调启动有延迟（本机实测 >50ms，audio_loop 侧等待会超时放行），
    // 不等则解码线程抢跑推入的新曲数据会被首回调 clear 吞掉（约 0.6~2 秒；
    // 2026-11-24 真机重播 2.823s / 桌面首播 ~3.1s 提前 TrackFinished 根因）。
    let mut need_clear_wait: bool = false;

    while !close.load(Ordering::Relaxed) {
        // —— 1. 处理命令（非阻塞）——
        match dec_cmd_rx.try_recv() {
            Ok(DecoderCmd::Preload(target)) => {
                // Gapless 预载：提前打开下一曲后端缓存（不启动解码）。
                // 手动切曲会先发 Load 清空预载；此处仅 open 后端。
                preloaded = match target {
                    // 预载失败静默：真正切到该曲时 try_load 会走"无法播放"通道报错。
                    Some(t) => {
                        // WavPack 与 DSD 后端都会在打开时整段读入并建立解码状态；
                        // 在解码线程同步 open 会抽干当前曲的环形缓冲。它们不预载，
                        // 等当前曲结束后再走正常加载与错误提示路径。
                        let whole_file_on_open = t
                            .path
                            .extension()
                            .and_then(|e| e.to_str())
                            .is_some_and(|e| {
                                matches!(e.to_ascii_lowercase().as_str(), "wv" | "dsf" | "dff")
                            });
                        if whole_file_on_open {
                            None
                        } else {
                            let range = t.start_secs.map(|s| (s, t.end_secs));
                            match open_backend(&t.path) {
                                Ok(mut b) => {
                                    // 区间预载：先把后端 seek 到起点——否则无缝切换
                                    // 会从文件头播（同文件相邻区间 / cue 相邻曲目）；
                                    // seek 失败同样弃预载（静默从文件头播是放错曲，
                                    // 不如同切曲时走正常报错路径）。
                                    let seeked = match t.start_secs {
                                        Some(s) => b.seek(s).is_ok(),
                                        None => true,
                                    };
                                    if seeked {
                                        Some((t.path.clone(), b, range))
                                    } else {
                                        None
                                    }
                                }
                                Err(_) => None,
                            }
                        }
                    }
                    None => None,
                };
            }
            Ok(DecoderCmd::Load(path)) => {
                // 注意：不在此清空 ringbuf（producer 端无 clear 方法）。
                // 换曲时音频线程会 bump_flush，回调侧检测到世代变化后
                // 用 consumer.clear() 丢弃旧曲残留样本。
                // 直接赋值：try_load 返回 bool，if-else 冗余（clippy）
                decoding = try_load(
                    &path,
                    &mut current,
                    &mut resampler,
                    &state,
                    &failed_tx,
                    device_sample_rate,
                    device_channels,
                );
                // 新曲目：取消任何排空等待；手动切曲作废预载与区间状态
                draining = false;
                preloaded = None;
                range_end = None;
                // 本曲推入帧计数清零：排空判定按「消费帧 ≥ 本曲推入帧」对比
                //（见 draining 分支），累计值会让下一曲永远判不成立。
                range_decoded_frames = 0;
                range_pushed_frames = 0;
                dropped_total = 0;
                // 解码恢复：清除末尾态（加载失败路径已在 try_load 内置位）。
                if decoding {
                    state.clear_at_eof();
                    // 当前曲目同步（整文件）：推给音频线程，
                    // 其设备热切换 reload 据此取当前曲目。通道 FIFO 保证
                    // 本条覆盖此前残留的无缝切换通知。
                    let _ = cur_track_tx.send(Some((path, None)));
                }
                need_clear_wait = decoding;
                current_rate = current.as_ref().and_then(|b| b.params().sample_rate);
                // ReplayGain：新曲目重置流式分析器（按流采样率分析重采样后样本）。
                // 开关关闭时不建分析器，省去每样本累计开销。
                analyzer = if state.replay_gain_enabled() {
                    Some(super::super::rg::LoudnessAnalyzer::new(
                        analyzer_rate(&state, device_sample_rate),
                        current_channels(&state, device_channels),
                    ))
                } else {
                    None
                };
            }
            Ok(DecoderCmd::LoadSource(source)) => {
                // 媒体源装载（SAF 描述符 / 内存流）：与 Load 同流程，仅打开
                // 方式不同。cur_track 仅 Path 态可同步——Fd/Memory 态的设备
                // 热切换 reload 需要源级恢复能力（后续批次），先清空避免
                // 误用上一曲路径重载。
                decoding = try_load_source(
                    &source,
                    &mut current,
                    &mut resampler,
                    &state,
                    &failed_tx,
                    device_sample_rate,
                    device_channels,
                );
                draining = false;
                preloaded = None;
                range_end = None;
                // Fd/Memory 与 Path 共用同一排空计数生命周期；旧曲累计值
                // 会让本曲消费帧永远追不上推入帧，EOF 后无法发送 finished。
                range_decoded_frames = 0;
                range_pushed_frames = 0;
                dropped_total = 0;
                if decoding {
                    state.clear_at_eof();
                    match &source {
                        crate::audio::MediaSource::Path(p) => {
                            let _ = cur_track_tx.send(Some((p.clone(), None)));
                        }
                        _ => {
                            let _ = cur_track_tx.send(None);
                        }
                    }
                }
                need_clear_wait = decoding;
                current_rate = current.as_ref().and_then(|b| b.params().sample_rate);
                analyzer = if state.replay_gain_enabled() {
                    Some(super::super::rg::LoudnessAnalyzer::new(
                        analyzer_rate(&state, device_sample_rate),
                        current_channels(&state, device_channels),
                    ))
                } else {
                    None
                };
            }
            Ok(DecoderCmd::LoadAndSeek { path, secs }) => {
                // 跟 Load 一样打开文件，加载完立刻 seek 到目标位置
                if try_load(
                    &path,
                    &mut current,
                    &mut resampler,
                    &state,
                    &failed_tx,
                    device_sample_rate,
                    device_channels,
                ) {
                    decoding = true;
                    draining = false;
                    preloaded = None;
                    range_end = None;
                    range_decoded_frames = 0;
                    range_pushed_frames = 0;
                    dropped_total = 0;
                    need_clear_wait = true;
                    state.clear_at_eof();
                    // 当前曲目同步（整文件）。
                    let _ = cur_track_tx.send(Some((path, None)));
                    current_rate = current.as_ref().and_then(|b| b.params().sample_rate);
                    analyzer = if state.replay_gain_enabled() {
                        Some(super::super::rg::LoudnessAnalyzer::new(
                            analyzer_rate(&state, device_sample_rate),
                            current_channels(&state, device_channels),
                        ))
                    } else {
                        None
                    };
                    // 立刻 seek——此时文件已加载、current 已就绪，seek 不会丢失。
                    // 时钟使用后端实际落点；续播定位失败回退从头播，进度同步归零。
                    if let Some(dec) = current.as_mut() {
                        match dec.seek(secs) {
                            Ok(actual) => state.reset_position(actual),
                            Err(e) => {
                                state.reset_position(0.0);
                                state.set_last_error(format!("断点定位失败，改从头播放：{e}"));
                            }
                        }
                    }
                } else {
                    decoding = false;
                    draining = false;
                }
            }
            Ok(DecoderCmd::LoadSourceAndSeek { source, secs }) => {
                // 媒体源断点续播：与 LoadAndSeek 同流程，仅打开方式不同。
                if try_load_source(
                    &source,
                    &mut current,
                    &mut resampler,
                    &state,
                    &failed_tx,
                    device_sample_rate,
                    device_channels,
                ) {
                    decoding = true;
                    draining = false;
                    preloaded = None;
                    range_end = None;
                    range_decoded_frames = 0;
                    range_pushed_frames = 0;
                    dropped_total = 0;
                    need_clear_wait = true;
                    state.clear_at_eof();
                    match &source {
                        crate::audio::MediaSource::Path(p) => {
                            let _ = cur_track_tx.send(Some((p.clone(), None)));
                        }
                        _ => {
                            let _ = cur_track_tx.send(None);
                        }
                    }
                    current_rate = current.as_ref().and_then(|b| b.params().sample_rate);
                    analyzer = if state.replay_gain_enabled() {
                        Some(super::super::rg::LoudnessAnalyzer::new(
                            analyzer_rate(&state, device_sample_rate),
                            current_channels(&state, device_channels),
                        ))
                    } else {
                        None
                    };
                    if let Some(dec) = current.as_mut() {
                        match dec.seek(secs) {
                            Ok(actual) => state.reset_position(actual),
                            Err(e) => {
                                state.reset_position(0.0);
                                state.set_last_error(format!("断点定位失败，改从头播放：{e}"));
                            }
                        }
                    }
                } else {
                    decoding = false;
                    draining = false;
                }
            }
            Ok(DecoderCmd::LoadSourceRange {
                source,
                start_secs,
                end_secs,
            }) => {
                // 媒体源区间播放（CUE 分轨）：与 LoadRange 同流程，仅打开方式不同。
                if try_load_source(
                    &source,
                    &mut current,
                    &mut resampler,
                    &state,
                    &failed_tx,
                    device_sample_rate,
                    device_channels,
                ) {
                    decoding = true;
                    draining = false;
                    preloaded = None;
                    current_rate = current.as_ref().and_then(|b| b.params().sample_rate);
                    analyzer = if state.replay_gain_enabled() {
                        Some(super::super::rg::LoudnessAnalyzer::new(
                            analyzer_rate(&state, device_sample_rate),
                            current_channels(&state, device_channels),
                        ))
                    } else {
                        None
                    };
                    let mut actual_start = start_secs;
                    let seek_ok = current
                        .as_mut()
                        .is_some_and(|dec| match dec.seek(start_secs) {
                            Ok(actual) => {
                                actual_start = actual;
                                true
                            }
                            Err(_) => false,
                        });
                    if !seek_ok {
                        state.set_last_error(format!(
                            "无法定位区间起点 {start_secs:.1}s：{}",
                            source.hint()
                        ));
                        state.signal_playback_finished();
                        let _ = failed_tx.send(());
                        decoding = false;
                        draining = false;
                        range_end = None;
                    } else {
                        state.clear_at_eof();
                        range_base = actual_start;
                        state.reset_position(actual_start);
                        range_decoded_frames = 0;
                        range_pushed_frames = 0;
                        dropped_total = 0;
                        need_clear_wait = true;
                        range_end = end_secs;
                        let file_dur = current.as_ref().and_then(|b| b.params().duration);
                        let len = match (end_secs, file_dur) {
                            (Some(e), _) => (e - start_secs).max(0.0),
                            (None, Some(d)) => (d - start_secs).max(0.0),
                            (None, None) => 0.0,
                        };
                        state.set_duration(len);
                        match &source {
                            crate::audio::MediaSource::Path(p) => {
                                let _ = cur_track_tx
                                    .send(Some((p.clone(), Some((actual_start, end_secs)))));
                            }
                            _ => {
                                let _ = cur_track_tx.send(None);
                            }
                        }
                    }
                } else {
                    decoding = false;
                    draining = false;
                }
            }
            Ok(DecoderCmd::LoadRange {
                path,
                start_secs,
                end_secs,
            }) => {
                // 区间播放（PlayRange）：与 LoadAndSeek 同流程打开并 seek，
                // 另置区间状态与按区间长度的时长上报。
                if try_load(
                    &path,
                    &mut current,
                    &mut resampler,
                    &state,
                    &failed_tx,
                    device_sample_rate,
                    device_channels,
                ) {
                    decoding = true;
                    draining = false;
                    preloaded = None;
                    current_rate = current.as_ref().and_then(|b| b.params().sample_rate);
                    analyzer = if state.replay_gain_enabled() {
                        Some(super::super::rg::LoudnessAnalyzer::new(
                            analyzer_rate(&state, device_sample_rate),
                            current_channels(&state, device_channels),
                        ))
                    } else {
                        None
                    };
                    // seek 到区间起点；失败按「无法播放」上报（区间起点定位
                    // 不到却从头播是放错曲，与续播 seek 的宽容口径不同）。
                    let mut actual_start = start_secs;
                    let seek_ok = current
                        .as_mut()
                        .is_some_and(|dec| match dec.seek(start_secs) {
                            Ok(actual) => {
                                actual_start = actual;
                                true
                            }
                            Err(_) => false,
                        });
                    if !seek_ok {
                        state.set_last_error(format!(
                            "无法定位区间起点 {start_secs:.1}s：{}",
                            path.display()
                        ));
                        state.signal_playback_finished();
                        let _ = failed_tx.send(());
                        decoding = false;
                        draining = false;
                        range_end = None;
                    } else {
                        state.clear_at_eof();
                        // 区间状态：文件轴起点 / 终点 / 计数清零；时长按区间长度
                        //（end_secs 缺省 = 播到文件末尾，时长 = 文件时长 - 起点）。
                        range_base = actual_start;
                        state.reset_position(actual_start);
                        range_decoded_frames = 0;
                        range_pushed_frames = 0;
                        dropped_total = 0;
                        need_clear_wait = true;
                        range_end = end_secs;
                        let file_dur = current.as_ref().and_then(|b| b.params().duration);
                        let len = match (end_secs, file_dur) {
                            (Some(e), _) => (e - start_secs).max(0.0),
                            (None, Some(d)) => (d - start_secs).max(0.0),
                            (None, None) => 0.0,
                        };
                        state.set_duration(len);
                        // 当前曲目同步（区间）：热切换按
                        // 此区间 reload；起点用实际 seek 落点（与播放进度
                        // 同源），与音频线程 PlayRange 的乐观值一致。
                        let _ = cur_track_tx.send(Some((path, Some((actual_start, end_secs)))));
                    }
                } else {
                    decoding = false;
                    draining = false;
                }
            }
            Ok(DecoderCmd::Seek(secs)) => {
                if let Some(dec) = current.as_mut() {
                    match dec.seek(secs) {
                        Ok(actual) => {
                            // 只有定位成功才改变时钟、清空旧缓冲并恢复解码；
                            // 失败时保留原位置、EOF 与分析器状态。
                            if let Some(rs) = resampler.as_mut() {
                                if let Err(e) = rs.reset() {
                                    state.set_last_error(format!("Seek 后重采样器重置失败：{e}"));
                                }
                            }
                            state.reset_position(actual);
                            state.bump_flush();
                            need_clear_wait = true;
                            // seek 后重建流式响度分析器：置 None 会让本曲剩余部分
                            // 不参与测量、曲终不写 measured_gain_db，App 会把上一曲
                            // 的陈旧增益错配给本曲（下次播放增益错配）。
                            analyzer = if state.replay_gain_enabled() {
                                Some(super::super::rg::LoudnessAnalyzer::new(
                                    analyzer_rate(&state, device_sample_rate),
                                    current_channels(&state, device_channels),
                                ))
                            } else {
                                None
                            };
                            if range_end.is_some() {
                                range_base = actual;
                            }
                            // reset_position 已清零消费帧，推入/丢弃计数也必须
                            // 同步清零；普通整曲 Seek 与区间 Seek 都适用。
                            range_decoded_frames = 0;
                            range_pushed_frames = 0;
                            dropped_total = 0;
                            // 定位后的下一曲由产品按当前列表重新指定，旧预载不得再切换。
                            preloaded = None;
                            decoding = true;
                            draining = false;
                            state.clear_at_eof();
                        }
                        Err(e) => {
                            state.set_last_error(format!("Seek 到 {secs:.1}s 失败：{e}"));
                        }
                    }
                }
            }
            Ok(DecoderCmd::Stop) => {
                decoding = false;
                draining = false;
                current = None;
                preloaded = None;
                range_end = None;
                // 旧缓冲由回调侧 flush 处理
                // 当前曲目同步清除：停止后无「在播曲目」，
                // 音频线程设备热切换不再 reload。
                let _ = cur_track_tx.send(None);
            }
            Ok(DecoderCmd::NewProducer(new_prod)) => {
                // 原生采样率直通：音频线程重建了 ringbuf，换上新 producer。
                // 旧 producer 赋值时自动 drop（及其内部 Arc 引用）。
                producer = new_prod;
                // 重采样器作废：新流的采样率已和（新）目标对齐，是否重采样
                // 由随后的 Load 命令根据"文件采样率 vs 新 device_sample_rate"
                // 重新决定。这里清掉避免沿用上一曲的错误配置。
                resampler = None;
                // current 也作废：上一曲的 decoder 指向旧流，新的 Load 会重建
                current = None;
                decoding = false;
                draining = false;
            }
            Ok(DecoderCmd::Exit) => break,
            Err(crossbeam_channel::TryRecvError::Empty) => {} // 无命令，继续
            // 通道断开 = 音频线程已退出：解码线程必须同步退出。
            // 旧缺陷把 Disconnected 当 Empty 处理，音频线程异常
            // 退出后解码线程永不结束。
            Err(crossbeam_channel::TryRecvError::Disconnected) => break,
        }

        // —— 2. 解码一批数据 ——
        // 暂停时（is_playing == false）不解码：回调停跑 → ringbuf 满 →
        // push_all 会一直重试到上限后丢包（暂停 1 秒就丢一个 packet，
        // 长暂停还会一路丢到 EOF 误触发切歌）。挂起解码线程，只处理命令，
        // Resume 后从原位置继续，零丢失。
        if decoding && state.is_playing() {
            // 首推前等回调清环确认（bounded ~1s）；回调未启动则超时放行，
            // 走既有 push_all 重试上限兜底，不新增死锁风险。
            if need_clear_wait {
                for _ in 0..500 {
                    if state.flush_acked() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                state.diagnostic_log("flush_wait_done", &format!("acked={}", state.flush_acked()));
                need_clear_wait = false;
            }
            if let Some(dec) = current.as_mut() {
                // 当前流通道数（热切换后随 SharedState 动态变化）
                let cur_ch = current_channels(&state, device_channels);
                // 先取一批并做 PlayRange 终点截断（终点在重采样前、按文件
                // 采样率累计）；截后为空或文件 EOF 都汇入 hit_end 统一处理。
                let mut hit_end = false;
                match dec.decode_next() {
                    Ok(Some(samples)) => {
                        if state.take_first_samples_pending() {
                            state.diagnostic_log(
                                "first_samples",
                                &format!("sample_count={}", samples.len()),
                            );
                        }
                        // 通道适配：文件通道 ≠ 流通道时转换。
                        // 通道数从 decoder 参数实时读取，无需跨循环保持状态。
                        let file_channels = dec.params().channels.unwrap_or(cur_ch as u16) as usize;
                        let file_rate = dec.params().sample_rate.unwrap_or(0);
                        let mut samples = samples;
                        // PlayRange 终点判定：按源文件时间轴累计（重采样前），
                        // 截断在区间帧界——终点落批内时只喂终点前部分。
                        if let (Some(end), true) = (range_end, file_rate > 0) {
                            let total = ((end - range_base).max(0.0) * f64::from(file_rate)) as u64;
                            let remaining = total.saturating_sub(range_decoded_frames);
                            let batch_frames = samples.len() / file_channels.max(1);
                            if remaining == 0 {
                                samples.clear();
                                hit_end = true;
                            } else if (batch_frames as u64) > remaining {
                                samples.truncate(remaining as usize * file_channels);
                                hit_end = true;
                            }
                            range_decoded_frames += (samples.len() / file_channels.max(1)) as u64;
                        }
                        let adapted = adapt_channels(&samples, file_channels, cur_ch);
                        // 重采样失败不能静默丢包后继续到 EOF；与打开/解码失败
                        // 一样进入错误通道，让上层停止或切换当前曲目。
                        let final_samples = if let Some(rs) = resampler.as_mut() {
                            match rs.process(&adapted) {
                                Ok(samples) => samples,
                                Err(e) => {
                                    decoding = false;
                                    draining = false;
                                    state.set_last_error(format!("重采样错误：{e}"));
                                    state.signal_playback_finished();
                                    let _ = failed_tx.send(());
                                    continue;
                                }
                            }
                        } else {
                            adapted
                        };
                        range_pushed_frames += (final_samples.len() / cur_ch.max(1)) as u64;
                        // 推入 ringbuf（满了阻塞等待）
                        let dropped = push_all(&mut producer, &final_samples, cur_ch);
                        if dropped > 0 {
                            state.diagnostic_log("samples_dropped", &format!("samples={dropped}"));
                        }
                        dropped_total += dropped;
                        // ReplayGain：喂入流式分析器（重采样后的设备率样本）
                        if let Some(a) = analyzer.as_mut() {
                            a.feed(&final_samples);
                        }
                    }
                    Ok(None) => {
                        hit_end = true;
                    }
                    Err(e) => {
                        decoding = false;
                        draining = false;
                        // 把错误暴露给 UI——用户能看到"刚才那首解码挂了"，
                        // 而不是默默切下一首
                        state.set_last_error(format!("解码错误：{e}"));
                        state.signal_playback_finished(); // 通知音频线程暂停
                        let _ = failed_tx.send(());
                    }
                }
                if hit_end {
                    // —— 流尽（文件 EOF 或区间终点）：先把重采样器内部残留推完
                    //（flush 抽出不足一个 chunk 的缓冲 + 滤波器延迟，否则这
                    // 20-30ms 也丢），再走无缝切换 / 排空流程。
                    // 不能在这里立即 signal_playback_finished / finished_tx
                    // ——见 `draining` 字段注释（结尾 2 秒被吞）。——
                    // Gapless 无缝切换：预载就绪且采样率与声道数与当前文件一致时，
                    // 直接把 current 换成预载后端继续解码（ringbuf 不断流，
                    // 音频回调无空拍）；通知前端"曲目已无缝切换"（只更新 UI，
                    // 不重发 Play）。否则回退 draining 流程。
                    let can_switch = preloaded.is_some()
                        && preloaded
                            .as_ref()
                            .and_then(|(_, b, _)| b.params().sample_rate)
                            == current_rate
                        && preloaded.as_ref().and_then(|(_, b, _)| b.params().channels)
                            == current.as_ref().and_then(|c| c.params().channels);
                    // 无缝切换时保留重采样器的输入余量与滤波器历史，让下一曲
                    // 直接延续同一输出流；flush 后的状态不能再用于下一曲。
                    // 只有不再无缝切换时才抽出滤波器尾巴并进入排空。
                    if !can_switch {
                        if let Some(rs) = resampler.as_mut() {
                            // flush 失败：尾部静默丢失，不打断结束流程。
                            // （运行期 eprintln 会弄脏 raw-mode 屏幕，故静默。）
                            if let Ok(mut tail) = rs.flush() {
                                // PlayRange 的尾巴按区间设备帧长截断，防止进度越过终点。
                                if let Some(end) = range_end {
                                    let rate = analyzer_rate(&state, device_sample_rate).max(1);
                                    let range_frames =
                                        ((end - range_base).max(0.0) * f64::from(rate)) as u64;
                                    let remaining =
                                        range_frames.saturating_sub(range_pushed_frames);
                                    let keep = remaining as usize * cur_ch;
                                    if tail.len() > keep {
                                        tail.truncate(keep);
                                    }
                                }
                                if !tail.is_empty() {
                                    range_pushed_frames += (tail.len() / cur_ch.max(1)) as u64;
                                    dropped_total += push_all(&mut producer, &tail, cur_ch);
                                }
                            }
                        }
                    }
                    if can_switch {
                        if let Some((next_path, next, next_range)) = preloaded.take() {
                            // ReplayGain：无缝切换不触发 draining/finished，
                            // 这里显式保存旧曲分析结果并重置新曲分析器
                            //（App 在 track_switched 时读取缓存）。
                            if let Some(a) = analyzer.take() {
                                let g = a.gain_db(RG_TARGET_LUFS);
                                state.set_measured_gain_db(g);
                            }
                            // 同步更新时长：区间预载按区间长度，整文件预载按文件
                            // 时长——不补这里 UI 会一直显示上一曲时长（状态栏失真）。
                            match next_range {
                                Some((start, end)) => {
                                    let file_dur = next.params().duration;
                                    let len = match (end, file_dur) {
                                        (Some(e), _) => (e - start).max(0.0),
                                        (None, Some(d)) => (d - start).max(0.0),
                                        (None, None) => 0.0,
                                    };
                                    state.set_duration(len);
                                }
                                None => {
                                    if let Some(dur) = next.params().duration {
                                        state.set_duration(dur);
                                    } else {
                                        state.set_duration(0.0);
                                    }
                                }
                            }
                            // 无缝切换后，源参数快照也必须属于新曲，否则不同编码
                            // 但同采样率/声道的相邻曲目会继续显示上一曲的参数。
                            state.set_src_params(Some(next.params().clone()));
                            current_rate = next.params().sample_rate;
                            current = Some(next);
                            analyzer = if state.replay_gain_enabled() {
                                Some(super::super::rg::LoudnessAnalyzer::new(
                                    analyzer_rate(&state, device_sample_rate),
                                    current_channels(&state, device_channels),
                                ))
                            } else {
                                None
                            };
                            // 区间状态续接：新区间的起点 / 终点；整曲与区间都重置计数。
                            match next_range {
                                Some((start, end)) => {
                                    range_base = start;
                                    range_end = end;
                                }
                                None => {
                                    range_end = None;
                                }
                            }
                            // 旧曲尾巴仍在环中且先于新曲数据被消费：把尾巴帧
                            // 计入推入基线——否则 frames_played 混入尾巴帧，排空判定
                            // 「消费 ≥ 推入」提前约一个尾巴时长成立，gapless 链上
                            // 每曲结尾被吞。
                            // 真实尾巴 = 旧曲「有效入环 − 已消费」帧数。
                            // range_pushed_frames 在 push_all 前累加，必须扣除 dropped_total；
                            // 否则流重建窗口放弃过的样本会被误算成仍在环中，最终无法排空。
                            // 不能取 occupied_len：0.5.2 缓存包装的生产侧读数高估
                            // 在环量（实测多计 ~0.24s），会把基线抬过头、排空判定
                            // 永不成立（2026-11-28 回归测试实测）。
                            let tail_frames = tail_frames_after_drops(
                                range_pushed_frames,
                                dropped_total,
                                cur_ch,
                                state.frames_played(),
                            );
                            range_decoded_frames = 0;
                            range_pushed_frames = tail_frames;
                            dropped_total = 0;
                            // 同采样率同声道：resampler 配置不变，可直接复用；
                            // 重置解码状态继续推数据。
                            decoding = true;
                            draining = false;
                            state.clear_at_eof();
                            // 不清空 ringbuf：保留旧曲尾巴（约 2 秒）自然播完，
                            // 实现真正无缝（重采样器滤波尾巴已在上方 flush 推入）。
                            // 进度基准设为负的尾巴时长——旧曲尾巴播完前
                            // position ≤ 0（UI 侧钳制显示为 0），播完后新曲从 0 起。
                            // 尾巴样本按流的真实采样率换算：原生直通会重建流、改变采样率，
                            // 不能用 spawn 捕获的 device_sample_rate，否则时长会偏约 8%。
                            let tail_secs = tail_frames as f64
                                / analyzer_rate(&state, device_sample_rate).max(1) as f64;
                            // 进度基准：区间切换按文件时间轴（新区间起点 - 尾巴），
                            // 整文件切换从负尾巴起（新文件从 0 起）。
                            let base = match next_range {
                                Some((start, _)) => start - tail_secs,
                                None => -tail_secs,
                            };
                            state.reset_position(base);
                            state.diagnostic_log(
                                "track_switched",
                                &format!(
                                    "reason=gapless next={} tail_frames={tail_frames}",
                                    next_path.display()
                                ),
                            );
                            let _ = track_switched_tx.send(());
                            // 当前曲目同步：无缝切换仅发生在解码线程，音频线程
                            // 必须据此更新热切换的 reload 目标。
                            let _ = cur_track_tx.send(Some((next_path, next_range)));
                        } else {
                            decoding = false;
                            draining = true;
                        }
                    } else {
                        decoding = false;
                        draining = true;
                    }
                }
            }
        } else if draining {
            // —— 排空等待：EOF 后 ringbuf 里是最后一曲的尾巴，回调正在
            //    消费。等它归零（真正播完）再上报"播放结束"，避免提前
            //    pause + 换曲 clear 把 ~2 秒结尾吞掉。——
            // 注：暂停期间（is_playing == false）回调停跑、occupied_len 冻结
            // 在 >0，finished 不会触发——这是设计行为：用户暂停时保留尾巴、
            // 不自动切歌；Resume 后尾巴播完仍会正常上报结束。用户也可用
            // Next（Play→Load）/ Seek / Stop 任一退出排空态。
            // 结束判定不信任 ringbuf 的 occupied_len：0.5.2 缓存包装实测
            // 会把「还剩约 2 秒数据」误报为 0（真机重播 2.823s、桌面首播
            // ~3.1s 提前 TrackFinished，2026-11-24 实测定位）。改按「消费帧数
            // ≥ 有效推入帧数」判定——两者同为设备率帧、同源精确。
            let cur_ch = current_channels(&state, device_channels);
            let effective_pushed =
                range_pushed_frames.saturating_sub((dropped_total / cur_ch.max(1)) as u64);
            let frames_played = state.frames_played();
            if frames_played >= effective_pushed {
                draining = false;
                let position = state.position(analyzer_rate(&state, device_sample_rate));
                let duration = state.duration();
                let early = match range_end {
                    Some(end) => position + 1.0 < end,
                    None => duration > 0.0 && position + 1.0 < duration,
                };
                state.diagnostic_log(
                    "track_finish",
                    &format!(
                        "reason=decoder_eof early={early} position={position:.3} duration={duration:.3} pushed_frames={effective_pushed} consumed_frames={frames_played} dropped_samples={dropped_total}"
                    ),
                );
                state.signal_playback_finished(); // 通知音频线程暂停
                let _ = finished_tx.send(());
                // ReplayGain：曲目分析完成，把整曲增益（目标 -14 LUFS）存共享状态，
                // App 在播放结束时读取并缓存（下次播放该曲生效）。
                if let Some(a) = analyzer.take() {
                    let g = a.gain_db(RG_TARGET_LUFS);
                    state.set_measured_gain_db(g);
                }
            } else {
                // 还有残留，睡一小会再查（避免忙等）
                std::thread::sleep(Duration::from_millis(2));
            }
        } else {
            // 空闲时短暂休眠，避免忙等
            std::thread::sleep(Duration::from_millis(10));
        }

        // —— 3. ringbuf 接近满时，稍微让一让（背压）——
        // capacity 返回 NonZeroUsize，用 .get() 取 usize；occupied_len 是已占用长度
        if producer.occupied_len() + 1024 >= producer.capacity().get() {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::SharedState;

    enum FakeOutcome {
        /// 正常产出一批交错样本（push 进 ringbuf）。
        Samples(Vec<f32>),
        /// EOF：decode_next 返回 Ok(None)。
        Eof,
        /// 解码错误（致命路径，区别于 EOF：立即上报）。
        Err,
    }

    /// 单 tick 后解码线程应做的动作（测试观察点）。
    #[derive(Debug, PartialEq, Eq)]
    enum TickAction {
        /// 解码分支被执行了一次（说明 is_playing 门控放行）。
        Decoded,
        /// 命中 draining 分支但 ringbuf 还有数据 → 等待（不上报）。
        DrainingWait,
        /// draining 完成：occupied == 0 → signal_playback_finished + 通知主线程。
        DrainFinished,
        /// 完全空闲：解码/draining 都不进行（暂停门控生效）。
        Idle,
    }

    /// 解码门控与 EOF 后排空的简化模型（测试模块私有）。
    ///
    /// - `decoding`：是否应继续解码当前文件
    /// - `draining`：是否处于 EOF 后排空等待
    /// - `occupied`：本模型的占位样本数，不等同生产的 frames_played 排空判据
    /// - `decoded_calls`：累计"调过 decode_next"的次数（验证 is_playing 门控）
    /// - `signal_finished_calls`：累计 signal_playback_finished 调用次数
    struct DecoderSim {
        decoding: bool,
        draining: bool,
        occupied: usize,
        decoded_calls: u32,
        signal_finished_calls: u32,
    }

    impl DecoderSim {
        fn new() -> Self {
            Self {
                decoding: false,
                draining: false,
                occupied: 0,
                decoded_calls: 0,
                signal_finished_calls: 0,
            }
        }

        /// 单 tick 判定：验证解码门控与排空状态转移，不复刻生产的帧计数实现。
        ///
        /// 1. `if decoding && state.is_playing()` → 调 decode_next：
        ///    - Ok(Some(s))：累加 occupied（生产代码会 adapt/resample/push）
        ///    - Ok(None)：decoding=false, draining=true（不立即上报）
        ///    - Err：decoding=false, draining=false, signal_playback_finished
        /// 2. `else if draining` → 本模型 occupied==0 时上报结束；生产使用
        ///    frames_played >= effective_pushed，由真实环形缓冲回归测试覆盖
        /// 3. else → Idle（生产代码 sleep；测试不 sleep）
        ///
        /// 注：本对照**不**真调 push_all / flush，只关注状态转移。
        /// `push_all` 的帧对齐 / 重试上限有独立单测覆盖。
        fn step(&mut self, state: &SharedState, outcome: FakeOutcome) -> TickAction {
            if self.decoding && state.is_playing() {
                self.decoded_calls += 1;
                match outcome {
                    FakeOutcome::Samples(samples) => {
                        // 生产代码这里会 adapt_channels / resample / push_all；
                        // 测试只关心 occupied 累计（用样本数表示）。
                        self.occupied += samples.len();
                        TickAction::Decoded
                    }
                    FakeOutcome::Eof => {
                        // 关键：进入 draining，**不**立即 signal_playback_finished。
                        // 生产代码此处还会 resampler.flush() + push_all(tail)。
                        self.decoding = false;
                        self.draining = true;
                        TickAction::DrainingWait
                    }
                    FakeOutcome::Err => {
                        // 致命错误：与 EOF 不同，立即上报（UI 应感知到错误）
                        self.decoding = false;
                        self.draining = false;
                        self.occupied = 0;
                        state.signal_playback_finished();
                        self.signal_finished_calls += 1;
                        TickAction::DrainFinished
                    }
                }
            } else if self.draining {
                if self.occupied == 0 {
                    self.draining = false;
                    state.signal_playback_finished();
                    self.signal_finished_calls += 1;
                    TickAction::DrainFinished
                } else {
                    TickAction::DrainingWait
                }
            } else {
                TickAction::Idle
            }
        }

        /// 模拟音频回调消费样本（draining 测试用：每次 pop 一些 occupied）。
        fn consume(&mut self, n: usize) {
            self.occupied = self.occupied.saturating_sub(n);
        }
    }

    // -----------------------------------------------------------------
    // 暂停时挂起解码
    // -----------------------------------------------------------------

    /// Pause 后下一 tick 不应进入解码分支 —— 即 is_playing=false 门控生效。
    /// 验证：decoded_calls == 0；occupied 保持初始值（0）。
    #[test]
    fn pause_gates_decoding() {
        let state = SharedState::default();
        let mut sim = DecoderSim::new();

        // 模拟 Load 成功 + Play：decoding=true，is_playing=true
        sim.decoding = true;
        state.set_playing(true);

        // 主线程发 Pause → is_playing=false
        state.set_playing(false);

        // 跑一个 tick：解码器有样本，但 is_playing=false → 应走 Idle
        let action = sim.step(&state, FakeOutcome::Samples(vec![0.1, 0.2, 0.3, 0.4]));
        assert_eq!(action, TickAction::Idle, "暂停时应 Idle，不调 decode_next");
        assert_eq!(sim.decoded_calls, 0, "暂停期间 decode_next 调用次数应为 0");
        assert_eq!(sim.occupied, 0, "暂停期间不应推数据进 ringbuf");
    }

    /// 致命解码错误：与 EOF 不同，立即上报（不等排空）——UI 应感知到错误。
    #[test]
    fn fatal_error_signals_immediately() {
        let state = SharedState::default();
        let mut sim = DecoderSim::new();
        sim.decoding = true;
        state.set_playing(true);

        let a = sim.step(&state, FakeOutcome::Err);
        assert_eq!(
            a,
            TickAction::DrainFinished,
            "致命错误路径返回 DrainFinished"
        );
        assert!(state.take_playback_finished(), "致命错误立即上报播放结束");
        assert_eq!(sim.signal_finished_calls, 1);
        assert!(!sim.draining, "致命错误不进入 draining");
        assert_eq!(sim.occupied, 0, "致命错误清空缓冲");
    }

    /// Pause → Resume 后解码恢复：从暂停点继续推数据，无丢帧（状态机层面）。
    #[test]
    fn resume_continues_decoding() {
        let state = SharedState::default();
        let mut sim = DecoderSim::new();

        sim.decoding = true;
        state.set_playing(true);

        // Pause：is_playing = false
        state.set_playing(false);

        // 暂停期：3 个 tick 都不应解码（is_playing 门控生效）
        for _ in 0..3 {
            let a = sim.step(&state, FakeOutcome::Samples(vec![0.0; 1024]));
            assert_eq!(a, TickAction::Idle);
        }
        assert_eq!(sim.decoded_calls, 0);

        // Resume
        state.set_playing(true);

        // 恢复后 1 tick：应正常解码并累加 occupied
        let a = sim.step(&state, FakeOutcome::Samples(vec![0.0; 512]));
        assert_eq!(a, TickAction::Decoded);
        assert_eq!(sim.decoded_calls, 1);
        assert_eq!(sim.occupied, 512);
    }

    // -----------------------------------------------------------------
    // EOF 后排空（不立即上报）
    // -----------------------------------------------------------------

    /// 正常 EOF 路径：解码器返回 None 后 decoding→false, draining→true；
    /// **关键**：signal_playback_finished **未**触发（否则 2 秒尾巴被吞）。
    #[test]
    fn eof_activates_draining_without_signal() {
        let state = SharedState::default();
        let mut sim = DecoderSim::new();

        sim.decoding = true;
        sim.occupied = 4096; // 假设 ringbuf 里还有 4k 样本
        state.set_playing(true);

        // 这一 tick 假解码器返回 EOF
        let action = sim.step(&state, FakeOutcome::Eof);
        assert_eq!(action, TickAction::DrainingWait);
        assert!(!sim.decoding, "EOF 后 decoding 应为 false");
        assert!(sim.draining, "EOF 后 draining 应为 true");
        assert_eq!(sim.occupied, 4096);
        // 关键不变量：EOF 后**未**上报
        assert!(
            !state.take_playback_finished(),
            "关键：EOF 后**不能**立即 signal_playback_finished，否则尾巴被吞"
        );
        assert_eq!(sim.signal_finished_calls, 0);
    }

    /// occupied 归零时才上报完成，draining 退出。
    /// 路径：先 EOF 进入 draining → 回调分批消费 → 最后一 tick occupied==0 → 上报。
    #[test]
    fn drain_completes_when_buffer_empty() {
        let state = SharedState::default();
        let mut sim = DecoderSim::new();

        sim.decoding = true;
        sim.occupied = 2000;
        state.set_playing(true);

        // EOF tick
        let a = sim.step(&state, FakeOutcome::Eof);
        assert_eq!(a, TickAction::DrainingWait);
        assert!(!state.take_playback_finished(), "occupied>0 时不应上报");

        // 回调分批消费（模拟音频回调 pop）
        sim.consume(800);
        let a = sim.step(&state, FakeOutcome::Samples(vec![]));
        assert_eq!(
            a,
            TickAction::DrainingWait,
            "occupied=1200>0 仍 DrainingWait"
        );
        assert!(!state.take_playback_finished(), "occupied>0 仍不应上报");

        sim.consume(1200);
        assert_eq!(sim.occupied, 0);
        let a = sim.step(&state, FakeOutcome::Samples(vec![]));
        assert_eq!(a, TickAction::DrainFinished, "occupied=0 时上报");
        assert!(!sim.draining, "上报后 draining 退出");
        assert!(
            state.take_playback_finished(),
            "occupied 归零后应 signal_playback_finished"
        );
        assert_eq!(sim.signal_finished_calls, 1);
    }

    /// 关键 UX：EOF 进入 draining 后**用户暂停**——occupied 冻结，draining
    /// 不上报（设计行为：保留尾巴等待 Resume，避免用户被动切歌）。Resume
    /// 后回调继续消费、归零再上报。联合路径。
    #[test]
    fn drain_paused_holds_until_resume() {
        let state = SharedState::default();
        let mut sim = DecoderSim::new();

        sim.decoding = true;
        sim.occupied = 1000;
        state.set_playing(true);

        // EOF → draining
        let _ = sim.step(&state, FakeOutcome::Eof);
        assert!(sim.draining);
        assert!(!state.take_playback_finished());

        // 用户 Pause：is_playing=false
        state.set_playing(false);

        // 暂停期间回调停跑，occupied 冻结在 >0：draining 分支仍执行
        // （生产代码 draining 不门控 is_playing），但 occupied>0 → DrainingWait，
        // finished 不触发（设计行为：暂停保留尾巴，不自动切歌）。
        for _ in 0..5 {
            let a = sim.step(&state, FakeOutcome::Samples(vec![0.0; 10]));
            assert_eq!(
                a,
                TickAction::DrainingWait,
                "暂停时 occupied 冻结 → draining 分支返回 DrainingWait（非 Idle）"
            );
        }
        assert_eq!(sim.occupied, 1000, "暂停期间 occupied 不变");
        assert!(sim.draining, "draining 状态保留");
        assert!(
            !state.take_playback_finished(),
            "联合：暂停期间不应上报（保留尾巴）"
        );
        assert_eq!(sim.signal_finished_calls, 0);

        // 用户 Resume：回调重新开始消费
        state.set_playing(true);
        sim.consume(1000); // 一波消费完
        assert_eq!(sim.occupied, 0);

        // Resume 后下一 tick draining 分支判定 occupied==0 → 上报
        let a = sim.step(&state, FakeOutcome::Samples(vec![]));
        assert_eq!(a, TickAction::DrainFinished);
        assert!(!sim.draining);
        assert!(state.take_playback_finished());
        assert_eq!(sim.signal_finished_calls, 1);
    }
}

// =============================================================================
// PlayRange 集成测试（真驱动 decoder_loop：真实 WAV 后端 + 真 ringbuf）
// =============================================================================

#[cfg(test)]
mod range_tests {
    use super::*;
    use crate::audio::engine::{PreloadTarget, SharedState};
    use ringbuf::HeapRb;
    use std::io::Write as IoWrite;
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

    /// 造一个 3 秒 44.1kHz 立体声 WAV：帧 i 的两声道样本同为
    /// i16 值 (i % 30000)（便于按帧号逐点对齐区间起止）。
    fn make_ramp_wav(frames: usize) -> std::path::PathBuf {
        let mut data = Vec::with_capacity(frames * 4);
        for i in 0..frames {
            let v = (i % 30000) as i16;
            data.extend_from_slice(&v.to_le_bytes());
            data.extend_from_slice(&v.to_le_bytes());
        }
        let mut v = Vec::new();
        v.extend_from_slice(b"RIFF");
        v.extend_from_slice(&(36u32 + data.len() as u32).to_le_bytes());
        v.extend_from_slice(b"WAVE");
        v.extend_from_slice(b"fmt ");
        v.extend_from_slice(&16u32.to_le_bytes());
        v.extend_from_slice(&1u16.to_le_bytes()); // PCM
        v.extend_from_slice(&2u16.to_le_bytes()); // 立体声
        v.extend_from_slice(&44100u32.to_le_bytes());
        v.extend_from_slice(&176400u32.to_le_bytes()); // byte rate
        v.extend_from_slice(&4u16.to_le_bytes()); // block align
        v.extend_from_slice(&16u16.to_le_bytes()); // 16 位
        v.extend_from_slice(b"data");
        v.extend_from_slice(&(data.len() as u32).to_le_bytes());
        v.extend_from_slice(&data);
        let seq = TEMP_SEQ.fetch_add(1, AtomicOrdering::SeqCst);
        let path = std::env::temp_dir().join(format!(
            "tuneux-range-test-{}-{seq}.wav",
            std::process::id()
        ));
        let mut f = std::fs::File::create(&path).expect("建临时文件");
        f.write_all(&v).expect("写临时文件");
        path
    }

    /// 真驱动 decoder_loop：发命令、全程消费，直到 finished 上报。
    /// 返回（全部消费到的样本, 是否发生无缝切换, 结束时的 duration,
    /// 末尾态, 解码线程推送的全部「当前曲目」通知）。
    fn drive(cmds: Vec<DecoderCmd>) -> (Vec<f32>, bool, f64, bool, Vec<Option<CurrentTrack>>) {
        drive_with(cmds, 1 << 20, false)
    }

    /// 参数化驱动：环容量 + 实时速率消费开关。
    /// realtime=true 时按 44.1kHz 立体声真实速率（2ms 步进 + 小数余量）消费，
    /// 模拟音频回调——解码线程全速推数据时旧曲尾巴会滞留在环里，
    /// 用于复现生产尺寸环下的 gapless 吞尾。
    fn drive_with(
        cmds: Vec<DecoderCmd>,
        ring_capacity: usize,
        realtime: bool,
    ) -> (Vec<f32>, bool, f64, bool, Vec<Option<CurrentTrack>>) {
        let state = Arc::new(SharedState::default());
        state.set_playing(true);
        let state_in = state.clone();
        let (prod, mut cons) = HeapRb::<f32>::new(ring_capacity).split();
        let (cmd_tx, cmd_rx) = crossbeam_channel::unbounded();
        let (fin_tx, fin_rx) = crossbeam_channel::unbounded();
        let (fail_tx, _fail_rx) = crossbeam_channel::unbounded::<()>();
        let (sw_tx, sw_rx) = crossbeam_channel::unbounded();
        let (cur_tx, cur_rx) = crossbeam_channel::unbounded::<Option<CurrentTrack>>();
        let close = Arc::new(AtomicBool::new(false));
        let close_in = close.clone();
        let handle = std::thread::spawn(move || {
            decoder_loop(
                prod, cmd_rx, state_in, fin_tx, fail_tx, sw_tx, cur_tx, close_in, 44100, 2,
            );
        });
        for c in cmds {
            cmd_tx.send(c).expect("发命令");
        }
        let mut out = Vec::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        let mut budget_carry = 0f64;
        let mut frame_carry = 0usize;
        loop {
            // 实时模式：每 2ms 步进预算 = 44100×2 样本/秒 的对应量，
            // 小数部分跨步进累积；非实时模式一次清空。
            let budget = if realtime {
                budget_carry += 44100.0 * 2.0 * 0.002;
                let n = budget_carry.floor() as usize;
                budget_carry -= budget_carry.floor();
                n
            } else {
                usize::MAX
            };
            let mut popped = 0usize;
            while popped < budget {
                match cons.try_pop() {
                    Some(s) => {
                        out.push(s);
                        popped += 1;
                    }
                    None => break,
                }
            }
            // 与真实回调同口径：按消费样本累加已播放帧数（排空判定依赖）。
            // 跨 tick 结转单样本：奇数样本数时 /2 截断会每 tick 丢半帧，
            // 累积缺口让「消费 ≥ 推入」永不成立（测试助手缺陷，真实回调
            // 恒为帧对齐块，无此问题）。
            let frames_this_tick = (popped + frame_carry) / 2;
            frame_carry = (popped + frame_carry) % 2;
            state.add_frames(frames_this_tick as u64);
            if fin_rx.try_recv().is_ok() {
                break;
            }
            if std::time::Instant::now() > deadline {
                panic!("finished 上报超时（已收 {} 样本）", out.len());
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        close.store(true, Ordering::Relaxed);
        let _ = cmd_tx.send(DecoderCmd::Exit);
        let _ = handle.join();
        let switched = sw_rx.try_recv().is_ok();
        let tracks: Vec<Option<CurrentTrack>> = cur_rx.try_iter().collect();
        (out, switched, state.duration(), state.at_eof(), tracks)
    }

    /// 帧号 → WAV 内 i16 样本的归一化值（与 make_ramp_wav 同口径）。
    fn frame_value(i: u64) -> f32 {
        (i % 30000) as i16 as f32 / 32768.0
    }

    /// finished 场景：区间 [1.0, 2.0) 播完自然结束——输出恰为 1 秒整
    ///（起点/终点帧逐点对齐，不多不少，position 不越界）。
    #[test]
    fn play_range_finished_exact_bounds() {
        let path = make_ramp_wav(132300); // 3 秒
        let (out, switched, dur, at_eof, _tracks) = drive(vec![DecoderCmd::LoadRange {
            path: path.clone(),
            start_secs: 1.0,
            end_secs: Some(2.0),
        }]);
        assert!(!switched, "无预载不应无缝切换");
        assert!(
            at_eof,
            "finished 后应处于末尾态（无时长曲目重播判定依赖它）"
        );
        assert_eq!(dur, 1.0, "时长应按区间长度上报");
        // 恰 44100 帧 × 2 声道（文件率 = 设备率，无重采样尾巴）。
        assert_eq!(out.len(), 88200, "输出样本数应恰为区间长度");
        assert_eq!(out[0], frame_value(44100), "区间起点帧错位");
        assert_eq!(
            out[out.len() - 2],
            frame_value(44100 + 44100 - 1),
            "区间终点帧错位"
        );
        let _ = std::fs::remove_file(&path);
    }

    /// gapless 场景：区间 [1.0, 2.0) + 预载相邻区间 [2.0, 3.0) ——
    /// 无缝切换发生、两段输出合计恰为 2 秒整、切换点样本逐点对齐
    ///（「区间终点落在持续声音中」夹具：下一曲开头零丢失）。
    #[test]
    fn play_range_gapless_adjacent_ranges() {
        let path = make_ramp_wav(132300);
        let (out, switched, _dur, at_eof, tracks) = drive(vec![
            DecoderCmd::LoadRange {
                path: path.clone(),
                start_secs: 1.0,
                end_secs: Some(2.0),
            },
            DecoderCmd::Preload(Some(PreloadTarget::range(path.clone(), 2.0, Some(3.0)))),
        ]);
        assert!(switched, "相邻区间应发生无缝切换");
        assert!(at_eof, "末段播完后应处于末尾态");
        // 当前曲目通知：末条应是无缝切换后的
        // 新曲路径/区间——音频线程据此 reload 新曲而非上一曲。
        assert_eq!(
            tracks.last(),
            Some(&Some((path.clone(), Some((2.0, Some(3.0)))))),
            "无缝切换后应推送新曲路径/区间通知"
        );
        assert_eq!(out.len(), 176400, "两段区间合计应恰为 2 秒");
        assert_eq!(out[0], frame_value(44100), "第一段起点帧错位");
        assert_eq!(
            out[88200],
            frame_value(88200),
            "切换后第二段起点帧错位（下一曲开头丢失）"
        );
        assert_eq!(
            out[out.len() - 2],
            frame_value(88200 + 44100 - 1),
            "第二段终点帧错位"
        );
        let _ = std::fs::remove_file(&path);
    }

    /// gapless 吞尾回归：生产尺寸环（192000 样本
    /// ≈ 2 秒）+ 实时速率消费——切换时旧曲尾巴滞留在环里。修复前
    /// frames_played 混入尾巴帧，排空判定提前成立、新曲结尾被吞（输出
    /// 缺一个尾巴时长）；修复后尾巴帧计入推入基线，两段必须恰为 2 秒整。
    #[test]
    fn play_range_gapless_realtime_tail() {
        let path = make_ramp_wav(132300); // 3 秒
        let (out, switched, _, _, _) = drive_with(
            vec![
                DecoderCmd::LoadRange {
                    path: path.clone(),
                    start_secs: 1.0,
                    end_secs: Some(2.0),
                },
                DecoderCmd::Preload(Some(PreloadTarget::range(path.clone(), 2.0, Some(3.0)))),
            ],
            192000, // 生产尺寸：RING_CAPACITY
            true,   // 实时速率消费，尾巴保持在环里
        );
        assert!(switched, "相邻区间应发生无缝切换");
        assert_eq!(out.len(), 176400, "两段区间合计应恰为 2 秒（结尾不得被吞）");
        assert_eq!(out[0], frame_value(44100), "第一段起点帧错位");
        assert_eq!(
            out[out.len() - 2],
            frame_value(88200 + 44100 - 1),
            "第二段终点帧错位（吞尾证据）"
        );
        let _ = std::fs::remove_file(&path);
    }

    /// 丢弃样本不得计入无缝切换尾巴：旧公式会多算 2,000 帧，
    /// 使最终排空条件延迟甚至永不成立；异常计数一律饱和归零。
    #[test]
    fn gapless_tail_excludes_dropped_samples() {
        assert_eq!(tail_frames_after_drops(100_000, 0, 2, 60_000), 40_000);
        assert_eq!(tail_frames_after_drops(100_000, 4_000, 2, 60_000), 38_000);
        assert_eq!(tail_frames_after_drops(2_000, 4_000, 2, 60_000), 0);
        assert_eq!(tail_frames_after_drops(100_000, 4_000, 0, 60_000), 36_000);
    }

    /// 「当前曲目」通知与通道断开退出：
    /// Load 成功应推送 (路径, None)；Stop 应推送清除（None）；发送端掉线后
    /// 解码线程必须在有限时间内退出（旧缺陷：Disconnected 当 Empty，
    /// 线程永不结束）。
    #[test]
    fn track_notifications_and_exit_on_disconnect() {
        let state = Arc::new(SharedState::default());
        let state_in = state.clone();
        state.set_playing(true);
        let (prod, _cons) = HeapRb::<f32>::new(1 << 16).split();
        let (cmd_tx, cmd_rx) = crossbeam_channel::unbounded();
        let (fin_tx, _fin_rx) = crossbeam_channel::unbounded();
        let (fail_tx, _fail_rx) = crossbeam_channel::unbounded::<()>();
        let (sw_tx, _sw_rx) = crossbeam_channel::unbounded();
        let (cur_tx, cur_rx) = crossbeam_channel::unbounded::<Option<CurrentTrack>>();
        let close = Arc::new(AtomicBool::new(false));
        let close_in = close.clone();
        let path = make_ramp_wav(44100); // 1 秒
        let handle = std::thread::spawn(move || {
            decoder_loop(
                prod, cmd_rx, state_in, fin_tx, fail_tx, sw_tx, cur_tx, close_in, 44100, 2,
            );
        });
        cmd_tx
            .send(DecoderCmd::Load(path.clone()))
            .expect("发 Load");
        // Load 通知：路径 + 整文件区间 None。
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let load_notify = loop {
            if let Some(n) = cur_rx.try_recv().ok().flatten() {
                break n;
            }
            assert!(std::time::Instant::now() < deadline, "Load 通知超时");
            std::thread::sleep(Duration::from_millis(2));
        };
        assert_eq!(load_notify.0, path, "Load 应推送当前曲目路径");
        assert_eq!(load_notify.1, None, "整文件曲目区间为 None");
        // Stop 通知：清除（None）。
        cmd_tx.send(DecoderCmd::Stop).expect("发 Stop");
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let stop_notify = loop {
            if let Ok(n) = cur_rx.try_recv() {
                break n;
            }
            assert!(std::time::Instant::now() < deadline, "Stop 通知超时");
            std::thread::sleep(Duration::from_millis(2));
        };
        assert!(stop_notify.is_none(), "Stop 应推送清除当前曲目");
        // 发送端掉线：解码线程必须退出。
        drop(cmd_tx);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !handle.is_finished() {
            assert!(std::time::Instant::now() < deadline, "断开后解码线程未退出");
            std::thread::sleep(Duration::from_millis(10));
        }
        handle.join().expect("解码线程 join");
        let _ = std::fs::remove_file(&path);
    }
}
