//! # tuneux-fx 程序入口
//!
//! tuneux-fx 是插件化命令行音乐播放器（TUI）。界面组织沿用经典布局
//! （菜单栏 + 以播放列表为核心的工作区 + 状态栏 + 功能键栏）；快捷键与
//! tuneux 统一。
//!
//! 本文件负责：
//! 1. 初始化终端（进入 raw 模式、切换备用屏幕）；
//! 2. 加载配置并启动 TUI 主事件循环；
//! 3. 退出时恢复终端状态并保存配置与播放列表。

// 测试代码允许 unwrap：断言失败即测试失败，语义与生产路径不同
//（生产路径零 unwrap 由 workspace lints 强制）。
#![cfg_attr(test, allow(clippy::unwrap_used))]
// 项目内部模块（配置/浏览器/媒体键/播放列表/TUI；歌词/元数据在 mediax）
mod config;
mod fs_browser;
mod media_key;
mod playlist;
mod tui;

// 标准库
use std::io::{self, Stdout};
use std::time::Duration;

// 第三方库
use crossterm::{
    event::{
        self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind,
        KeyModifiers,
    },
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{backend::CrosstermBackend, Terminal};

use crate::config::{RepeatMode, SpectrumMode};
use crate::playlist::NavOutcome;
use crate::tui::app::App;
use crate::tui::render::{draw, layout_metrics};

/// 应用错误类型：聚合为 trait 对象，配置/音频/IO 错误对用户均不致命。
type AppResult<T> = Result<T, Box<dyn std::error::Error>>;

/// 程序入口：加载配置 → 初始化终端 → 主循环 → 退出时保存配置、恢复终端。
fn main() -> AppResult<()> {
    // 启动时清理上次崩溃残留的本族临时件/探测件（程序目录与配置回退目录）。
    tuneux_commonx::startup_cleanup("tuneux-fx");
    let mut config = config::load();
    let terminal = init_terminal()?;
    // 进入 raw 模式 + 备用屏后安装 panic hook：任何 panic 都必须先恢复终端。
    install_panic_hook();
    // 无论 run 是否出错，都要恢复终端状态并保存配置。
    let result = run(terminal, &mut config);
    restore_terminal()?;
    config::save(&config);
    result
}

/// panic hook：panic 时先尽力恢复终端再打印，避免终端残废在 raw 模式。
fn install_panic_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen, DisableMouseCapture);
        default_hook(info);
    }));
}

/// 初始化终端：raw 模式 + 备用屏幕，返回绑定 crossterm 后端的 Terminal。
fn init_terminal() -> AppResult<Terminal<CrosstermBackend<Stdout>>> {
    enable_raw_mode()?;
    let terminal = (|| {
        execute!(io::stdout(), EnterAlternateScreen, EnableMouseCapture)?;
        let backend = CrosstermBackend::new(io::stdout());
        Ok(Terminal::new(backend)?)
    })();
    if terminal.is_err() {
        let _ = restore_terminal();
    }
    terminal
}

/// 恢复终端到正常状态（退出前必须调用）。
fn restore_terminal() -> AppResult<()> {
    let raw_result = disable_raw_mode();
    let screen_result = execute!(io::stdout(), LeaveAlternateScreen, DisableMouseCapture);
    raw_result?;
    screen_result?;
    Ok(())
}

