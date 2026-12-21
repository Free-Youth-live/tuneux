//! # 应用状态与按键处理
//!
//! 持有 TUI 需要的所有可变状态：文件浏览器、音频引擎、播放列表、
//! 频谱数据、搜索、错误显示等。所有键盘输入也在此处理。
//!
//! 本目录按领域拆分为子模块（每个子模块一个 `impl App` 扩展块）：
//! - [`media`]：元数据缓存、歌词加载、封面解码
//! - [`cue`]：CUE 分轨解析与展开
//! - [`search`]：搜索与过滤（含 SearchTarget 枚举）
//! - [`playback`]：播放控制（engine 交互）
//! - [`actions`]：列表与浏览器操作
//! - [`keys`]：按键处理（keymap、动作分派）

mod actions;
mod cue;
mod keys;
mod media;
mod playback;
mod search;

use std::path::PathBuf;

use crossbeam_channel;
use image;

use crate::config::{Config, LeftPanel, LyricsMode, PlaylistState, SpectrumMode};
use crate::fs_browser;
use crate::playlist;
use tuneux_corex as audio;
use tuneux_mediax::lyrics;
use tuneux_mediax::metadata;

// 搜索目标重导出：render/layout.rs 依赖 `crate::tui::app::SearchTarget` 路径。
pub use self::search::SearchTarget;

/// 应用运行时状态。
///
/// 集中持有 TUI 需要的所有可变状态：文件浏览器与音频引擎。
pub struct App {
    /// 文件浏览器（浏览目录、选中音乐）。
    pub browser: fs_browser::FsBrowser,
    /// 目录异步载入发送端：后台线程读目录后发回 (代次, 目录, 结果)。
    pub dir_load_tx:
        crossbeam_channel::Sender<(u64, PathBuf, Result<Vec<fs_browser::Entry>, String>)>,
    /// 目录异步载入接收端。
    pub dir_load_rx:
        crossbeam_channel::Receiver<(u64, PathBuf, Result<Vec<fs_browser::Entry>, String>)>,
    /// 目录载入代次：每次导航 +1，用于丢弃陈旧结果（快速连按只应用最新）。
    pub dir_load_gen: u64,
    /// 浏览器搜索的异步收集：后台线程递归收集目录树后发回 (代次, 条目, 是否截断)。
    pub search_load_tx: crossbeam_channel::Sender<(u64, Vec<fs_browser::Entry>, bool)>,
    /// 浏览器搜索收集接收端。
    pub search_load_rx: crossbeam_channel::Receiver<(u64, Vec<fs_browser::Entry>, bool)>,
    /// 搜索收集代次：每次进入搜索 +1，用于丢弃陈旧收集（重进搜索 / 切目录后）。
    pub search_load_gen: u64,
    /// 音频引擎（播放控制、状态读取）。Option 因为引擎初始化可能失败，
    /// 失败时退化为"只能浏览不能播放"，不让整个程序崩溃。
    pub engine: Option<audio::Engine>,
    /// 当前播放曲目的元数据（标题/艺术家/专辑/技术参数）。
    /// 未播放时为 None。播放新曲时由 Enter 触发更新。
    pub current_metadata: Option<metadata::TrackMetadata>,
    /// 元数据缓存：path → 已提取的 TrackMetadata。
    ///
    /// 用途：避免对同一文件重复 probe。`from_file` 内部会读文件头取标签
    /// 和时长，对一首 50MB 的 FLAC 大概要几毫秒。用户反复按 Enter 切歌
    /// 切回同一首时直接走缓存。
    ///
    /// 不做失效处理：用户播放期间不会修改文件（编辑器的 lock 也不可能命中
    /// 音乐文件）。如果以后有"重新读取文件元数据"需求再补 mtime 校验。
    pub metadata_cache: std::collections::HashMap<PathBuf, metadata::TrackMetadata>,
    pub scan_pool: tuneux_mediax::scan_pool::ScanPool,
    /// 后台元数据预取池：补齐播放列表里尚未读到时长的条目（组头总时长、
    /// 时长列）。元数据缓存按需填充——只有光标选中的曲目才会读盘，未被
    /// 看过的曲目时长为空，组头总时长会随光标移动不断变大。
    pub metadata_pool: tuneux_mediax::metadata_pool::MetadataPool,
    /// 已提交给预取池、尚未合入的路径（防重复提交同一文件）。
    pub metadata_pending: std::collections::HashSet<std::path::PathBuf>,
    /// 元数据缓存的使用序（队尾 = 最近使用）：配合 LRU 上限维护，超限逐出
    /// 队头（最久未用），但绝不逐出正在播放的曲目。与 replay_gain_order 同范式。
    pub metadata_order: std::collections::VecDeque<PathBuf>,
    /// ReplayGain 增益缓存：path → 整曲增益（dB）。
    /// 首次播放无缓存（增益 1.0），播放中分析完成后缓存，下次播放生效。
    pub replay_gain_cache: std::collections::BTreeMap<PathBuf, f64>,
    /// ReplayGain 缓存的使用序（队尾 = 最近使用）：配合 cache_replay_gain
    /// 的 LRU 上限维护，超限逐出队头（最久未用）。
    pub replay_gain_order: std::collections::VecDeque<PathBuf>,
    /// 恢复期元数据后台回填接收端：启动恢复只加条目不阻塞，from_file
    /// （内含封面字节读取）由 restore-meta 线程完成后逐帧合入缓存。
    pub restore_meta_rx: crossbeam_channel::Receiver<(PathBuf, metadata::TrackMetadata)>,
    /// 播放列表（按插入序存，显示时按专辑-曲序排序）
    pub playlist: playlist::Playlist,
    /// 播放状态（播放列表 + 每首进度），退出时保存到独立文件 tuneux-playlist.toml。
    pub playlist_state: PlaylistState,
    /// i18n 查询器：请求语言表（`locales/<lang>.txt`）+ zh 内置兜底。
    pub i18n: tuneux_commonx::I18n,
    /// 当前焦点面板（Tab 切换）
    pub focus: playlist::Panel,
    /// 左侧面板状态（`b` 键浏览器 / `c` 键封面，二者互斥；隐藏时给列表更多空间）。
    /// 默认 Hidden（列表为主），按 b 在左侧弹出浏览器，按 c 弹出专辑封面。
    pub left_panel: LeftPanel,
    /// 频谱显示模式（`v` 键切换：关 → 半屏 → 全屏 → 示波器 → 关）。
    /// 默认 Hidden——开屏给完整的播放列表，用户想看的时再 v 键唤出。
    pub spectrum_mode: SpectrumMode,
    /// 频谱 / 电平表 / 示波器的字符风格（配置键 `bar_style` 解析而来，
    /// 非法值回落 Matrix）。
    pub bar_style: tuneux_mediax::BarStyle,
    /// 播放介质风格（`m` 键循环：无 → 4 磁带 → 4 黑胶 → 无）。
    /// 只作用于声音（corex DSP 修饰），不改变界面布局。
    pub playback_medium: audio::PlaybackMedium,
    /// 歌词显示模式（`l` 键切换：隐藏 ↔ 显示）。
    /// 默认 Hidden，可与频谱共存（歌词控制横向分屏，频谱控制纵向分屏）。
    pub lyrics_mode: LyricsMode,
    /// 当前曲目的歌词。优先同目录同名 .lrc，无则用内嵌歌词标签。无则 None。
    pub current_lyrics: Option<lyrics::Lyrics>,
    /// 封面图解码缓存：(track_path, decoded DynamicImage)。
    /// 切歌时清空；同一首歌内复用——避免每帧重新解码。
    pub cover_cache: Option<(PathBuf, image::DynamicImage)>,
    /// 当前封面面板缩略图缓存：(path, 请求宽, 请求高, 实际宽, 实际高, RGBA)。
    /// 面板尺寸不变时复用，避免每帧 resize_exact + to_rgba8。
    pub cover_thumb: Option<(PathBuf, u32, u32, u32, u32, image::RgbaImage)>,
    /// 封面解码负缓存：记录解码失败的曲目路径，命中后不再重试、不刷屏。
    pub cover_failed_path: Option<PathBuf>,
    /// 无封面负标记：已确认标签里没有封面的文件路径，不再重复整文件标签探测。
    pub coverless_files: std::collections::HashSet<PathBuf>,
    /// 封面浏览：选中的专辑索引（0 起）。
    pub cover_browser_sel: usize,
    /// 封面浏览：网格滚动偏移（第一个可见专辑的索引）。
    pub cover_browser_scroll: usize,
    /// 封面浏览：当前可视格数（渲染时写入，按键层据此让选中滚入可视窗）。
    pub cover_browser_visible: usize,
    /// 封面浏览：当前可视列数（渲染时写入，按键层据此做左右移动与按行翻页）。
    pub cover_browser_cols: usize,
    /// 封面墙缩略图缓存 + 后台池（三产品共用，口径统一在 mediax）。
    /// 渲染只读已就绪的缓存；未命中时由 `thumb` 提交后台请求并先返回 None。
    pub cover_thumbs: tuneux_mediax::CoverThumbStore,
    /// 当前正在播放的文件路径（items 索引对应的 .path）。
    /// 用于：
    /// 1. **记住播放进度**：切曲前/退出前用这个 path 存 position
    /// 2. **接着上次听**：重新播放同一文件时查表 resume
    pub current_path: Option<PathBuf>,
    /// 搜索模式：true 时输入框收字符、键全被吃，不再走全局快捷键。
    pub search_mode: bool,
    /// 搜索关键词（空 = 不过滤）。
    pub search_query: String,
    /// 搜索目标面板（播放列表 / 文件浏览器）。仅 search_mode 为 true 时有意义。
    pub search_target: SearchTarget,
    /// 最近一次错误（解码/打开失败），由 engine.take_last_error() 喂入。
    /// 显示 N 秒后自动清除（防止错误信息永久占屏）。
    pub last_error: Option<String>,
    /// last_error 的显示起始时间，用于 5 秒后自动清。
    pub last_error_at: Option<std::time::Instant>,
    /// 连续播放失败计数：列表全损坏时避免自动跳曲无限循环。达到阈值即停止
    /// 自动跳（计数饱和在上限），用户手动发起点播（play_and_update_current 的
    /// 手动路径）清零后恢复。
    pub consecutive_failures: u32,
    /// 频谱字符的 100ms 时间槽，与鼠标、键盘或动画触发的重绘次数无关。
    pub spectrum_tick: u64,
    /// 频谱峰值保持状态机（频段维度，0.0-1.0），用于"峰值保持白帽"：
    /// 绿柱实时跟随能量，白帽从峰值缓慢下落。RefCell 内部可变，便于渲染侧持 `&App` 更新。
    pub spectrum_peaks: std::cell::RefCell<audio::spectrum::SpectrumPeakHold>,
    /// "关于"弹窗是否可见（`?` 键切换，任意键关闭）。
    /// 显示版本号、开源声明、版权声明，覆盖在主界面之上。
    pub about_visible: bool,
    /// 当前曲目属性弹窗（`i` / Alt+Enter 唤起，任意键关闭）。
    pub properties_visible: bool,
    /// 清空播放列表的确认状态：true 时再按 x 才真正清空（防误触）。
    pub pending_clear: bool,
    /// 清空确认的发起时刻：与提示同寿命（5 秒过期），防止提示消失后误清空。
    pub pending_clear_at: Option<std::time::Instant>,
}