/// 主事件循环：渲染 → 等待事件 → 处理事件 → 重复；q / Ctrl+C 退出。
///
/// 用带超时的 poll 而非阻塞 read，以便每帧轮询音频引擎的 EOF 事件
///（自动切下一曲）并周期刷新进度条。超时自适应：播放中且频谱可见时
/// 约 30 FPS（频谱顺滑），否则 100 ms（省电）。
fn run(
    mut terminal: Terminal<CrosstermBackend<Stdout>>,
    config: &mut crate::config::Config,
) -> AppResult<()> {
    let mut app = App::new(config);
    // 上次自动保存时间：定期落盘，防直接关窗口丢状态。
    let mut last_save = std::time::Instant::now();
    let mut non_utf8_save_warned = false;
    // 上一帧时刻：用于计算帧间隔，驱动频谱峰值按秒衰减（帧率无关）。
    let mut last_frame = std::time::Instant::now();
    let mut scan_added = 0usize;
    // 系统媒体键：默认开启，可由配置的 `media_keys_enabled = false` 关闭。
    // 平台不支持（macOS）或 D-Bus 不可用（headless）时返回 None，静默缺失。
    let media_key_handle = if config.media_keys_enabled {
        media_key::spawn_media_key_listener()
    } else {
        None
    };

    loop {
        // 绘制前按当前终端尺寸校正浏览器/播放列表的滚动偏移：键盘与滚轮导航
        // 保持选中项居中，鼠标单击列表时暂留原滚动位以保护双击命中行。
        // 高度推算统一走 layout_metrics（布局单一真相源）。
        let size = terminal.size()?;
        let metrics = layout_metrics(
            (size.width, size.height),
            app.spectrum_mode,
            app.lyrics_mode,
            app.left_panel,
            app.search_mode,
            app.search_target,
            config.browser_ratio,
        );
        // 目录异步载入结果：到达后应用到浏览器（后台线程读大目录不卡 UI）。
        if let Ok((gen, resolved, result)) = app.dir_load_rx.try_recv() {
            // 只应用最新一次导航的结果，丢弃陈旧结果。
            if gen + 1 == app.dir_load_gen {
                match result {
                    Ok(entries) => {
                        // 搜索期间到达的导航结果：新目录使搜索范围失效，
                        // 一并退出搜索态（apply_loaded 会复位浏览器搜索状态，
                        // 这里同步清 App 侧标志，避免两边状态错位）。
                        if app.in_browser_search() {
                            app.search_mode = false;
                            app.search_query.clear();
                        }
                        // 应用即记录「上次目录」：异步导航的 cwd 此刻才变，
                        // 只在按键后记录会存进旧目录（Enter 后立即退出尤甚）。
                        config.last_dir = Some(resolved.clone());
                        app.browser.apply_loaded(resolved, entries);
                    }
                    Err(e) => app.flash_message(&e),
                }
            }
        }
        // 浏览器搜索的异步收集结果：代次匹配（重进搜索前的陈旧收集丢弃）
        // 且仍在搜索态时提交给浏览器；已退出搜索则由其内部丢弃。
        if let Ok((gen, entries, truncated)) = app.search_load_rx.try_recv() {
            if gen + 1 == app.search_load_gen {
                app.browser.apply_search_collected(entries, truncated);
            }
        }
        // 播放列表行每帧只算一次，供居中滚动校正（鼠标单击时保留原位）与渲染共用。
        let rows = app.playlist_rows();
        // 插件可视化面板：每帧把最新频谱推给插件并取回字符画（仅插件面板
        // 可见且有插件装载时；插件只产文本、宿主负责贴上）。
        if app.spectrum_mode == crate::config::SpectrumMode::Plugin
            && !app.visual_plugins.is_empty()
        {
            // L/R 平均合并为单声道频谱（与频谱面板同口径）。
            let bands = app.engine.as_ref().map(|e| {
                let [l, r] = e.spectrum_lr();
                let mut merged = [0.0f32; tuneux_corex::spectrum::N_BANDS];
                for i in 0..tuneux_corex::spectrum::N_BANDS {
                    merged[i] = ((l[i] + r[i]) / 2.0).clamp(0.0, 1.0);
                }
                merged
            });
            if let Some(bands) = bands {
                // 多个可视化插件时取最后一个产出的画面（当前随包一个）。
                for v in &mut app.visual_plugins {
                    let p = &mut v.plugin;
                    p.set_meter(&bands);
                    if p.call_tick().is_ok() {
                        if let Some(text) = p.read_visual() {
                            app.visual_text = text;
                        }
                    }
                }
            }
        }
        if app.keep_scroll_after_click {
            app.browser.ensure_visible(metrics.browser_visible_h);
            app.ensure_playlist_visible(&rows, metrics.playlist_visible_rows);
        } else {
            app.browser.center_on_selected(metrics.browser_visible_h);
            app.center_playlist_selected(&rows, metrics.playlist_visible_rows);
        }

        // 元数据后台回填：先合入结果、再按缺失补请求，然后才渲染——这样
        // 本帧合入的时长当帧就能画出来（放在渲染之后会晚一帧）。
        // 启动恢复与目录扫描共用同一回填；每帧有界合入，避免大列表阻塞绘制。
        app.drain_metadata_backfill(64);
        // 补非扫描入口（恢复 / M3U / 拖拽 / 单文件加入）的元数据缺口，
        // 让时长列与组头汇总读齐；预取期间持续重绘直到追平。
        let requested = app.request_missing_metadata(16);
        // 封面墙缩略图：合入后台已建好的结果；池仍忙时持续重绘，
        // 让封面随结果陆续出现（而不是首次打开卡住等全部建完）。
        let covers_merged = app.cover_thumbs.drain(16);
        let covers_busy = covers_merged > 0 || !app.cover_thumbs.is_idle();
        let metadata_busy = requested > 0 || !app.metadata_pool.is_idle();

        // 渲染界面。
        let dt = last_frame.elapsed();
        last_frame = std::time::Instant::now();
        terminal.draw(|frame| draw(frame, &mut app, config, &rows, dt))?;

        // 拉取 engine 错误 + 自动清除过期（每帧轮询）。
        app.refresh_last_error();

        // 帧率自适应：播放中且频谱可见时缩短 poll 超时（约 30 FPS），
        // 让频谱/进度动画顺滑；否则维持 100 ms，降低空转开销。
        let animating = app.spectrum_mode != SpectrumMode::Hidden
            && app.engine.as_ref().is_some_and(|e| e.is_playing());
        let frame_wait = if animating {
            Duration::from_millis(33)
        } else if metadata_busy || covers_busy {
            // 元数据预取进行中：及时重绘，让时长列 / 组头随结果合入尽快出现。
            Duration::from_millis(50)
        } else {
            Duration::from_millis(100)
        };
        // 事件：frame_wait 超时 poll，放行 Press 与列表导航键的 Repeat。
        if event::poll(frame_wait)? {
            match event::read()? {
                Event::Key(key) if is_key_event_accepted(&key, app.is_text_input_active()) => {
                    app.keep_scroll_after_click = false;
                    let picker_was_active = app.file_picker.is_some();
                    if !app.handle_key(key, config) {
                        break;
                    }
                    if let Some(picker) = app.file_picker.as_ref() {
                        config.last_dir = Some(picker.cwd().to_path_buf());
                    } else if !picker_was_active {
                        config.last_dir = Some(app.browser.cwd().to_path_buf());
                    }
                }
                // 鼠标：单击选中 / 双击激活 / 滚轮移选中（tui/app/mouse.rs）。
                Event::Mouse(me) => {
                    let picker_was_active = app.file_picker.is_some();
                    app.handle_mouse(me, config);
                    if let Some(picker) = app.file_picker.as_ref() {
                        config.last_dir = Some(picker.cwd().to_path_buf());
                    } else if !picker_was_active {
                        config.last_dir = Some(app.browser.cwd().to_path_buf());
                    }
                }
                _ => {}
            }
            // 菜单与命令模式共用退出标志；键盘直接退出仍由 handle_key 返回 false。
            if app.quit_requested {
                break;
            }
        }

        // 音频引擎报告"播放结束"（EOF）：自动切下一曲。
        let got_finished = app
            .engine
            .as_ref()
            .is_some_and(|e| e.poll_finished().is_some());
        // 播放失败事件（打开/解码/重采样失败）：强制下一首，单曲循环也不重复失败曲。
        let got_failed = app
            .engine
            .as_ref()
            .is_some_and(|e| e.poll_failed().is_some());
        if got_finished {
            app.consecutive_failures = 0;
            // ReplayGain：曲目播完，缓存其测量增益（下次播放该曲生效）。
            tuneux_mediax::cache_replay_gain_measurement(
                app.engine.as_ref().and_then(|e| e.take_measured_gain_db()),
                app.current_path.clone(),
                app.current_item_is_cue(),
                &mut app.replay_gain_cache,
            );
            let outcome = app.playlist.next(config.repeat);
            match outcome {
                NavOutcome::Switch(_) | NavOutcome::Repeat => {
                    app.handle_nav_outcome(outcome, config);
                }
                NavOutcome::End => {}
            }
        }
        if got_failed {
            // 三端共用同一份失败决议（mediax）：未达上限继续跳；达到上限
            // 计数饱和、停止自动跳曲，只有用户手动发起点播才清零——不再出现
            // 「提示后清零、再失败 10 次又循环」的假熔断。
            let (count, keep_skipping) =
                tuneux_mediax::advance_failure_count(app.consecutive_failures);
            app.consecutive_failures = count;
            if keep_skipping {
                // 播放失败：强制跳下一首（单曲循环按"顺序"语义，不重复失败曲）。
                // 错误提示已由 refresh_last_error 显示（"打开失败/解码错误"）。
                let skip_repeat = if config.repeat == RepeatMode::Single {
                    RepeatMode::Off
                } else {
                    config.repeat
                };
                let outcome = app.playlist.next(skip_repeat);
                if let NavOutcome::Switch(_) = outcome {
                    app.handle_nav_outcome(outcome, config);
                }
            } else {
                // 达到上限：停止自动跳曲（计数保持在上限，不在此清零）。
                let m = app.i18n.t("msg.consecutive_fail").into_owned();
                app.flash_message(&m);
            }
        }

        // 波形包络渐进积累（与 max 同款：每帧从引擎取 128 样本峰值）
        if let Some(engine) = &app.engine {
            let (pos, dur) = (engine.position(), engine.duration());
            if dur > 0.0 {
                let [wl, wr] = engine.waveform_lr();
                let peak = wl
                    .iter()
                    .chain(wr.iter())
                    .map(|v| v.abs())
                    .fold(0.0f32, f32::max);
                if peak > 0.001 {
                    let pos = tuneux_mediax::cue_relative_position(pos, app.current_cue().as_ref());
                    let bucket = ((pos / dur) * 256.0) as usize;
                    if bucket < app.track_envelope.len() {
                        app.track_envelope[bucket] = app.track_envelope[bucket].max(peak);
                    }
                }
            }
        }

        // 显示排序由 display_order 负责；保持插入序以稳定播放索引。
        {
            let mut drained = 0;
            while drained < 64 {
                match app.scan_pool.try_recv() {
                    Some(tuneux_mediax::scan_pool::ScanEvent::Items(batch)) => {
                        let was_empty = app.playlist.is_empty();
                        // 回填元数据缓存：标题/歌手搜索对刚加入的未播曲目可命中。
                        app.fill_scan_metadata_cache(&batch);
                        drained += batch.len();
                        scan_added += if config.dedup_on_add {
                            app.playlist.add_many_dedup(batch)
                        } else {
                            let count = batch.len();
                            app.playlist.add_many(batch);
                            count
                        };
                        if was_empty && app.playlist.current_index().is_none() {
                            if let Some(first) = app.playlist.display_order().first().copied() {
                                app.playlist.jump_to(first);
                                app.handle_nav_outcome(playlist::NavOutcome::Switch(first), config);
                            }
                        }
                    }
                    Some(tuneux_mediax::scan_pool::ScanEvent::CueError { path, message }) => {
                        drained += 1;
                        app.flash_message(&format!("{}：{message}", path.display()));
                    }
                    None => break,
                }
            }
            app.finish_open_if_idle();
            if app.scan_pool.is_idle() && scan_added > 0 {
                app.flash_message(
                    &app.i18n
                        .t("msg.added")
                        .replace("{}", &scan_added.to_string()),
                );
                scan_added = 0;
            }
        }

        // Gapless 无缝切曲：解码线程已切到预载曲目，只发 track_switched 不发
        // finished。前端只更新 UI 状态（索引/元数据/进度基准），不重发 Play。
        let gapless_switched = app
            .engine
            .as_ref()
            .is_some_and(|e| e.poll_track_switched().is_some());
        if gapless_switched {
            app.consecutive_failures = 0;
            // ReplayGain：无缝切曲也缓存旧曲测量结果；必须先于
            // advance_ui_on_gapless（那会把 current_path 换成新曲）。
            tuneux_mediax::cache_replay_gain_measurement(
                app.engine.as_ref().and_then(|e| e.take_measured_gain_db()),
                app.current_path.clone(),
                app.current_item_is_cue(),
                &mut app.replay_gain_cache,
            );
            app.advance_ui_on_gapless(config);
        }

        // 系统媒体键事件：Linux 经 MPRIS / Windows 经 rdev 到达，映射为播放操作。
        if let Some(handle) = &media_key_handle {
            // 回灌真实播放状态与曲目标题（Linux MPRIS 桌面面板显示用）。
            if let (Some(playing), Some(title)) = (&handle.playing, &handle.title) {
                let is_playing = app.engine.as_ref().is_some_and(|e| e.is_playing());
                playing.store(is_playing, std::sync::atomic::Ordering::Relaxed);
                let title_str = app
                    .current_metadata
                    .as_ref()
                    .and_then(|m| m.title.clone())
                    .unwrap_or_default();
                // 锁中毒安全：即便锁被某线程 panic 污染，也取出守卫正常写入。
                *title.lock().unwrap_or_else(|e| e.into_inner()) = title_str;
            }
            // 单轮读取有界并合并同类事件，超额部分留到下一轮。
            for ev in tuneux_commonx::media_key::drain_media_key_events(
                &handle.rx,
                tuneux_commonx::media_key::MEDIA_KEY_DRAIN_LIMIT,
            ) {
                match ev {
                    media_key::MediaKeyEvent::PlayPause => app.toggle_play(),
                    media_key::MediaKeyEvent::Next => app.advance_to_next_track(config),
                    media_key::MediaKeyEvent::Prev => app.advance_to_prev_track(config),
                    media_key::MediaKeyEvent::VolumeUp => app.volume_up(),
                    media_key::MediaKeyEvent::VolumeDown => app.volume_down(),
                }
            }
        }

        // 同步音量到配置（退出时持久化），并记录当前播放位置（接着听）。
        // 仅在真实播放中且位置 > 0.5 秒时写：避免切曲间隙把上一曲的旧位置写
        // 到新曲路径，也避免 0 位置误删已有断点。CUE 分轨不写断点——断点表
        // 以文件路径为键，整轨位置会覆盖该文件普通播放的续播点。
        let current_is_cue = app.current_item_is_cue();
        if let Some(engine) = &app.engine {
            config.volume = engine.volume();
            if engine.is_playing() && !current_is_cue {
                if let Some(path) = &app.current_path {
                    let pos = engine.position();
                    if pos > 0.5 {
                        app.playlist_state.save_position(path, pos);
                    }
                }
            }
        }

        // 每 5 秒自动落盘一次：直接关窗口时最多丢最近 5 秒状态。
        if last_save.elapsed() >= Duration::from_secs(5) {
            app.save_playlist_to_state();
            if let Some(message) = tuneux_commonx::non_utf8_save_message(
                config::save_playlist_state(&app.playlist_state),
                &app.i18n,
                &mut non_utf8_save_warned,
            ) {
                app.flash_message(&message);
            }
            config::save(config);
            last_save = std::time::Instant::now();
        }
    }
    // 退出前保存播放列表 + 进度，下次启动自动恢复。
    app.save_playlist_to_state();
    if let Some(message) = tuneux_commonx::non_utf8_save_message(
        config::save_playlist_state(&app.playlist_state),
        &app.i18n,
        &mut non_utf8_save_warned,
    ) {
        app.flash_message(&message);
    }
    Ok(())
}