/// 启动恢复时进入播放列表的条目：只剔除不能成为条目的路径（历史混入的
/// 封面图 / `.nfo` 等，判据与加载期清洗同源）；**文件暂不存在也保留**——
/// 外接盘未挂载、文件被移走都不该让列表凭空少一块，清理由 `Ctrl+Y` 显式做。
fn items_to_restore(items: &[playlist::PlaylistItem]) -> Vec<playlist::PlaylistItem> {
    items
        .iter()
        .filter(|item| tuneux_mediax::m3u::is_playlist_item_path(&item.path))
        .cloned()
        .collect()
}

/// 恢复期元数据回填的路径清单：已失效路径跳过，同一文件只回填一次
/// （CUE 多分轨与重复条目共用同一整轨文件）。
fn restore_backfill_paths(items: &[playlist::PlaylistItem]) -> Vec<PathBuf> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for item in items {
        if item.path.exists() && seen.insert(item.path.clone()) {
            out.push(item.path.clone());
        }
    }
    out
}

impl App {
    /// 当前播放曲目路径（属性弹窗显示用）；无当前曲时 None。
    pub fn current_file_path(&self) -> Option<&std::path::Path> {
        self.playlist
            .current_index()
            .and_then(|i| self.playlist.items().get(i))
            .map(|it| it.path.as_path())
    }

    /// 引擎启动失败时 engine 为 None，程序仍可浏览。
    pub fn new(config: &Config) -> Self {
        // 主题先于任何渲染初始化；运行中经 t 键 / set_theme 即时切换。
        crate::tui::palette::init(&config.theme);
        let initial = config.effective_last_dir();
        // 解析配置里的介质风格（同源解析一次，供引擎下发与 App 字段共用）。
        let medium: audio::PlaybackMedium = config
            .playback_medium
            .parse()
            .unwrap_or(audio::PlaybackMedium::None);
        // i18n 先于引擎构建：初始化失败的提示同样走语言表。
        let i18n = crate::config::build_i18n(&config.lang);
        // 启动音频引擎；失败不阻塞程序，错误经 last_error 通道显示
        //（避免 raw 模式下 eprintln 花屏）。
        let (engine, engine_init_error) = match audio::Engine::new(config.volume) {
            Ok(e) => (Some(e), None),
            Err(e) => (
                None,
                Some(i18n.t("msg.engine_fail").replace("{}", &e.to_string())),
            ),
        };
        // 启动即下发介质风格，避免配置与声音不一致（介质纯声音修饰、无画面）。
        // 一并下发 ReplayGain 开关（默认关）。
        if let Some(e) = &engine {
            let log_path = tuneux_commonx::portable_path("tuneux.log", "tuneux");
            let _ = e.enable_diagnostic_log(&log_path);
            e.diagnostic_log(
                "startup",
                &format!(
                    "version={} os={} arch={}",
                    env!("CARGO_PKG_VERSION"),
                    std::env::consts::OS,
                    std::env::consts::ARCH
                ),
            );
            e.set_medium(medium);
            e.set_replay_gain_enabled(config.replay_gain);
        }
        // 加载播放状态（独立文件 tuneux-playlist.toml）
        let (mut playlist_state, playlist_status) =
            crate::config::load_playlist_state_with_status();
        // 裁剪失效路径：断点与 ReplayGain 表按文件存在性清理（退出侧在
        // main.rs 同样裁剪一次，双向兜底强杀/崩溃场景）。
        playlist_state.prune_missing_files();
        // 加载期清洗：历史上经单文件入口混入的非音频条目（封面图 / .nfo 等）
        // 就地剔除，避免 5 秒持久化把脏条目继续落盘（与 max 同口径）。
        playlist_state
            .items
            .retain(|item| tuneux_mediax::m3u::is_playlist_item_path(&item.path));
        // 文件损坏：走 UI 通道提示（此处已在 raw 模式，eprintln 会弄脏备用屏）；
        // 备份与停写锁已在加载函数内完成，本次会话不会覆写原文件。
        // 文案构造用 commonx 统一口径（备份成败两分支，含单元测试）。
        let playlist_corrupt_msg = tuneux_commonx::config_status::corrupt_flash_msg(
            &playlist_status,
            &i18n.t("msg.state_corrupt"),
            &i18n.t("msg.state_corrupt_nobackup"),
        );

        let mut playlist = playlist::Playlist::new();
        // 旧配置迁移：shuffle_mode 缺字段默认空串、旧版写死 "off" 时，
        // 旧布尔 shuffle=true 的随机档迁移为曲目随机（不静默丢失）。
        let shuffle_mode = match config.shuffle_mode.as_str() {
            "off" | "" if config.shuffle => tuneux_mediax::ShuffleMode::Tracks,
            name => tuneux_mediax::ShuffleMode::parse(name),
        };
        playlist.set_shuffle_mode(shuffle_mode);
        playlist.set_view(config.playlist_view);

        // 恢复上次播放列表：只加入条目——组头/曲序由条目自带的 album/
        // track_number 保证正确，启动期不逐首同步 from_file（内含封面字节
        // 读取，数千条列表会阻塞数十秒）；歌手/时长等元数据由 restore-meta
        // 线程后台回填（见 restore_meta_rx 字段说明）。
        // 文件暂不存在的条目**保留**（2026-12-20 站长裁定，与 fx / max 一致）：
        // 此前静默跳过并随保存落盘，外接盘未挂载时启动一次列表就没了；现在
        // 由用户用 Ctrl+Y 显式清理。
        let restored_items = items_to_restore(&playlist_state.items);
        for item in &restored_items {
            playlist.add(item.clone());
        }
        let (restore_meta_tx, restore_meta_rx) = crossbeam_channel::unbounded();
        {
            // 同一文件多条目（CUE 分轨 / 重复）只回填一次；线程启动失败时
            // 回填静默缺失，元数据在播放时按需提取（优雅降级，不阻塞启动）。
            let backfill = restore_backfill_paths(&restored_items);
            let _ = std::thread::Builder::new()
                .name("tuneux-restore-meta".to_string())
                .spawn(move || {
                    for path in backfill {
                        let mut md = metadata::TrackMetadata::from_file(&path);
                        // 与热路径 get_or_extract_metadata 同口径：缓存不保留封面字节。
                        md.cover = None;
                        let _ = restore_meta_tx.send((path, md));
                    }
                });
        }

        // 自动选中上次播放的歌曲（高亮落在它上，用户按 Enter 才播放）。
        // CUE 优先按 path+分轨号定位，找不到再退回仅 path（与 fx 同源）。
        if let Some(current_path) = &playlist_state.current {
            let cue_want = playlist_state.current_cue;
            let exact = playlist.items().iter().position(|it| {
                &it.path == current_path && it.cue.as_ref().map(|c| c.index) == cue_want
            });
            let fallback = playlist
                .items()
                .iter()
                .position(|it| &it.path == current_path);
            if let Some(index) = exact.or(fallback) {
                playlist.set_selected(index);
                // 展开其所在专辑，保证选中项在 ByAlbum 视图下可见。
                if let Some(album) = playlist.items().get(index).and_then(|it| it.album.clone()) {
                    playlist.expand_album(&album);
                }
            }
        }

        // 目录异步载入通道：后台线程读目录，主循环轮询后应用（大目录不卡 UI）。
        let (dir_load_tx, dir_load_rx) = crossbeam_channel::unbounded();
        // 浏览器搜索收集的后台通道（同机制，见对应字段说明）。
        let (search_load_tx, search_load_rx) = crossbeam_channel::unbounded();

        // 启动期错误合并展示：引擎失败与播放列表损坏共用 last_error 通道。
        let startup_error = match (engine_init_error, playlist_corrupt_msg) {
            (Some(a), Some(b)) => Some(format!("{a}；{b}")),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        let startup_error_at = startup_error.as_ref().map(|_| std::time::Instant::now());

        Self {
            scan_pool: tuneux_mediax::scan_pool::ScanPool::new(),
            metadata_pool: tuneux_mediax::metadata_pool::MetadataPool::new(),
            metadata_pending: std::collections::HashSet::new(),
            metadata_order: std::collections::VecDeque::new(),
            browser: fs_browser::FsBrowser::open(&initial, fs_browser::browser_config()),
            dir_load_tx,
            dir_load_rx,
            dir_load_gen: 0,
            search_load_tx,
            search_load_rx,
            search_load_gen: 0,
            engine,
            current_metadata: None,
            metadata_cache: std::collections::HashMap::new(),
            // ReplayGain 缓存：从 tuneux-playlist.toml 载入上次会话的测量结果
            //（路径 → dB），本次会话内新测量结果经 save_playlist_to_state 回写。
            replay_gain_cache: playlist_state.replay_gain.clone(),
            // LRU 使用序：队尾 = 最近使用，初始按载入表的键序排列。
            replay_gain_order: playlist_state.replay_gain.keys().cloned().collect(),
            // 恢复期元数据回填接收端（App::new 起的 restore-meta 线程写入）。
            restore_meta_rx,
            playlist,
            playlist_state,
            i18n,
            focus: playlist::Panel::Playlist,
            left_panel: config.left_panel,
            spectrum_mode: config.spectrum_mode,
            bar_style: tuneux_mediax::BarStyle::from_name(&config.bar_style).unwrap_or_default(),
            playback_medium: medium,
            lyrics_mode: config.lyrics_mode,
            current_lyrics: None,
            cover_cache: None,
            cover_thumb: None,
            cover_failed_path: None,
            coverless_files: std::collections::HashSet::new(),
            cover_browser_sel: 0,
            cover_browser_scroll: 0,
            cover_browser_visible: 0,
            cover_browser_cols: 1,
            cover_thumbs: tuneux_mediax::CoverThumbStore::new(),
            current_path: None,
            search_mode: false,
            search_query: String::new(),
            search_target: SearchTarget::Playlist,
            last_error: startup_error,
            last_error_at: startup_error_at,
            consecutive_failures: 0,
            spectrum_tick: 0,
            spectrum_peaks: std::cell::RefCell::new(audio::spectrum::SpectrumPeakHold::default()),
            about_visible: false,
            properties_visible: false,
            pending_clear: false,
            pending_clear_at: None,
        }
    }

    /// 短暂提示（走 last_error 通道，5 秒后自动清除；与 fx 同源助手，
    /// 收敛各处 last_error/last_error_at 成对手写）。
    pub(crate) fn flash_message(&mut self, msg: &str) {
        self.last_error = Some(msg.to_string());
        self.last_error_at = Some(std::time::Instant::now());
    }

    /// 把当前播放列表与当前曲目写回播放状态（退出时调用，下次启动恢复）。
    pub fn save_playlist_to_state(&mut self) {
        self.playlist_state.items = self.playlist.items().to_vec();
        // 本会话只浏览未点播时 current_path 为空：回退当前选中项，
        // 不要用 None 覆盖上一会话保存的 current（跨会话自动选中失效）。
        self.playlist_state.current = self.current_path.clone().or_else(|| {
            self.playlist
                .selected_track()
                .and_then(|index| self.playlist.items().get(index))
                .map(|item| item.path.clone())
        });
        // 当前曲的 CUE 分轨号：若只选中但尚未播放，也保存选中项的分轨号，
        // 避免下次启动把该分轨退化成整文件首轨。
        let item_index = if self.current_path.is_some() {
            self.playlist.current_index()
        } else {
            self.playlist.selected_track()
        };
        self.playlist_state.current_cue = item_index
            .and_then(|i| self.playlist.items().get(i))
            .and_then(|it| it.cue.as_ref())
            .map(|c| c.index);
        // ReplayGain 测量缓存同步回持久化状态（随 tuneux-playlist.toml 落盘，
        // 下次启动经 App::new 重新载入，跨会话免重复分析）。
        // 修剪：只保留当前列表曲目或文件仍在磁盘的（测量代价高，重加入免重测）。
        self.replay_gain_cache
            .retain(|k, _| self.playlist.items().iter().any(|it| it.path == *k) || k.exists());
        self.playlist_state.replay_gain = self.replay_gain_cache.clone();
        // 断点 positions 按当前列表修剪：只保留仍在播放列表中的曲目，
        // 避免已删除/清空曲目的进度残留、文件无界增长。
        let keep: std::collections::HashSet<&std::path::Path> = self
            .playlist
            .items()
            .iter()
            .map(|it| it.path.as_path())
            .collect();
        self.playlist_state
            .positions
            .retain(|k, _| keep.contains(k.as_path()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use std::fs;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn app_opens_browser_at_config_dir() {
        let tmp = std::env::temp_dir().join("tuneux_app_init_test");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        fs::File::create(tmp.join("test.mp3")).unwrap();

        let config = Config {
            last_dir: Some(tmp.clone()),
            ..Config::default()
        };
        let app = App::new(&config);
        let expected = tmp.canonicalize().unwrap_or_else(|_| tmp.clone());
        assert_eq!(app.browser.cwd(), expected, "浏览器应定位在配置目录");
        assert_eq!(app.browser.entries().len(), 1, "应看到 test.mp3");

        let _ = fs::remove_dir_all(&tmp);
    }

    /// 模拟主循环轮询：等待异步目录载入结果并应用到浏览器（测试用）。
    /// 用阻塞 recv_timeout 而非 try_recv，保证后台线程已把结果送达（确定性）。
    fn drain_dir_load(app: &mut App) {
        if let Ok((gen, resolved, result)) = app
            .dir_load_rx
            .recv_timeout(std::time::Duration::from_secs(1))
        {
            if gen + 1 == app.dir_load_gen {
                if let Ok(entries) = result {
                    app.browser.apply_loaded(resolved, entries);
                }
            }
        }
    }

    /// 模拟主循环轮询搜索收集结果（测试用，阻塞等待保证确定性）。
    fn drain_search_load(app: &mut App) {
        if let Ok((gen, entries, truncated)) = app
            .search_load_rx
            .recv_timeout(std::time::Duration::from_secs(1))
        {
            if gen + 1 == app.search_load_gen {
                app.browser.apply_search_collected(entries, truncated);
            }
        }
    }

    #[test]
    fn app_key_navigation() {
        let tmp = std::env::temp_dir().join("tuneux_app_nav_test");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("album1")).unwrap();
        fs::create_dir_all(tmp.join("album2")).unwrap();
        fs::File::create(tmp.join("album1/song1.mp3")).unwrap();
        fs::File::create(tmp.join("solo.wav")).unwrap();

        let mut config = Config {
            last_dir: Some(tmp.clone()),
            ..Config::default()
        };
        let mut app = App::new(&config);
        assert!(app.handle_key(key(KeyCode::Char('b')), &mut config));
        assert_eq!(app.focus, playlist::Panel::Browser);
        assert_eq!(app.browser.entries().len(), 3);

        assert!(app.handle_key(key(KeyCode::Down), &mut config));
        assert_eq!(app.browser.selected(), 1);
        assert!(app.handle_key(key(KeyCode::Enter), &mut config));
        drain_dir_load(&mut app);
        assert_eq!(app.browser.entries().len(), 0, "album2 应为空");

        assert!(app.handle_key(key(KeyCode::Backspace), &mut config));
        drain_dir_load(&mut app);
        assert_eq!(app.browser.entries().len(), 3);

        assert!(app.handle_key(key(KeyCode::Home), &mut config));
        assert_eq!(app.browser.selected(), 0);
        assert!(app.handle_key(key(KeyCode::Enter), &mut config));
        drain_dir_load(&mut app);
        assert_eq!(app.browser.entries().len(), 1);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn app_quit_keys() {
        let mut config = Config::default();
        let mut app = App::new(&config);
        assert!(
            !app.handle_key(key(KeyCode::Char('q')), &mut config),
            "q 应请求退出"
        );
        assert!(
            !app.handle_key(
                KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
                &mut config
            ),
            "Ctrl+C 应请求退出"
        );
        assert!(
            app.handle_key(key(KeyCode::Down), &mut config),
            "↓ 不应退出"
        );
    }

    #[test]
    fn theme_key_cycles_and_search_input_remains_literal() {
        let mut config = Config {
            theme: "phosphor".to_string(),
            ..Config::default()
        };
        let mut app = App::new(&config);
        assert!(app.handle_key(key(KeyCode::Char('t')), &mut config));
        assert_eq!(config.theme, "classic", "t 应切换并写回配置");
        assert_eq!(
            crate::tui::palette::pal().chrome,
            crate::tui::palette::select("classic").chrome
        );

        assert!(app.handle_key(
            KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL),
            &mut config
        ));
        assert_eq!(config.theme, "classic", "Ctrl+t 不得切主题");

        app.search_mode = true;
        app.search_target = SearchTarget::Playlist;
        assert!(app.handle_key(key(KeyCode::Char('t')), &mut config));
        assert_eq!(app.search_query, "t", "搜索态应输入字母而非切主题");
        assert_eq!(config.theme, "classic");
        crate::tui::palette::set_theme("phosphor");
    }

    #[test]
    fn custom_keymap_overrides_default() {
        let mut config = Config::default();
        // 把"下一曲"映射到 x 键：按 x 应走 next，而非默认的"清空确认"
        config.keymap.insert("next".to_string(), "x".to_string());
        let mut app = App::new(&config);

        assert!(app.handle_key(key(KeyCode::Char('x')), &mut config));
        assert!(!app.pending_clear, "x 已被映射为 next，不应进入清空确认");
        assert_eq!(app.focus, playlist::Panel::Playlist);
    }

    #[test]
    fn browser_enter_adds_to_playlist() {
        let tmp = std::env::temp_dir().join("tuneux_enter_playlist_test");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        fs::File::create(tmp.join("song1.mp3")).unwrap();
        fs::File::create(tmp.join("song2.mp3")).unwrap();

        let mut config = Config {
            last_dir: Some(tmp.clone()),
            ..Config::default()
        };
        let mut app = App::new(&config);
        assert!(app.handle_key(key(KeyCode::Char('b')), &mut config));
        assert_eq!(app.focus, playlist::Panel::Browser);
        assert!(app.playlist.is_empty(), "初始列表应为空");

        assert!(app.handle_key(key(KeyCode::Enter), &mut config));
        assert_eq!(app.playlist.items().len(), 1, "Enter 后应加入 1 首");
        assert_eq!(app.playlist.current_index(), Some(0));

        assert!(app.handle_key(key(KeyCode::Down), &mut config));
        assert!(app.handle_key(key(KeyCode::Enter), &mut config));
        assert_eq!(app.playlist.items().len(), 2, "应累计 2 首");
        assert_eq!(app.playlist.current_index(), Some(1));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn left_panel_browser_cover_mutually_exclusive() {
        let mut config = Config::default();
        let mut app = App::new(&config);
        assert_eq!(app.left_panel, LeftPanel::Hidden);

        // b 开浏览器
        assert!(app.handle_key(key(KeyCode::Char('b')), &mut config));
        assert_eq!(app.left_panel, LeftPanel::Browser);
        assert_eq!(app.focus, playlist::Panel::Browser);

        // c 开封面：互斥，浏览器被关掉，焦点回到列表
        assert!(app.handle_key(key(KeyCode::Char('c')), &mut config));
        assert_eq!(app.left_panel, LeftPanel::Cover);
        assert_eq!(app.focus, playlist::Panel::Playlist);

        // 再 c 切封面浏览：仍是封面面板，焦点保持在列表
        assert!(app.handle_key(key(KeyCode::Char('c')), &mut config));
        assert_eq!(app.left_panel, LeftPanel::CoverBrowser);
        assert_eq!(app.focus, playlist::Panel::Playlist);

        // 第三次 c 关封面
        assert!(app.handle_key(key(KeyCode::Char('c')), &mut config));
        assert_eq!(app.left_panel, LeftPanel::Hidden);

        // b 再开浏览器，再 b 关闭
        assert!(app.handle_key(key(KeyCode::Char('b')), &mut config));
        assert_eq!(app.left_panel, LeftPanel::Browser);
        assert!(app.handle_key(key(KeyCode::Char('b')), &mut config));
        assert_eq!(app.left_panel, LeftPanel::Hidden);
        assert_eq!(app.focus, playlist::Panel::Playlist);
    }

    #[test]
    fn browser_search_flow() {
        let tmp = std::env::temp_dir().join("tuneux_browser_search_test");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("子目录")).unwrap();
        fs::File::create(tmp.join("稻香.mp3")).unwrap();
        fs::File::create(tmp.join("晴天.mp3")).unwrap();
        fs::File::create(tmp.join("子目录/稻香现场版.mp3")).unwrap();

        let mut config = Config {
            last_dir: Some(tmp.clone()),
            ..Config::default()
        };
        let mut app = App::new(&config);
        // 打开浏览器
        assert!(app.handle_key(key(KeyCode::Char('b')), &mut config));
        assert_eq!(app.focus, playlist::Panel::Browser);

        // / 进入浏览器搜索（目录树收集已异步化：模拟主循环轮询提交结果）
        assert!(app.handle_key(key(KeyCode::Char('/')), &mut config));
        assert!(app.search_mode);
        assert_eq!(app.search_target, SearchTarget::Browser);
        drain_search_load(&mut app);

        // 输入"稻"：递归匹配一级与子目录里的文件
        assert!(app.handle_key(key(KeyCode::Char('稻')), &mut config));
        assert_eq!(app.search_query, "稻");
        assert_eq!(app.browser.entries().len(), 2, "应递归匹配到 2 项");

        // Esc 退出：清空关键字、退出搜索、恢复一级条目
        assert!(app.handle_key(key(KeyCode::Esc), &mut config));
        assert!(!app.search_mode);
        assert!(app.search_query.is_empty());
        assert_eq!(
            app.browser.entries().len(),
            3,
            "退出后应恢复一级条目（1目录+2文件）"
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn browser_search_box_renders_esc_hint() {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;

        let tmp = std::env::temp_dir().join("tuneux_browser_search_render_test");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        fs::File::create(tmp.join("稻香.mp3")).unwrap();

        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        let config = Config {
            last_dir: Some(tmp.clone()),
            ..Config::default()
        };
        let mut app = App::new(&config);
        app.left_panel = LeftPanel::Browser;
        app.search_mode = true;
        app.search_target = SearchTarget::Browser;
        app.search_query = "稻".to_string();

        let rows = app.playlist_rows();
        terminal
            .draw(|frame| {
                crate::tui::render::draw(frame, &mut app, &config, &rows, std::time::Duration::ZERO)
            })
            .unwrap();

        let buffer = terminal.backend().buffer().clone();
        let mut output = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                output.push_str(buffer[(x, y)].symbol());
            }
            output.push('\n');
        }
        let compact: String = output.split_whitespace().collect();
        assert!(compact.contains("Esc退出"), "搜索框应显示 Esc 退出提示");
        assert!(compact.contains("稻"), "搜索框应显示关键字");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn about_key_toggles_and_any_key_closes() {
        let mut config = Config::default();
        let mut app = App::new(&config);
        assert!(!app.about_visible);

        // ? 打开
        assert!(app.handle_key(key(KeyCode::Char('?')), &mut config));
        assert!(app.about_visible);

        // 任意键关闭（被吃掉，不触发其它操作）
        assert!(app.handle_key(key(KeyCode::Down), &mut config));
        assert!(!app.about_visible);

        // q 在关于打开时应只关弹窗，不退出
        assert!(app.handle_key(key(KeyCode::Char('?')), &mut config));
        assert!(app.about_visible);
        assert!(
            app.handle_key(key(KeyCode::Char('q')), &mut config),
            "关于打开时 q 只关闭弹窗，不应退出"
        );
        assert!(!app.about_visible);
    }

    #[test]
    fn about_popup_renders_info() {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;

        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        let config = Config::default();
        let mut app = App::new(&config);
        app.about_visible = true;

        let rows = app.playlist_rows();
        terminal
            .draw(|frame| {
                crate::tui::render::draw(frame, &mut app, &config, &rows, std::time::Duration::ZERO)
            })
            .unwrap();

        let buffer = terminal.backend().buffer().clone();
        let mut output = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                output.push_str(buffer[(x, y)].symbol());
            }
            output.push('\n');
        }
        let compact: String = output.split_whitespace().collect();
        assert!(compact.contains("关于"), "应包含关于弹窗标题");
        assert!(compact.contains("tuneux"), "应包含程序名");
        assert!(compact.contains("基于命令行"), "应包含简介");
        assert!(compact.contains("MP3"), "应包含格式");

        assert!(compact.contains("纯离线"), "应包含特性");
        assert!(compact.contains("木兰宽松"), "应包含开源声明");
        assert!(compact.contains("symphonia"), "应包含第三方库");

        assert!(compact.contains("wasmi"), "应包含插件运行时");
        assert!(compact.contains("不羁的青春"), "应包含版权所有人");
        assert!(compact.contains("FreeYouth"), "应包含版权英文名");
        assert!(compact.contains("按任意键关闭"), "应包含关闭提示");
    }

    #[test]
    fn cover_panel_renders_title_without_cover() {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;

        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        let config = Config::default();
        let mut app = App::new(&config);
        app.left_panel = LeftPanel::Cover;

        let rows = app.playlist_rows();
        terminal
            .draw(|frame| {
                crate::tui::render::draw(frame, &mut app, &config, &rows, std::time::Duration::ZERO)
            })
            .unwrap();

        let buffer = terminal.backend().buffer().clone();
        let mut output = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                output.push_str(buffer[(x, y)].symbol());
            }
            output.push('\n');
        }
        let compact: String = output.split_whitespace().collect();
        assert!(compact.contains("专辑封面"), "应包含封面面板标题");
        assert!(compact.contains("无封面"), "无封面时应显示提示");
    }