/// 允许所有 Press 事件，以及列表导航键的长按 Repeat 事件；
/// 释放事件与非导航键的 Repeat 均忽略，避免误触连发切换/删除。
fn is_key_event_accepted(key: &KeyEvent, in_text_input: bool) -> bool {
    match key.kind {
        KeyEventKind::Press => true,
        KeyEventKind::Repeat => {
            if key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            {
                return false;
            }
            match key.code {
                KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown => true,
                KeyCode::Char('j' | 'k') => !in_text_input,
                _ => false,
            }
        }
        KeyEventKind::Release => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeatable_navigation_keys_allow_repeat_while_actions_do_not() {
        let mk = |code, kind| KeyEvent::new_with_kind(code, KeyModifiers::NONE, kind);
        assert!(is_key_event_accepted(
            &mk(KeyCode::Down, KeyEventKind::Repeat),
            false
        ));
        assert!(is_key_event_accepted(
            &mk(KeyCode::Up, KeyEventKind::Repeat),
            true
        ));
        assert!(is_key_event_accepted(
            &mk(KeyCode::Char('k'), KeyEventKind::Repeat),
            false
        ));
        assert!(!is_key_event_accepted(
            &mk(KeyCode::Char('k'), KeyEventKind::Repeat),
            true
        ));
        assert!(!is_key_event_accepted(
            &mk(KeyCode::Char(' '), KeyEventKind::Repeat),
            false
        ));
        assert!(!is_key_event_accepted(
            &mk(KeyCode::Down, KeyEventKind::Release),
            false
        ));
    }
}