    // —— 音频引擎测试 ——
    #[test]
    #[ignore = "需要 test_tone.wav 测试夹具；运行：cargo test -- --ignored"]
    fn decoder_opens_and_decodes_wav() {
        // 夹具位于工作区外层 测试音频/（仓库外、物理隔离）；按
        // CARGO_MANIFEST_DIR 定位，与测试运行 cwd 无关。
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../测试音频/test_tone.wav");
        let path = fixture.as_path();
        assert!(path.exists(), "测试夹具 test_tone.wav 缺失");
        let mut dec = audio::test_helpers::open_backend(path).expect("打开失败");
        let p = dec.params();
        assert_eq!(p.sample_rate, Some(44100));
        assert_eq!(p.channels, Some(2));
        assert_eq!(p.bits_per_sample, Some(16));
        let samples = dec.decode_next().expect("解码不应失败");
        assert!(samples.is_some());
        let samples = samples.unwrap();
        assert!(!samples.is_empty());
        assert_eq!(samples.len() % 2, 0, "立体声样本数应为偶数");
    }

    #[test]
    #[ignore = "需要 test_tone.wav 和音频设备；运行：cargo test -- --ignored"]
    fn engine_plays_until_eof() {
        // 夹具位于工作区外层 测试音频/（仓库外、物理隔离）；按
        // CARGO_MANIFEST_DIR 定位，与测试运行 cwd 无关。
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../测试音频/test_tone.wav");
        let path = fixture.as_path();
        assert!(path.exists(), "测试夹具 test_tone.wav 缺失");
        let engine = audio::Engine::new(0.3).expect("音频设备初始化失败");
        engine.send(audio::AudioCmd::Play(path.to_path_buf()));
        let start = std::time::Instant::now();
        let mut got_eof = false;
        while start.elapsed() < std::time::Duration::from_secs(4) {
            std::thread::sleep(std::time::Duration::from_millis(100));
            if engine.poll_finished().is_some() {
                got_eof = true;
                break;
            }
        }
        assert!(got_eof, "应在 4 秒内收到 EOF 事件");
    }

    #[test]
    fn engine_volume_control() {
        let engine = match audio::Engine::new(0.5) {
            Ok(e) => e,
            Err(_) => {
                eprintln!("跳过：无音频设备");
                return;
            }
        };
        assert!((engine.volume() - 0.5).abs() < 0.01, "初始音量 0.5");
        engine.send(audio::AudioCmd::SetVolume(0.8));
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!((engine.volume() - 0.8).abs() < 0.01, "音量应更新为 0.8");
    }

    #[test]
    #[ignore = "需要 test_tone.wav 测试夹具；运行：cargo test -- --ignored"]
    fn metadata_extracts_from_real_wav() {
        // 夹具位于工作区外层 测试音频/（仓库外、物理隔离）；按
        // CARGO_MANIFEST_DIR 定位，与测试运行 cwd 无关。
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../测试音频/test_tone.wav");
        let path = fixture.as_path();
        assert!(path.exists(), "测试夹具 test_tone.wav 缺失");
        let md = metadata::TrackMetadata::from_file(path);
        assert_eq!(md.sample_rate, Some(44100));
        assert_eq!(md.channels, Some(2));
        assert_eq!(md.bits_per_sample, Some(16));
        assert!(md.codec.is_some());
        let dur = md.duration.expect("应有时长");
        assert!(dur > 1.5 && dur < 2.5, "时长应在 2 秒左右，实际：{dur}");
        let br_kbps = md.bitrate.expect("应有码率") / 1000;
        assert!(br_kbps > 1300 && br_kbps < 1500, "码率应在 1411 kbps 附近");
        assert_eq!(md.title.as_deref(), Some("test_tone"));
        assert!(md.artist.is_none());
        assert!(md.album.is_none());
        assert_eq!(md.sample_rate_label(), "44.1 kHz");
        assert_eq!(md.channels_label(), "立体声");
        assert_eq!(md.bits_label(), "16 bit");
        let summary = md.tech_summary();
        assert!(summary.contains("44.1 kHz"));
        assert!(summary.contains("立体声"));
    }

    #[test]
    #[ignore = "需要 test_tone.wav；运行：cargo test tui_snapshot -- --ignored --nocapture"]
    fn tui_snapshot() {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;

        let backend = TestBackend::new(120, 30);
        let mut terminal = Terminal::new(backend).unwrap();

        let path = std::path::Path::new("测试音频/test_tone.wav");
        if !path.exists() {
            eprintln!("跳过：test_tone.wav 缺失");
            return;
        }
        let mut config = Config::default();
        if let Some(parent) = path.parent() {
            config.last_dir = Some(parent.to_path_buf());
        }
        let mut app = App::new(&config);
        app.left_panel = LeftPanel::Browser;

        app.playlist.add(playlist::PlaylistItem {
            path: PathBuf::from("/music/Bob Dylan/01 - Blowin' in the Wind.mp3"),
            album: Some("Bob Dylan 经典".to_string()),
            track_number: Some(1),
            cue: None,
        });
        app.playlist.add(playlist::PlaylistItem {
            path: PathBuf::from("/music/周杰伦/01 - 稻香.mp3"),
            album: Some("魔杰座".to_string()),
            track_number: Some(1),
            cue: None,
        });
        app.playlist.add(playlist::PlaylistItem {
            path: PathBuf::from("/music/周杰伦/02 - 给我一首歌的时间.mp3"),
            album: Some("魔杰座".to_string()),
            track_number: Some(2),
            cue: None,
        });
        app.playlist.jump_to(1);
        app.playlist.set_selected(1);
        app.metadata_cache.insert(
            PathBuf::from("/music/周杰伦/01 - 稻香.mp3"),
            metadata::TrackMetadata {
                title: Some("稻香".to_string()),
                artist: Some("周杰伦".to_string()),
                genre: None,
                album: Some("魔杰座".to_string()),
                track_number: Some(1),
                codec: Some("Mp3".to_string()),
                sample_rate: Some(44100),
                bits_per_sample: Some(16),
                channels: Some(2),
                duration: Some(223.0),
                bitrate: Some(320_000),
                cover: None,
                lyrics: None,
                ..Default::default()
            },
        );
        app.current_metadata = app
            .metadata_cache
            .get(&PathBuf::from("/music/周杰伦/01 - 稻香.mp3"))
            .cloned();

        config.repeat = config::RepeatMode::List;
        config.shuffle = true;
        app.playlist.set_shuffle(true);

        if let Some(engine) = &app.engine {
            engine.set_level_lr_for_test(0.65, 0.30);
            let l_spec = [
                0.9, 0.85, 0.8, 0.7, 0.6, 0.5, 0.55, 0.5, 0.4, 0.3, 0.25, 0.2, 0.15, 0.1, 0.05,
                0.05,
            ];
            let r_spec = [
                0.85, 0.8, 0.75, 0.65, 0.55, 0.5, 0.5, 0.45, 0.35, 0.3, 0.25, 0.2, 0.15, 0.1, 0.05,
                0.05,
            ];
            engine.set_spectrum_lr_for_test(&l_spec, &r_spec);
        }

        app.search_mode = true;
        app.search_query = "稻".to_string();
        app.jump_selected_to_filter_first();
        app.last_error = Some("打开失败 [broken.mp3]：unsupported format".to_string());
        app.last_error_at = Some(std::time::Instant::now());

        let rows = app.playlist_rows();
        terminal
            .draw(|frame| {
                crate::tui::render::draw(frame, &mut app, &config, &rows, std::time::Duration::ZERO)
            })
            .unwrap();

        let buffer = terminal.backend().buffer().clone();
        let mut output = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                output.push_str(buffer[(x, y)].symbol());
            }
            output.push('\n');
        }
        println!("\n========== TUI 渲染快照 (120×30) ==========\n");
        println!("{output}");
        println!("==========================================\n");
        let compact: String = output.split_whitespace().collect();
        assert!(compact.contains("文件浏览器"), "应包含浏览器标题");
        assert!(compact.contains("播放列表"), "应包含播放列表标题");
        assert!(compact.contains("当前曲目"), "应包含当前曲目面板");
        assert!(compact.contains("电平"), "应包含电平面板");
        assert!(compact.contains("状态"), "应包含状态面板");
        assert!(compact.contains("帮助"), "应包含帮助面板");
        assert!(compact.contains("稻香"), "应包含当前曲目标题");
        assert!(compact.contains("周杰伦"), "应包含当前曲目歌手");
        assert!(
            compact.contains("▶") || compact.contains("‖"),
            "应包含当前播放指示符"
        );
        assert!(compact.contains("魔杰座"), "应包含当前曲目专辑");
    }

    #[test]
    #[ignore = "需要 test_tone.wav；运行：cargo test tui_compact_snapshot -- --ignored --nocapture"]
    fn tui_compact_snapshot() {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;

        let backend = TestBackend::new(120, 30);
        let mut terminal = Terminal::new(backend).unwrap();

        let path = std::path::Path::new("测试音频/test_tone.wav");
        if !path.exists() {
            eprintln!("跳过：test_tone.wav 缺失");
            return;
        }
        let mut config = Config::default();
        if let Some(parent) = path.parent() {
            config.last_dir = Some(parent.to_path_buf());
        }
        let mut app = App::new(&config);

        app.playlist.add(playlist::PlaylistItem {
            path: PathBuf::from("/music/Bob Dylan/01 - Blowin' in the Wind.mp3"),
            album: Some("Bob Dylan 经典".to_string()),
            track_number: Some(1),
            cue: None,
        });
        app.playlist.add(playlist::PlaylistItem {
            path: PathBuf::from("/music/周杰伦/01 - 稻香.mp3"),
            album: Some("魔杰座".to_string()),
            track_number: Some(1),
            cue: None,
        });
        app.playlist.add(playlist::PlaylistItem {
            path: PathBuf::from("/music/周杰伦/02 - 给我一首歌的时间.mp3"),
            album: Some("魔杰座".to_string()),
            track_number: Some(2),
            cue: None,
        });
        app.playlist.jump_to(1);
        app.playlist.set_selected(1);
        app.metadata_cache.insert(
            PathBuf::from("/music/周杰伦/01 - 稻香.mp3"),
            metadata::TrackMetadata {
                title: Some("稻香".to_string()),
                artist: Some("周杰伦".to_string()),
                genre: None,
                album: Some("魔杰座".to_string()),
                track_number: Some(1),
                codec: Some("Mp3".to_string()),
                sample_rate: Some(44100),
                bits_per_sample: Some(16),
                channels: Some(2),
                duration: Some(223.0),
                bitrate: Some(320_000),
                cover: None,
                lyrics: None,
                ..Default::default()
            },
        );
        app.current_metadata = app
            .metadata_cache
            .get(&PathBuf::from("/music/周杰伦/01 - 稻香.mp3"))
            .cloned();

        config.repeat = config::RepeatMode::List;
        config.shuffle = true;
        app.playlist.set_shuffle(true);
        app.left_panel = LeftPanel::Hidden;

        let rows = app.playlist_rows();
        terminal
            .draw(|frame| {
                crate::tui::render::draw(frame, &mut app, &config, &rows, std::time::Duration::ZERO)
            })
            .unwrap();

        let buffer = terminal.backend().buffer().clone();
        let mut output = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                output.push_str(buffer[(x, y)].symbol());
            }
            output.push('\n');
        }
        println!("\n========== 紧凑布局 TUI 快照 (120×30) ==========\n");
        println!("{output}");
        println!("==============================================\n");

        let compact: String = output.split_whitespace().collect();
        assert!(compact.contains("当前曲目"), "应包含'当前曲目'面板");
        assert!(compact.contains("电平"), "应包含'电平'面板");
        assert!(compact.contains("播放列表"), "应包含'播放列表'面板");
        assert!(compact.contains("状态"), "应包含'状态'面板");
        assert!(compact.contains("帮助"), "应包含'帮助'面板");
        assert!(
            !compact.contains("文件浏览器"),
            "默认布局不应有'文件浏览器'面板"
        );
    }

    #[test]
    #[ignore = "需要 测试音频/sample_voice.mp3；运行：cargo test -- --ignored"]
    fn decoder_opens_and_decodes_mp3() {
        let path = std::path::Path::new("测试音频/sample_voice.mp3");
        if !path.exists() {
            eprintln!("跳过：测试 MP3 缺失");
            return;
        }
        let mut dec = audio::test_helpers::open_backend(path).expect("打开 MP3 失败");
        let p = dec.params();
        assert_eq!(p.sample_rate, Some(44100));
        assert_eq!(p.channels, Some(2));
        assert!(p.bits_per_sample.is_none(), "MP3 无原始位深");
        for i in 0..10 {
            match dec.decode_next() {
                Ok(Some(samples)) => {
                    assert!(!samples.is_empty(), "第 {i} 个 packet 不应为空");
                    let max_abs = samples.iter().fold(0.0f32, |a, &s| a.max(s.abs()));
                    assert!(max_abs > 0.0, "第 {i} 个 packet 应有非零音频");
                    for s in &samples {
                        assert!(*s >= -1.0 && *s <= 1.0, "样本 {s} 超出 [-1, 1]");
                    }
                }
                Ok(None) => panic!("不应在第 {i} 个 packet 就 EOF"),
                Err(e) => panic!("解码失败：{e:?}"),
            }
        }
    }

    #[test]
    #[ignore = "需要测试 MP3 + 音频设备；运行：cargo test -- --ignored"]
    fn engine_plays_mp3_until_eof() {
        let path = std::path::Path::new("测试音频/sample_voice.mp3");
        if !path.exists() {
            eprintln!("跳过：测试 MP3 缺失");
            return;
        }
        let engine = match audio::Engine::new(0.3) {
            Ok(e) => e,
            Err(_) => {
                eprintln!("跳过：无音频设备");
                return;
            }
        };
        engine.send(audio::AudioCmd::Play(path.to_path_buf()));
        let start = std::time::Instant::now();
        let mut got_eof = false;
        while start.elapsed() < std::time::Duration::from_secs(35) {
            std::thread::sleep(std::time::Duration::from_millis(100));
            if engine.poll_finished().is_some() {
                got_eof = true;
                break;
            }
        }
        assert!(got_eof, "35 秒内应收到 EOF 事件");
    }

    /// 验证频谱面板在 Full 模式下能渲染（非空 buffer、面板标题存在、
    /// 降采样不崩溃）。N_BANDS=256 在 120 列终端会触发 max-pooling
    /// 降采样——这条路径需要单独覆盖。
    #[test]
    fn spectrum_full_renders_with_subsampling() {
        use crate::config::SpectrumMode;
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;

        let backend = TestBackend::new(120, 30);
        let mut terminal = Terminal::new(backend).unwrap();

        let mut config = Config::default();
        let mut app = App::new(&config);
        // 无音频设备的 CI 环境跳过：set_spectrum_lr_for_test 需要 engine
        if app.engine.is_none() {
            eprintln!("[跳过] 无音频设备，频谱渲染测试需要 engine 可用");
            return;
        }
        // 注入全频段非零数据：低频满量程，高频衰减到 0.3（模拟真实
        // 音乐能量分布）——这样降采样后各显示列都有非零值，能验证
        // 频谱柱实际被画出来。
        let mut l_spec = [0.0f32; audio::spectrum::N_BANDS];
        let mut r_spec = [0.0f32; audio::spectrum::N_BANDS];
        for i in 0..audio::spectrum::N_BANDS {
            let frac = i as f32 / audio::spectrum::N_BANDS as f32;
            let v = (1.0 - frac * 0.7).clamp(0.0, 1.0);
            l_spec[i] = v;
            r_spec[i] = v * 0.85;
        }
        app.engine
            .as_ref()
            .unwrap()
            .set_spectrum_lr_for_test(&l_spec, &r_spec);
        app.spectrum_mode = SpectrumMode::Full;
        // 给音量设个有意义的值，避免状态条出现奇怪的"未定义"显示
        config.volume = 0.5;

        let rows = app.playlist_rows();
        terminal
            .draw(|frame| {
                crate::tui::render::draw(frame, &mut app, &config, &rows, std::time::Duration::ZERO)
            })
            .unwrap();

        let buffer = terminal.backend().buffer().clone();
        let mut output = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                output.push_str(buffer[(x, y)].symbol());
            }
            output.push('\n');
        }
        println!("\n========== 频谱面板快照 (120×30) ==========\n{output}\n============================================\n");
        // 用去空白后检查，避免依赖中文字符间空格数量（脆弱的渲染细节）
        let compact: String = output.split_whitespace().collect();
        assert!(compact.contains("频谱"), "应包含频谱面板标题");
        // 检查频谱区域有非空格字符（说明 max-pooling 后确实画了条）
        // Full 模式下频谱占主区大部，行 7 是顶边框、20 是基线（`─`），
        // 8..20 是频谱柱区。直接数非空格字符——避免硬编码 37 个 POOL 字符
        // （POOL 改了就破测试，没意义）。
        let mut bars_drawn = 0;
        for y in 8..20 {
            for x in 0..buffer.area.width {
                let ch = buffer[(x, y)].symbol();
                if !ch.is_empty() && ch != " " {
                    bars_drawn += 1;
                }
            }
        }
        assert!(
            bars_drawn > 50,
            "Full 模式下频谱应画出大量柱图，实际只画了 {bars_drawn} 格"
        );
    }

    /// 旧配置迁移：shuffle_mode 为空串（旧版缺字段默认）或字面 "off"、
    /// 且旧布尔 shuffle=true 时迁移为曲目随机；旧布尔 false 时不迁移。
    #[test]
    fn shuffle_migration_from_legacy_bool() {
        let config = Config {
            shuffle_mode: String::new(),
            shuffle: true,
            ..Config::default()
        };
        let app = App::new(&config);
        assert_eq!(
            app.playlist.shuffle_mode(),
            tuneux_mediax::ShuffleMode::Tracks,
            "空串 + 旧布尔 true 应迁移为曲目随机"
        );

        let config = Config {
            shuffle_mode: "off".to_string(),
            shuffle: true,
            ..Config::default()
        };
        let app = App::new(&config);
        assert_eq!(
            app.playlist.shuffle_mode(),
            tuneux_mediax::ShuffleMode::Tracks,
            "字面 off + 旧布尔 true 应迁移为曲目随机"
        );

        let config = Config {
            shuffle_mode: "off".to_string(),
            shuffle: false,
            ..Config::default()
        };
        let app = App::new(&config);
        assert_eq!(
            app.playlist.shuffle_mode(),
            tuneux_mediax::ShuffleMode::Off,
            "旧布尔 false 时不迁移"
        );
    }

    /// Gapless 无缝切曲后频谱峰值白帽清零：上一曲高峰不得压在新曲前奏上
    ///（与 play_and_update_current 同口径）。
    #[test]
    fn gapless_advance_resets_spectrum_peaks() {
        let mut config = Config::default();
        config.repeat = config::RepeatMode::Off;
        let mut app = App::new(&config);
        app.playlist.add(playlist::PlaylistItem {
            path: PathBuf::from("/a.mp3"),
            album: None,
            track_number: None,
            cue: None,
        });
        app.playlist.add(playlist::PlaylistItem {
            path: PathBuf::from("/b.mp3"),
            album: None,
            track_number: None,
            cue: None,
        });
        app.playlist.jump_to(0);
        app.current_path = Some(PathBuf::from("/a.mp3"));
        // 注入非零峰值，模拟上一曲残留白帽
        let bands = [0.8f32; audio::spectrum::N_BANDS];
        app.spectrum_peaks
            .borrow_mut()
            .update(&bands, std::time::Duration::ZERO);
        assert!(app.spectrum_peaks.borrow().peaks().iter().any(|&v| v > 0.0));

        app.advance_ui_on_gapless(&config);
        assert_eq!(
            app.playlist.current_index(),
            Some(1),
            "gapless 后应切到第二首"
        );
        assert!(
            app.spectrum_peaks
                .borrow()
                .peaks()
                .iter()
                .all(|&v| v == 0.0),
            "gapless 切曲后峰值白帽应清零"
        );
    }

    /// a 键只在浏览器面板可见时生效：隐藏态按 a 不得把不可见浏览器的
    /// 选中条目加入列表（与 Tab 焦点不变式同口径）。
    #[test]
    fn a_key_requires_visible_browser() {
        let tmp = std::env::temp_dir().join("tuneux_a_key_guard_test");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        fs::File::create(tmp.join("song.mp3")).unwrap();

        let mut config = Config {
            last_dir: Some(tmp.clone()),
            dedup_on_add: false,
            ..Config::default()
        };
        let mut app = App::new(&config);
        // 打开浏览器后 a：正常加入
        assert!(app.handle_key(key(KeyCode::Char('b')), &mut config));
        assert!(app.handle_key(key(KeyCode::Char('a')), &mut config));
        assert_eq!(app.playlist.len(), 1, "浏览器可见时 a 应加入选中条目");
        // 关闭浏览器后 a：不响应（不可见面板条目不得入列表）
        assert!(app.handle_key(key(KeyCode::Char('b')), &mut config));
        assert_eq!(app.left_panel, LeftPanel::Hidden);
        assert!(app.handle_key(key(KeyCode::Char('a')), &mut config));
        assert_eq!(app.playlist.len(), 1, "浏览器隐藏时 a 不应加入");

        let _ = fs::remove_dir_all(&tmp);
    }

    /// a 键加 .cue 文件：空列表时展开分轨并自动首播
    ///（与文件分支/目录分支/浏览器 Enter 三处口径一致）。
    #[test]
    fn a_key_on_cue_file_autoplays_when_empty() {
        let tmp = std::env::temp_dir().join("tuneux_a_key_cue_test");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        fs::File::create(tmp.join("song.mp3")).unwrap();
        fs::write(
            tmp.join("album.cue"),
            "FILE \"song.mp3\" MP3\n  TRACK 01 AUDIO\n    INDEX 01 00:00:00\n",
        )
        .unwrap();

        let mut config = Config {
            last_dir: Some(tmp.clone()),
            ..Config::default()
        };
        let mut app = App::new(&config);
        assert!(app.playlist.is_empty());
        // 浏览器打开后 a：.cue 展开分轨并自动首播
        assert!(app.handle_key(key(KeyCode::Char('b')), &mut config));
        assert!(app.handle_key(key(KeyCode::Char('a')), &mut config));
        assert_eq!(app.playlist.len(), 1, ".cue 应展开出 1 条分轨");
        assert_eq!(
            app.playlist.current_index(),
            Some(0),
            "空列表应自动首播第一轨"
        );
        assert_eq!(app.playlist.selected_track(), Some(0));

        let _ = fs::remove_dir_all(&tmp);
    }

    /// 封面浏览态按 / 不进入搜索：/ 在封面浏览态被吃掉（封面浏览无搜索），
    /// 关闭封面后 / 正常进入播放列表搜索。
    #[test]
    fn slash_ignored_in_cover_browser() {
        let mut config = Config::default();
        let mut app = App::new(&config);
        app.playlist.add(playlist::PlaylistItem {
            path: PathBuf::from("/music/a.mp3"),
            album: Some("A".to_string()),
            track_number: Some(1),
            cue: None,
        });
        // c 两次进入封面浏览
        assert!(app.handle_key(key(KeyCode::Char('c')), &mut config));
        assert!(app.handle_key(key(KeyCode::Char('c')), &mut config));
        assert_eq!(app.left_panel, LeftPanel::CoverBrowser);
        assert!(app.handle_key(key(KeyCode::Char('/')), &mut config));
        assert!(!app.search_mode, "封面浏览态 / 不应进入搜索");
        // 关闭封面后对照：/ 正常进入搜索
        assert!(app.handle_key(key(KeyCode::Char('c')), &mut config));
        assert_eq!(app.left_panel, LeftPanel::Hidden);
        assert!(app.handle_key(key(KeyCode::Char('/')), &mut config));
        assert!(app.search_mode, "封面关闭后 / 应正常进入搜索");
    }

    /// 封面墙网格导航：放大到 30 列后每行可并排多张，左右键必须能换格。
    #[test]
    fn cover_browser_grid_navigation_moves_within_rows() {
        let mut config = Config::default();
        let mut app = App::new(&config);
        // 7 张专辑：按 3 列排布 = 3 行（末行 1 张）。
        for i in 0..7usize {
            app.playlist.add(playlist::PlaylistItem {
                path: PathBuf::from(format!("/music/a{i}/01.mp3")),
                album: Some(format!("A{i}")),
                track_number: None,
                cue: None,
            });
        }
        let _ = app.handle_key(key(KeyCode::Char('c')), &mut config);
        let _ = app.handle_key(key(KeyCode::Char('c')), &mut config);
        assert_eq!(app.left_panel, LeftPanel::CoverBrowser);
        // 渲染侧写入的网格尺寸（测试替身）：3 列、可视 9 格（3 行）。
        app.cover_browser_cols = 3;
        app.cover_browser_visible = 9;

        // 行内右移：0 → 1 → 2，到行尾不再动（不换行到下一行）。
        assert!(app.handle_key(key(KeyCode::Right), &mut config));
        assert_eq!(app.cover_browser_sel, 1);
        assert!(app.handle_key(key(KeyCode::Right), &mut config));
        assert_eq!(app.cover_browser_sel, 2);
        assert!(app.handle_key(key(KeyCode::Right), &mut config));
        assert_eq!(app.cover_browser_sel, 2, "行尾右移不应换行");

        // 行首左移不动。
        assert!(app.handle_key(key(KeyCode::Left), &mut config));
        assert_eq!(app.cover_browser_sel, 1);
        assert!(app.handle_key(key(KeyCode::Left), &mut config));
        assert_eq!(app.cover_browser_sel, 0);
        assert!(app.handle_key(key(KeyCode::Left), &mut config));
        assert_eq!(app.cover_browser_sel, 0, "行首左移不应换行");

        // 上下按行移动：0 → 3；行内右移 3 → 4；下移到 7 超出 7 张 → 钳到末位 6。
        assert!(app.handle_key(key(KeyCode::Down), &mut config));
        assert_eq!(app.cover_browser_sel, 3);
        assert!(app.handle_key(key(KeyCode::Right), &mut config));
        assert_eq!(app.cover_browser_sel, 4);
        assert!(app.handle_key(key(KeyCode::Down), &mut config));
        assert_eq!(app.cover_browser_sel, 6, "下行超出末位应钳到最后一张");
        // 末位（行尾）右移不动。
        assert!(app.handle_key(key(KeyCode::Right), &mut config));
        assert_eq!(app.cover_browser_sel, 6);

        // 翻页按行：可见 3 行，共 3 行 → 末行起始 scroll=2，选中落在页首 6。
        assert!(app.handle_key(key(KeyCode::PageDown), &mut config));
        assert_eq!(app.cover_browser_scroll, 2);
        assert_eq!(app.cover_browser_sel, 6);
        assert!(app.handle_key(key(KeyCode::PageUp), &mut config));
        assert_eq!(app.cover_browser_scroll, 0);
        assert_eq!(app.cover_browser_sel, 0);
    }

    /// 封面墙按行滚动：选中往下走两行（超出可视 2 行）时 scroll 跟上，
    /// 而不是按「格」滚动导致第二屏错位半行。
    #[test]
    fn cover_browser_scroll_follows_selected_row() {
        let mut config = Config::default();
        let mut app = App::new(&config);
        // 12 张专辑，3 列 → 4 行；可视 6 格 = 2 行。
        for i in 0..12usize {
            app.playlist.add(playlist::PlaylistItem {
                path: PathBuf::from(format!("/music/b{i}/01.mp3")),
                album: Some(format!("B{i}")),
                track_number: None,
                cue: None,
            });
        }
        let _ = app.handle_key(key(KeyCode::Char('c')), &mut config);
        let _ = app.handle_key(key(KeyCode::Char('c')), &mut config);
        app.cover_browser_cols = 3;
        app.cover_browser_visible = 6;
        assert_eq!(app.cover_browser_scroll, 0);

        // 选中走到第 2 行（sel=3）仍在窗内（0..2 行），scroll 不动。
        assert!(app.handle_key(key(KeyCode::Down), &mut config));
        assert_eq!(app.cover_browser_sel, 3);
        assert_eq!(app.cover_browser_scroll, 0);

        // 选中走到第 3 行（sel=6）越出 2 行窗口 → scroll=1。
        assert!(app.handle_key(key(KeyCode::Down), &mut config));
        assert_eq!(app.cover_browser_sel, 6);
        assert_eq!(app.cover_browser_scroll, 1);

        // 再回到第一行 → scroll 跟回 0。
        assert!(app.handle_key(key(KeyCode::Up), &mut config));
        assert!(app.handle_key(key(KeyCode::Up), &mut config));
        assert_eq!(app.cover_browser_sel, 0);
        assert_eq!(app.cover_browser_scroll, 0);
    }

    /// 启动恢复保留文件暂不存在的条目（外接盘未挂载 / 文件被移走），
    /// 只剔除不能成为条目的路径；清理由 Ctrl+Y 显式做。
    #[test]
    fn restore_keeps_missing_items_and_drops_non_audio() {
        let item = |path: &str| playlist::PlaylistItem {
            path: PathBuf::from(path),
            album: None,
            track_number: None,
            cue: None,
        };
        let kept = items_to_restore(&[
            item("/not-mounted/album/01.flac"),
            item("/not-mounted/album/cover.jpg"),
            item("/not-mounted/album/notes.nfo"),
            item("/not-mounted/list.m3u"),
        ]);
        assert_eq!(
            kept.iter().map(|it| it.path.clone()).collect::<Vec<_>>(),
            vec![PathBuf::from("/not-mounted/album/01.flac")],
            "失效的音频条目保留；封面图、nfo、m3u 剔除"
        );
    }

    /// Ctrl+Y：检查并移除失效路径——文件不存在的条目被移除、存在的保留；
    /// 走的是键位分发（基础版没有菜单，这是唯一入口）；没有失效路径时不动列表。
    #[test]
    fn ctrl_y_removes_missing_paths() {
        let tmp = std::env::temp_dir().join("tuneux_remove_missing_test");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let alive = tmp.join("alive.mp3");
        fs::File::create(&alive).unwrap();
        let item = |path: PathBuf| playlist::PlaylistItem {
            path,
            album: None,
            track_number: None,
            cue: None,
        };
        let mut config = Config::default();
        let mut app = App::new(&config);
        app.playlist.add(item(tmp.join("gone.mp3")));
        app.playlist.add(item(alive.clone()));
        let ctrl_y = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL);
        assert!(app.handle_key(ctrl_y, &mut config));
        assert_eq!(app.playlist.len(), 1);
        assert_eq!(app.playlist.items()[0].path, alive, "只留下文件存在的条目");
        assert!(app.handle_key(ctrl_y, &mut config));
        assert_eq!(app.playlist.len(), 1, "没有失效路径时不动列表");
        let _ = fs::remove_dir_all(&tmp);
    }

    /// 恢复期回填路径清单：失效路径跳过、同文件多条目（CUE 分轨/重复）
    /// 只回填一次。
    #[test]
    fn restore_backfill_paths_dedups_and_skips_missing() {
        let tmp = std::env::temp_dir().join("tuneux_restore_backfill_test");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let alive = tmp.join("alive.mp3");
        fs::File::create(&alive).unwrap();
        let gone = tmp.join("gone.mp3");
        let items = vec![
            playlist::PlaylistItem {
                path: alive.clone(),
                album: None,
                track_number: None,
                cue: None,
            },
            playlist::PlaylistItem {
                path: alive.clone(),
                album: None,
                track_number: None,
                cue: Some(playlist::CueRef {
                    index: 1,
                    title: "分轨一".to_string(),
                    performer: None,
                    start_ms: 0,
                    end_ms: None,
                }),
            },
            playlist::PlaylistItem {
                path: gone.clone(),
                album: None,
                track_number: None,
                cue: None,
            },
        ];
        let paths = restore_backfill_paths(&items);
        assert_eq!(paths, vec![alive.clone()], "失效路径应跳过、同路径应去重");
        let _ = fs::remove_dir_all(&tmp);
    }

    /// 恢复期元数据排空：有界合入、只补缺失项、不覆盖热路径已提取的缓存。
    #[test]
    fn restore_metadata_drain_fills_cache_without_overwrite() {
        let config = Config::default();
        let mut app = App::new(&config);
        // 换用独立通道模拟回填线程（App::new 起的线程清单为空，立即退出）。
        let (tx, rx) = crossbeam_channel::unbounded();
        app.restore_meta_rx = rx;
        let path = PathBuf::from("/music/x.mp3");
        let incoming = metadata::TrackMetadata {
            title: Some("回填标题".to_string()),
            ..Default::default()
        };
        tx.send((path.clone(), incoming)).unwrap();
        // 已有缓存项：回填不得覆盖
        let existing = metadata::TrackMetadata {
            title: Some("已有标题".to_string()),
            ..Default::default()
        };
        app.metadata_cache.insert(path.clone(), existing);
        let drained = app.drain_restore_metadata(64);
        assert_eq!(drained, 1, "应合入 1 条回填");
        assert_eq!(
            app.metadata_cache.get(&path).unwrap().title.as_deref(),
            Some("已有标题"),
            "已缓存项不得被回填覆盖"
        );
        // 断开通道：排空安静返回 0
        drop(tx);
        assert_eq!(app.drain_restore_metadata(64), 0, "通道断开后排空返回 0");
    }

    #[test]
    fn browser_m3u_add_enter_and_export_cover_media_files() {
        let tmp = std::env::temp_dir().join(format!("tuneux_m3u_browser_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        fs::write(tmp.join("song.mp3"), b"song").unwrap();
        fs::write(tmp.join("movie.mkv"), b"video").unwrap();
        fs::write(
            tmp.join("list.m3u"),
            b"#EXTM3U\nsong.mp3\nmovie.mkv\nmissing.mp3\nnested.m3u8\n",
        )
        .unwrap();
        let mut config = Config {
            last_dir: Some(tmp.clone()),
            dedup_on_add: true,
            ..Config::default()
        };
        let mut app = App::new(&config);
        app.clear_playlist();
        let index = app
            .browser
            .entries()
            .iter()
            .position(|entry| entry.name() == "list.m3u")
            .expect("M3U 应出现在浏览器");
        app.browser.select(index);
        app.add_current_browser_to_playlist(&mut config);
        assert_eq!(app.playlist.len(), 2, "a 应导入音频和视频两条路径");
        app.add_current_browser_to_playlist(&mut config);
        assert_eq!(app.playlist.len(), 2, "追加导入应按轨去重");

        app.save_playlist_m3u();
        let exported =
            tuneux_mediax::m3u::read_paths(&tmp.join("playlist.m3u")).expect("导出文件应可回读");
        assert_eq!(exported.len(), 2);

        app.playlist.add(playlist::PlaylistItem {
            path: tmp.join("old.mp3"),
            album: None,
            track_number: None,
            cue: None,
        });
        app.browser.select(index);
        app.handle_browser_enter(&mut config);
        assert_eq!(app.playlist.len(), 2, "Enter 应替换为 M3U 内容");
        assert!(app
            .playlist
            .items()
            .iter()
            .all(|item| item.path != tmp.join("old.mp3")));
        let _ = fs::remove_dir_all(&tmp);
    }

    /// 载入失败或解析为空时不得清空原列表。
    #[test]
    fn replace_playlist_m3u_failure_keeps_existing_playlist() {
        let tmp = std::env::temp_dir().join(format!("tuneux_m3u_keep_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        fs::write(tmp.join("song.mp3"), b"song").unwrap();
        let mut config = Config::default();
        let mut app = App::new(&config);
        app.clear_playlist();
        app.playlist.add(playlist::PlaylistItem {
            path: tmp.join("song.mp3"),
            album: None,
            track_number: None,
            cue: None,
        });
        let before = app.playlist.len();
        app.replace_playlist_m3u(&tmp.join("missing.m3u"), &mut config);
        assert_eq!(app.playlist.len(), before, "不存在的 M3U 不得清空原列表");
        fs::write(tmp.join("empty.m3u"), b"#EXTM3U\n").unwrap();
        app.replace_playlist_m3u(&tmp.join("empty.m3u"), &mut config);
        assert_eq!(app.playlist.len(), before, "解析为空的 M3U 不得清空原列表");
        let _ = fs::remove_dir_all(&tmp);
    }

    /// 单文件入口守卫：非音频文件不得混入播放列表。
    #[test]
    fn single_file_add_rejects_non_audio() {
        let tmp = std::env::temp_dir().join(format!("tuneux_add_guard_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        fs::write(tmp.join("song.mp3"), b"song").unwrap();
        fs::write(tmp.join("cover.jpg"), b"img").unwrap();
        let mut config = Config {
            last_dir: Some(tmp.clone()),
            ..Config::default()
        };
        let mut app = App::new(&config);
        app.clear_playlist();
        let jpg = app
            .browser
            .entries()
            .iter()
            .position(|entry| entry.name() == "cover.jpg")
            .expect("封面图应在浏览器中显示（浏览器不过滤文件类型）");
        app.browser.select(jpg);
        app.add_current_browser_to_playlist(&mut config);
        assert!(app.playlist.is_empty(), "非音频文件不得加入播放列表");
        let mp3 = app
            .browser
            .entries()
            .iter()
            .position(|entry| entry.name() == "song.mp3")
            .expect("音频应显示");
        app.browser.select(mp3);
        app.add_current_browser_to_playlist(&mut config);
        assert_eq!(app.playlist.len(), 1, "音频应正常加入");
        let _ = fs::remove_dir_all(&tmp);
    }
}
