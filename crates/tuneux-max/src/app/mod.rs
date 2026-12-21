//! # 应用状态与主循环
//!
//! 布局参考 tuneux-fx：菜单栏 → 顶部三栏条（当前曲目 / 三桶频段 / 电平表）→
//! 工作区（左面板浏览器或封面 + 播放列表 + 可选歌词）+ 频谱面板 + 状态栏 + 功能键栏。
//! 配色为终端原生：固定黑底白字，选中反白。

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use crossbeam_channel::{bounded, Receiver};
use eframe::egui;
use tuneux_commonx::fs_browser::{collect_recursive_entries, Entry, FsBrowserConfig};
use tuneux_commonx::media_key::{
    drain_media_key_events, spawn_media_key_listener, MediaKeyHandle, MEDIA_KEY_DRAIN_LIMIT,
};
use tuneux_commonx::{sanitize_f32, FsBrowser};
use tuneux_corex::spectrum::{SpectrumPeakHold, N_BANDS};
use tuneux_corex::{
    AudioCmd, Engine, PlaybackMedium, PreloadTarget, EQ_BANDS, EQ_FREQS, EQ_GAIN_MAX_DB,
    EQ_GAIN_MIN_DB, KNOWN_AUDIO_EXTS,
};
use tuneux_mediax::lyrics::Lyrics;
use tuneux_mediax::m3u;
use tuneux_mediax::metadata::TrackMetadata;
use tuneux_mediax::BarStyle;
use tuneux_mediax::{NavOutcome, PlaylistCore, PlaylistItem, PlaylistState, SavedList};

use std::collections::{HashMap, HashSet};

use crate::command::{self, Command};
use crate::config::{self, Config};
use crate::i18n;
use crate::playlist_rows::{self, PlaylistRow};
use crate::plugins::{self, PluginSet};
use crate::theme;
use crate::theme::Palette;
use crate::ui;

mod add_dialog;
mod menu_dialogs;
mod meter;
mod vu;

/// 频谱与指针表面板显示档位（循环切换：关 → 半屏 → 全屏 → VU → 测量）。
///
/// 半屏 / VU / 测量停靠在工作区底部。全屏占满整个工作区：左面板、播放列表、
/// 歌词暂停显示（状态保留，退出后恢复），顶部三栏条与底部各栏照常。
/// 较双 TUI 的 `Full` 档更彻底——tuneux / fx 全屏保留左面板，频谱只占列表区。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpectrumView {
    Hidden,
    Half,
    Full,
    Vu,
    Meter,
}

impl SpectrumView {
    fn next(self) -> Self {
        match self {
            Self::Hidden => Self::Half,
            Self::Half => Self::Full,
            Self::Full => Self::Vu,
            Self::Vu => Self::Meter,
            Self::Meter => Self::Hidden,
        }
    }

    fn label_key(self) -> &'static str {
        match self {
            Self::Hidden => "view.spectrum_hidden",
            Self::Half => "view.spectrum_half",
            Self::Full => "view.spectrum_full",
            Self::Vu => "view.spectrum_vu",
            Self::Meter => "view.spectrum_meter",
        }
    }

    /// 停靠在底部时的高度占屏幕高度的比例；关与全屏不停靠。
    fn docked_height_ratio(self) -> Option<f32> {
        match self {
            Self::Hidden | Self::Full => None,
            Self::Half => Some(0.28),
            Self::Vu => Some(0.42),
            Self::Meter => Some(0.48),
        }
    }

    /// 双击内置频谱区：半屏 ↔ 全屏（指针表与测量面板不参与）。
    fn toggle_full(self) -> Self {
        match self {
            Self::Full => Self::Half,
            _ => Self::Full,
        }
    }
}

/// 左侧面板视图：浏览器或封面。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LeftView {
    Browser,
    /// 当前曲目封面（单曲大图）。
    Cover,
    /// 封面墙：按专辑去重的封面网格（与 tuneux / fx 的封面浏览同口径）。
    CoverWall,
}

impl LeftView {
    /// `c` 键的循环顺序：浏览器 → 当前封面 → 封面墙 → 浏览器。
    fn cycle(self) -> Self {
        match self {
            LeftView::Browser => LeftView::Cover,
            LeftView::Cover => LeftView::CoverWall,
            LeftView::CoverWall => LeftView::Browser,
        }
    }
}

/// 键盘焦点面板（Tab 切换；与 fx 基础层同语义）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FocusPanel {
    Browser,
    Playlist,
}

/// 工作区视图状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ViewState {
    spectrum: SpectrumView,
    lyrics: bool,
    left: LeftView,
}

impl Default for ViewState {
    fn default() -> Self {
        Self {
            spectrum: SpectrumView::Hidden,
            lyrics: false,
            left: LeftView::Browser,
        }
    }
}

impl ViewState {
    /// 显示左面板或歌词面板前调用：全屏频谱会让位，回落到半屏停靠。
    /// 否则这些面板被频谱盖住，对应的按键与菜单项看起来像没有反应。
    fn dock_if_full(&mut self) {
        if self.spectrum == SpectrumView::Full {
            self.spectrum = SpectrumView::Half;
        }
    }

    /// 拖拽载荷在途时调用：全屏不绘制播放列表放置区，拖放会被静默丢弃；
    /// 先回落到半屏停靠，让松手落入播放列表（口径同 b / c / l 的让位）。
    fn dock_if_dragging(&mut self, ctx: &egui::Context) {
        if self.spectrum == SpectrumView::Full
            && egui::DragAndDrop::has_payload_of_type::<DragEntry>(ctx)
        {
            self.dock_if_full();
        }
    }
}

/// 一次用户动作（菜单/按钮），在绘制结束后统一执行，避免闭包内借用冲突。
/// 含皮肤名载荷（String）与定位秒数（f64），按值移交执行。
#[derive(Clone, PartialEq)]
enum Action {
    None,
    Quit,
    TogglePlay,
    Stop,
    SeekTo(f64),
    BookmarkAdd,
    BookmarkList,
    Prev,
    Next,
    AddSelected,
    AddFiles,
    AddFolder,
    OpenFiles,
    OpenFolder,
    RecentFiles,
    RecentFolders,
    NewPlaylist,
    RenamePlaylist,
    /// 复制当前播放列表（副本名加序号，不切换）。
    DuplicatePlaylist,
    /// 删除当前播放列表（两次确认；至少保留一个）。
    DeletePlaylist,
    RecentPlaylists,
    RescanPlaylist,
    RemoveMissing,
    RemoveSelected,
    ClearPlaylist,
    SetLangZh,
    SetLangEn,
    About,
    ShowBrowser,
    ToggleCover,
    ToggleLyrics,
    CycleSpectrum,
    ToggleMediaKeys,
    OpenCommand,
    OpenEq,
    OpenCompressor,
    OpenPlugins,
    ReloadPlugins,
    SetSkin(String),
    ToggleReplayGain,
    SetMedium(PlaybackMedium),
    SetSequential,
    SetRepeat(tuneux_mediax::RepeatMode),
    SetShuffle(tuneux_mediax::ShuffleMode),
    SetScopedRandom(ScopedRandom),
    SetVisualBuiltin,
    SetVisual(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScopedRandom {
    Artist,
    Genre,
}

impl ScopedRandom {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "artist" => Some(Self::Artist),
            "genre" => Some(Self::Genre),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Artist => "artist",
            Self::Genre => "genre",
        }
    }
}

fn scope_tag(
    item: &PlaylistItem,
    metadata: Option<&TrackMetadata>,
    mode: ScopedRandom,
) -> Option<String> {
    let value = match mode {
        ScopedRandom::Artist => item
            .cue
            .as_ref()
            .and_then(|cue| cue.performer.as_deref())
            .or_else(|| metadata.and_then(|md| md.artist.as_deref())),
        ScopedRandom::Genre => metadata.and_then(|md| md.genre.as_deref()),
    }?;
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_lowercase())
}

fn persisted_shuffle_mode(configured: &str, core: tuneux_mediax::ShuffleMode) -> String {
    if ScopedRandom::parse(configured).is_some() {
        configured.to_string()
    } else {
        core.as_str().to_string()
    }
}

/// 浏览器右键菜单动作（绘制期收集、绘制后统一执行，避免闭包借用冲突）。
enum BrowserCtx {
    /// 加入单个文件（CUE 自动展开）。
    Add(PathBuf),
    /// 加入并播放。
    AddPlay(PathBuf),
    /// 进入目录。
    EnterDir(PathBuf),
    /// 递归加入整个目录。
    AddDir(PathBuf),
}

/// 播放列表右键菜单动作。
enum PlaylistCtx {
    /// 播放指定下标。
    Play(usize),
    /// 移除指定下标。
    Remove(usize),
}

/// 浏览器 → 播放列表的拖拽载荷（路径 + 是否目录）。
#[derive(Clone)]
struct DragEntry {
    path: PathBuf,
    is_dir: bool,
}

/// 后台递归搜索的结果接收端（带代次防陈旧结果）。
struct SearchJob {
    rx: Receiver<(u64, Vec<Entry>, bool)>,
}

/// 浏览器递归搜索状态。
#[derive(Default)]
struct BrowserSearch {
    query: String,
    results: Vec<Entry>,
    selected: usize,
    truncated: bool,
    input_focus: bool,
    generation: u64,
    job: Option<SearchJob>,
}

impl BrowserSearch {
    fn active(&self) -> bool {
        !self.query.trim().is_empty()
    }

    fn searching(&self) -> bool {
        self.active() && self.job.is_some()
    }
}

/// 当前播放的 CUE 分轨区间（相对文件时间轴）。
#[derive(Debug, Clone)]
struct ActiveCue {
    start: f64,
    end: Option<f64>,
    file_duration: Option<f64>,
    title: String,
    performer: Option<String>,
}

/// 打开替换失败时用于恢复原列表的运行时快照。
#[derive(Clone)]
struct OpenRollback {
    items: Vec<PlaylistItem>,
    sources: Vec<PathBuf>,
    current: Option<PathBuf>,
    selected: usize,
    collapsed_albums: HashSet<String>,
    filter: String,
    position: f64,
    duration: f64,
    active_cue: Option<ActiveCue>,
}

/// 应用主状态。
pub struct MaxApp {
    cfg: Config,
    i18n: tuneux_commonx::I18n,
    engine: Option<Engine>,
    browser: FsBrowser,
    playlist: PlaylistCore,
    state: PlaylistState,
    /// 当前列表明确加入过的来源文件夹，随 SavedList 持久化。
    playlist_sources: Vec<PathBuf>,
    /// 打开操作替换列表后，首批扫描结果到达时自动播放。
    play_after_scan: bool,
    /// 打开替换尚未产出有效条目时保留的原列表快照。
    open_rollback: Option<OpenRollback>,
    current: Option<PathBuf>,
    metadata: Option<TrackMetadata>,
    /// 播放列表曲目元数据缓存（path → 标签；标题列显示元数据标题而非文件名）。
    metadata_cache: HashMap<PathBuf, TrackMetadata>,
    /// 目录遍历与标签读取在后台完成，结果流式合入播放列表。
    scan_pool: tuneux_mediax::scan_pool::ScanPool,
    metadata_pool: tuneux_mediax::metadata_pool::MetadataPool,
    /// 已提交、尚未回填的路径；防止同文件多分轨或重复加入时重复读盘。
    metadata_pending: HashSet<PathBuf>,
    /// 本次运行中是否已提示过非 UTF-8 路径跳过，避免定期保存反复提示。
    non_utf8_save_warned: bool,
    /// 浏览器键盘导航后把选中行滚入可视区（一次性，绘后清除）。
    browser_scroll_pending: bool,
    /// 播放列表起播/切曲后把当前行滚入可视区（一次性，绘后清除）。
    playlist_scroll_pending: bool,
    cover_texture: Option<egui::TextureHandle>,
    /// 原始封面像素（宽、高、RGBA）；换肤时按当前皮肤重新映射，不重复读盘。
    cover_rgba: Option<(usize, usize, Vec<u8>)>,
    /// 后台封面缩略图池（封面墙用；与两款 TUI 共用 mediax 的同一实现）。
    cover_thumb_pool: tuneux_mediax::CoverThumbPool,
    /// 封面墙缩略图原始像素：专辑代表路径 → RGBA（未做皮肤映射）。
    cover_wall_rgba: HashMap<PathBuf, (usize, usize, Vec<u8>)>,
    /// 封面墙缩略图纹理：路径 → 纹理句柄（按当前皮肤映射后的）。
    cover_wall_textures: HashMap<PathBuf, egui::TextureHandle>,
    /// 已提交给封面池、尚未合入的路径（防重复请求）。
    cover_wall_pending: std::collections::HashSet<PathBuf>,
    /// 记录封面墙纹理生成时的皮肤名：换肤后需重新映射全部纹理。
    cover_wall_skin: Option<String>,
    /// 封面墙当前选中专辑的序号。
    cover_wall_sel: usize,
    lyrics: Option<Lyrics>,
    media_path: Option<PathBuf>,
    playlist_sel: usize,
    /// 键盘焦点面板（Tab 切换；j/k/↑/↓/Home/End/Enter 按焦点路由）。
    focus_panel: FocusPanel,
    position: f64,
    duration: f64,
    /// 鼠标拖动进度条时的预览比例（0.0..=1.0）；松手提交一次 Seek 后清空。
    progress_drag_ratio: Option<f64>,
    /// 曲目波形包络（256 桶，随播放推进累积峰值）：状态栏字符进度条用。
    track_envelope: Vec<f32>,
    playing: bool,
    view: ViewState,
    status: Option<(String, Instant)>,
    about_open: bool,
    /// 下次打开关于弹窗时重新居中；关闭后置回 true。
    about_recenter: bool,
    /// 当前曲目属性弹窗（`i` 键，与 fx 基础层同口径）。
    properties_open: bool,
    add_dialog: Option<add_dialog::AddDialog>,
    add_dialog_replace: bool,
    menu_dialog: Option<menu_dialogs::MenuDialog>,
    browser_search: BrowserSearch,
    search_debounce: Option<Instant>,
    playlist_filter: String,
    /// 清空播放列表的二次确认截止时间；与双 TUI 同为 5 秒。
    pending_clear_at: Option<Instant>,
    /// 删除播放列表的两次确认布防时刻（5 秒内再次执行才真删；切换 / 新建 / 复制 /
    /// 重命名列表时取消），与 fx 同口径。
    pending_delete_playlist_at: Option<Instant>,
    command_open: bool,
    command_input: String,
    search_focus: bool,
    command_focus: bool,
    media_keys: Option<MediaKeyHandle>,
    plugins: PluginSet,
    visual_index: Option<usize>,
    visual_text: String,
    /// 频谱峰值保持状态（corex 统一算法；换曲 / 停播清零）。
    spectrum_peaks: SpectrumPeakHold,
    /// VU 指针的弹簧-阻尼状态（与 commonx 同一物理模型）。
    vu_left: tuneux_commonx::gauge::NeedlePhys,
    vu_right: tuneux_commonx::gauge::NeedlePhys,
    /// 液晶/荧光皮肤的残影位置，仅用于显示，不影响 PCM。
    vu_ghost_left: f32,
    vu_ghost_right: f32,
    /// STN 表针的最近历史位置，仅用于分段残影显示。
    stn_left: vu::StnHistory,
    stn_right: vu::StnHistory,
    /// 当前曲目的音量前峰值，用于精密表的峰值针和读数。
    vu_peak_left: f32,
    vu_peak_right: f32,
    /// 折叠的专辑组（空串哨兵 = 未知专辑；切换语言不漂移）。
    collapsed_albums: HashSet<String>,
    active_cue: Option<ActiveCue>,
    replay_gain_cache: std::collections::BTreeMap<PathBuf, f64>,
    consecutive_failures: u32,
    resume_pending: bool,
    eq_open: bool,
    comp_open: bool,
    plugins_open: bool,
    bookmarks_open: bool,
    bookmark_sel: usize,
    /// 下一次播放使用的书签偏移；起播后立即消费，避免污染后续普通续播。
    bookmark_position: Option<f64>,
    last_save: Instant,
    last_title: String,
}

impl MaxApp {
    /// 从 eframe 上下文创建应用。
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let (mut cfg, config_status) = config::load_with_status();
        cfg.volume = sanitize_f32(cfg.volume, 1.0).clamp(0.0, 1.0);
        cfg.browser_ratio = sanitize_f32(cfg.browser_ratio, 0.3).clamp(0.15, 0.6);
        let i18n = i18n::build(&cfg.lang);
        let config_corrupt_msg = tuneux_commonx::config_status::corrupt_flash_msg(
            &config_status,
            &i18n.t("msg.config_corrupt"),
            &i18n.t("msg.config_corrupt_nobackup"),
        );
        let (mut state, state_status) = config::load_state_with_status();
        // 越界 active 加载期钳制：PlaylistState 契约「越界启动时钳制」，
        // 否则 initial_items 落到空 legacy items、5 秒后 persist 覆盖已存列表。
        state.active = state.active.min(state.lists.len().saturating_sub(1));
        // 加载期清洗：历史上经单文件入口混入的非音频条目（封面图等）
        // 就地剔除。
        for list in &mut state.lists {
            list.items.retain(|item| is_playable_path(&item.path));
        }
        let playlist_sources = state
            .lists
            .get(state.active)
            .map(|list| list.source_dirs.clone())
            .unwrap_or_default();
        let state_corrupt_msg = tuneux_commonx::config_status::corrupt_flash_msg(
            &state_status,
            &i18n.t("msg.state_corrupt"),
            &i18n.t("msg.state_corrupt_nobackup"),
        );
        let engine = Engine::new(cfg.volume).ok();
        if let Some(engine) = &engine {
            let _ = engine.enable_diagnostic_log(&crate::config::diagnostic_log_path());
            engine.diagnostic_log(
                "startup",
                &format!(
                    "version={} os={} arch={}",
                    env!("CARGO_PKG_VERSION"),
                    std::env::consts::OS,
                    std::env::consts::ARCH
                ),
            );
            engine.set_replay_gain_enabled(cfg.replay_gain);
            engine.set_medium(
                cfg.playback_medium
                    .parse()
                    .unwrap_or(tuneux_corex::PlaybackMedium::None),
            );
        }
        // 首次启动与双 TUI 同一口径：上次目录 → 系统音乐目录（详见
        // `tuneux_commonx::default_music_dir`），进不去时由 FsBrowser 回退主目录。
        let start_dir = cfg
            .last_dir
            .clone()
            .filter(|path| path.is_dir())
            .unwrap_or_else(tuneux_commonx::default_music_dir);
        let browser = FsBrowser::open(
            &start_dir,
            FsBrowserConfig {
                audio_exts: KNOWN_AUDIO_EXTS,
            },
        );
        let startup_shuffle = state
            .lists
            .get(state.active)
            .map(|list| {
                if list.scoped_random.is_empty() {
                    list.shuffle_mode().as_str().to_string()
                } else {
                    list.scoped_random.clone()
                }
            })
            .unwrap_or_else(|| cfg.shuffle_mode.clone());
        cfg.shuffle_mode = startup_shuffle;
        let mut playlist = PlaylistCore::new_random();
        playlist.add_many(initial_items(&state));
        playlist.set_shuffle_mode(if ScopedRandom::parse(&cfg.shuffle_mode).is_some() {
            tuneux_mediax::ShuffleMode::TrueRandom
        } else {
            tuneux_mediax::ShuffleMode::parse(&cfg.shuffle_mode)
        });
        let current = state
            .lists
            .get(state.active)
            .and_then(|list| list.current.clone())
            .or_else(|| state.current.clone())
            .filter(|path| path.exists());
        let current_cue = state
            .lists
            .get(state.active)
            .and_then(|list| list.current_cue);
        let replay_gain_cache = state.replay_gain.clone();
        let mut playlist_sel = 0;
        let mut resume_pending = false;
        if let Some(path) = &current {
            let saved = state.positions.get(path).copied();
            if let Some(index) = playlist.items().iter().position(|item| {
                item.path.as_path() == path
                    && match current_cue {
                        Some(index) => item.cue.as_ref().map(|cue| cue.index) == Some(index),
                        None => cue_contains(item, saved),
                    }
            }) {
                playlist.set_current(index);
                playlist_sel = index;
                resume_pending = true;
            }
        }
        let active_cue = playlist
            .current_index()
            .and_then(|index| playlist.items().get(index))
            .and_then(|item| item.cue.as_ref())
            .map(|cue| ActiveCue {
                start: cue.start_ms as f64 / 1000.0,
                end: cue.end_ms.map(|ms| ms as f64 / 1000.0),
                file_duration: None,
                title: cue.title.clone(),
                performer: cue.performer.clone(),
            });
        let media_keys = if cfg.media_keys_enabled {
            spawn_media_key_listener("org.mpris.MediaPlayer2.tuneux-max", "tuneux-max")
        } else {
            None
        };
        let plugins = plugins::load_all(engine.as_ref());
        let mut app = Self {
            cfg,
            i18n,
            engine,
            browser,
            playlist,
            state,
            playlist_sources,
            play_after_scan: false,
            open_rollback: None,
            current,
            metadata: None,
            cover_texture: None,
            cover_rgba: None,
            cover_thumb_pool: tuneux_mediax::CoverThumbPool::new(),
            cover_wall_rgba: HashMap::new(),
            cover_wall_textures: HashMap::new(),
            cover_wall_pending: std::collections::HashSet::new(),
            cover_wall_skin: None,
            cover_wall_sel: 0,
            lyrics: None,
            media_path: None,
            playlist_sel,
            focus_panel: FocusPanel::Browser,
            position: 0.0,
            duration: 0.0,
            track_envelope: vec![0.0; 256],
            playing: false,
            view: ViewState::default(),
            status: None,
            about_open: false,
            about_recenter: true,
            properties_open: false,
            add_dialog: None,
            add_dialog_replace: false,
            menu_dialog: None,
            browser_search: BrowserSearch::default(),
            search_debounce: None,
            playlist_filter: String::new(),
            pending_clear_at: None,
            pending_delete_playlist_at: None,
            command_open: false,
            command_input: String::new(),
            search_focus: false,
            command_focus: false,
            media_keys,
            plugins,
            visual_index: None,
            visual_text: String::new(),
            spectrum_peaks: SpectrumPeakHold::default(),
            vu_left: vu::needle(),
            vu_right: vu::needle(),
            vu_ghost_left: 0.0,
            vu_ghost_right: 0.0,
            stn_left: vu::StnHistory::default(),
            stn_right: vu::StnHistory::default(),
            vu_peak_left: 0.0,
            vu_peak_right: 0.0,
            collapsed_albums: HashSet::new(),
            metadata_cache: HashMap::new(),
            scan_pool: tuneux_mediax::scan_pool::ScanPool::new(),
            metadata_pool: tuneux_mediax::metadata_pool::MetadataPool::new(),
            metadata_pending: HashSet::new(),
            non_utf8_save_warned: false,
            browser_scroll_pending: false,
            playlist_scroll_pending: false,
            progress_drag_ratio: None,
            active_cue,
            replay_gain_cache,
            consecutive_failures: 0,
            resume_pending,
            eq_open: false,
            comp_open: false,
            plugins_open: false,
            bookmarks_open: false,
            bookmark_sel: 0,
            bookmark_position: None,
            last_save: Instant::now(),
            last_title: String::new(),
        };
        if app.engine.is_none() {
            app.flash("msg.engine_unavailable");
        }
        let startup_messages = [config_corrupt_msg, state_corrupt_msg]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("；");
        if !startup_messages.is_empty() {
            app.flash_text(startup_messages);
        }
        app.apply_configured_skin(&cc.egui_ctx);
        // 启动恢复播放列表后补元数据缓存（标题列显示元数据标题）。
        app.ensure_metadata_cache();
        app
    }

    /// 测试专用构造：不启动 eframe / 音频引擎 / 媒体键 / 插件，
    /// 配置与列表状态取默认值（与 fx 的 `new_without_audio` 同用途）。
    #[cfg(test)]
    fn new_without_audio() -> Self {
        let cfg = Config::default();
        let i18n = i18n::build(&cfg.lang);
        let browser = FsBrowser::open(
            &std::env::temp_dir(),
            FsBrowserConfig {
                audio_exts: KNOWN_AUDIO_EXTS,
            },
        );
        Self {
            cfg,
            i18n,
            engine: None,
            browser,
            playlist: PlaylistCore::new_random(),
            state: PlaylistState::default(),
            playlist_sources: Vec::new(),
            play_after_scan: false,
            open_rollback: None,
            current: None,
            metadata: None,
            metadata_cache: HashMap::new(),
            scan_pool: tuneux_mediax::scan_pool::ScanPool::new(),
            metadata_pool: tuneux_mediax::metadata_pool::MetadataPool::new(),
            metadata_pending: HashSet::new(),
            non_utf8_save_warned: false,
            browser_scroll_pending: false,
            playlist_scroll_pending: false,
            cover_texture: None,
            cover_rgba: None,
            cover_thumb_pool: tuneux_mediax::CoverThumbPool::new(),
            cover_wall_rgba: HashMap::new(),
            cover_wall_textures: HashMap::new(),
            cover_wall_pending: HashSet::new(),
            cover_wall_skin: None,
            cover_wall_sel: 0,
            lyrics: None,
            media_path: None,
            playlist_sel: 0,
            focus_panel: FocusPanel::Browser,
            position: 0.0,
            duration: 0.0,
            progress_drag_ratio: None,
            track_envelope: vec![0.0; 256],
            playing: false,
            view: ViewState::default(),
            status: None,
            about_open: false,
            about_recenter: true,
            properties_open: false,
            add_dialog: None,
            add_dialog_replace: false,
            menu_dialog: None,
            browser_search: BrowserSearch::default(),
            search_debounce: None,
            playlist_filter: String::new(),
            pending_clear_at: None,
            pending_delete_playlist_at: None,
            command_open: false,
            command_input: String::new(),
            search_focus: false,
            command_focus: false,
            media_keys: None,
            plugins: PluginSet::default(),
            visual_index: None,
            visual_text: String::new(),
            spectrum_peaks: SpectrumPeakHold::default(),
            vu_left: vu::needle(),
            vu_right: vu::needle(),
            vu_ghost_left: 0.0,
            vu_ghost_right: 0.0,
            stn_left: vu::StnHistory::default(),
            stn_right: vu::StnHistory::default(),
            vu_peak_left: 0.0,
            vu_peak_right: 0.0,
            collapsed_albums: HashSet::new(),
            active_cue: None,
            replay_gain_cache: std::collections::BTreeMap::new(),
            consecutive_failures: 0,
            resume_pending: false,
            eq_open: false,
            comp_open: false,
            plugins_open: false,
            bookmarks_open: false,
            bookmark_sel: 0,
            bookmark_position: None,
            last_save: Instant::now(),
            last_title: String::new(),
        }
    }

    fn flash(&mut self, key: &str) {
        self.status = Some((self.i18n.t(key).into_owned(), Instant::now()));
    }

    fn flash_text(&mut self, text: String) {
        self.status = Some((text, Instant::now()));
    }

    /// 当前曲目变化时一次性载入元数据 / 封面纹理 / 歌词。
    fn ensure_media_loaded(&mut self, ctx: &egui::Context) {
        let current = self.current.clone();
        if self.media_path == current {
            return;
        }
        self.media_path = current.clone();
        self.metadata = None;
        self.cover_texture = None;
        self.cover_rgba = None;
        self.lyrics = None;
        let Some(path) = current else {
            return;
        };
        let metadata = TrackMetadata::from_file(&path);
        if let Some(cover) = &metadata.cover {
            if let Some(image) =
                tuneux_mediax::decode_cover_thumb(&cover.bytes, Some(&cover.mime), 640, 640)
            {
                self.cover_rgba = Some((image.width as usize, image.height as usize, image.rgba));
                self.refresh_cover_texture(ctx);
            }
        }
        let lrc_path = path.with_extension("lrc");
        self.lyrics = Lyrics::load_from_file(&lrc_path)
            .filter(|lyrics| !lyrics.is_empty())
            .or_else(|| metadata.lyrics.as_deref().and_then(Lyrics::from_embedded));
        if let Some(cue) = self.active_cue.as_mut() {
            cue.file_duration = metadata.duration;
        }
        self.duration = metadata.duration.unwrap_or(0.0);
        self.metadata = Some(metadata);
    }

    /// 用当前皮肤重新映射原始封面并更新 GPU 纹理。
    fn refresh_cover_texture(&mut self, ctx: &egui::Context) {
        let Some((width, height, rgba)) = &self.cover_rgba else {
            self.cover_texture = None;
            return;
        };
        let skin = theme::active_skin();
        let mapped: Vec<u8> = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .flat_map(|(index, pixel)| {
                let color = skin.as_ref().map_or_else(
                    || {
                        egui::Color32::from_rgba_unmultiplied(
                            pixel[0], pixel[1], pixel[2], pixel[3],
                        )
                    },
                    |skin| {
                        theme::cover_pixel_at(
                            skin,
                            *pixel,
                            index % *width,
                            index / *width,
                            *width,
                            *height,
                        )
                    },
                );
                [color.r(), color.g(), color.b(), color.a()]
            })
            .collect();
        let color_image = egui::ColorImage::from_rgba_unmultiplied([*width, *height], &mapped);
        self.cover_texture = Some(ctx.load_texture(
            "tuneux-max-cover",
            color_image,
            egui::TextureOptions::LINEAR,
        ));
    }

    /// 封面墙专辑列表：去重的 (专辑名, 代表曲目路径)。
    ///
    /// 与 tuneux / fx 同口径：去重键 = 专辑名 + 父目录（同名不同专辑不误合并，
    /// 同目录同名归并），按播放列表出现顺序。
    fn cover_wall_albums(&self) -> Vec<(String, PathBuf)> {
        let unknown = self.i18n.t("group.unknown_album").into_owned();
        tuneux_mediax::cover_album_list(self.playlist.items(), &unknown)
    }

    /// 封面墙每张封面的目标边长（像素，正方形）。140px 在默认左面板宽度下
    /// 可并排 2–3 张；面板可拖宽，用户能同时看到更多。
    const COVER_WALL_PX: u32 = 140;

    /// 为当前可见的专辑提交缺失的封面请求（有界：每帧最多 `budget` 张，
    /// 避免刚打开封面墙时一次性把几百张全压给池）。
    fn request_cover_wall_thumbs(&mut self, albums: &[(String, PathBuf)], budget: usize) {
        let mut submitted = 0usize;
        for (_, path) in albums {
            if submitted >= budget {
                break;
            }
            if self.cover_wall_rgba.contains_key(path)
                || self.cover_wall_textures.contains_key(path)
                || !self.cover_wall_pending.insert(path.clone())
            {
                continue;
            }
            let submitted_ok = self
                .cover_thumb_pool
                .submit(tuneux_mediax::CoverThumbRequest {
                    path: path.clone(),
                    max_w: Self::COVER_WALL_PX,
                    max_h: Self::COVER_WALL_PX,
                });
            if !submitted_ok {
                // 提交失败（如工人全部 spawn 失败）：不会有结果回来，
                // 回滚在途键，避免永久轮询重绘（与 mediax CoverThumbStore 同口径）。
                self.cover_wall_pending.remove(path);
                continue;
            }
            submitted += 1;
        }
    }

    /// 有界合入后台封面缩略图结果（每帧最多 `limit` 张）。
    ///
    /// `None`（无封面 / 解码失败）同样记为「已确认」——以空像素占位，
    /// 这样不会对同一文件反复请求；渲染时空像素显示占位块。
    fn drain_cover_wall_thumbs(&mut self, limit: usize) -> usize {
        let mut drained = 0usize;
        while drained < limit {
            let Some(result) = self.cover_thumb_pool.try_recv() else {
                break;
            };
            let path = result.request.path;
            self.cover_wall_pending.remove(&path);
            let rgba = result
                .thumb
                .map(|t| (t.width as usize, t.height as usize, t.rgba))
                .unwrap_or((0, 0, Vec::new()));
            // 只记尚未缓存的（同路径的旧结果不覆盖）。
            self.cover_wall_rgba.entry(path).or_insert(rgba);
            drained += 1;
        }
        drained
    }

    /// 按当前皮肤把一张缩略图映射成纹理。
    ///
    /// 与单曲封面（`refresh_cover_texture`）走同一个 `theme::cover_pixel_at`：
    /// 单色皮肤、暗屏等效果对封面墙同样生效——同一套皮肤在三处封面上的
    /// 观感一致。
    fn cover_wall_texture_for(
        &mut self,
        ctx: &egui::Context,
        path: &PathBuf,
    ) -> Option<egui::TextureHandle> {
        let skin_name = theme::active_skin().map_or_else(|| String::from("(none)"), |s| s.name);
        // 换肤：已缓存的纹理是旧皮肤映射的，整体作废后按新皮肤重建。
        if self.cover_wall_skin.as_ref() != Some(&skin_name) {
            self.cover_wall_textures.clear();
            self.cover_wall_skin = Some(skin_name);
        }
        if let Some(t) = self.cover_wall_textures.get(path) {
            return Some(t.clone());
        }
        let (width, height, rgba) = self.cover_wall_rgba.get(path)?;
        if *width == 0 || *height == 0 {
            return None; // 已确认无封面
        }
        let skin = theme::active_skin();
        let mapped: Vec<u8> = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .flat_map(|(index, pixel)| {
                let color = skin.as_ref().map_or_else(
                    || {
                        egui::Color32::from_rgba_unmultiplied(
                            pixel[0], pixel[1], pixel[2], pixel[3],
                        )
                    },
                    |skin| {
                        theme::cover_pixel_at(
                            skin,
                            *pixel,
                            index % *width,
                            index / *width,
                            *width,
                            *height,
                        )
                    },
                );
                [color.r(), color.g(), color.b(), color.a()]
            })
            .collect();
        let image = egui::ColorImage::from_rgba_unmultiplied([*width, *height], &mapped);
        let handle = ctx.load_texture(
            format!("tuneux-max-cover-wall-{}", path.display()),
            image,
            egui::TextureOptions::LINEAR,
        );
        self.cover_wall_textures
            .insert(path.clone(), handle.clone());
        Some(handle)
    }

    /// 轮询音频引擎状态与错误。
    fn poll_engine(&mut self) {
        let (finished, failed, switched, error) = {
            let Some(engine) = &self.engine else {
                return;
            };
            self.position = engine.position();
            self.duration = engine.duration();
            self.playing = engine.is_playing();
            // 波形包络必须使用当前曲目的相对时间轴；CUE 分轨先减去起点，
            // 再按区间长度分桶，不能把文件绝对位置直接除以区间长度。
            let (wave_position, wave_duration) = self
                .active_cue
                .as_ref()
                .map(|cue| cue_relative_progress(self.position, cue, self.duration))
                .unwrap_or((self.position, self.duration));
            if wave_duration > 0.0 {
                let [wl, wr] = engine.waveform_lr();
                let peak = wl
                    .iter()
                    .chain(wr.iter())
                    .map(|v| v.abs())
                    .fold(0.0f32, f32::max);
                if peak > 0.001 {
                    let bucket = ((wave_position / wave_duration) * 256.0) as usize;
                    if bucket < self.track_envelope.len() {
                        self.track_envelope[bucket] = self.track_envelope[bucket].max(peak);
                    }
                }
            }
            (
                engine.poll_finished().is_some(),
                engine.poll_failed().is_some(),
                engine.poll_track_switched().is_some(),
                engine.take_last_error(),
            )
        };
        if let Some(cue) = &self.active_cue {
            (self.position, self.duration) =
                cue_relative_progress(self.position, cue, self.duration);
        }
        if switched {
            self.cache_measured_gain();
            self.advance_ui_on_gapless();
        }
        if finished {
            self.cache_measured_gain();
            self.on_track_finished();
        }
        if failed {
            self.handle_playback_failure();
        }
        if let Some(error) = error {
            let prefix = self.i18n.t("msg.engine_error").into_owned();
            self.flash_text(format!("{prefix}：{error}"));
        }
    }

    /// 曲目自然结束：清进度并按顺序自动下一曲（无下一曲则停止）。
    fn on_track_finished(&mut self) {
        self.position = 0.0;
        self.playing = false;
        self.consecutive_failures = 0;
        if self.active_cue.is_none() {
            if let Some(path) = self.current.clone() {
                self.state.save_position(&path, 0.0);
            }
        }
        let _ = self.next_track_impl(false);
    }

    fn play_index(&mut self, index: usize) {
        self.play_index_inner(index, true);
    }

    fn play_index_auto(&mut self, index: usize) {
        self.play_index_inner(index, false);
    }

    fn play_index_inner(&mut self, index: usize, manual: bool) {
        let Some(item) = self.playlist.items().get(index).cloned() else {
            self.flash("msg.empty_selection");
            return;
        };
        if let Some(engine) = &self.engine {
            engine.diagnostic_log(
                "play_requested",
                &format!("index={index} manual={manual} path={}", item.path.display()),
            );
        }
        // 切曲清波形包络（上一曲峰值不跨曲污染进度条）。
        self.track_envelope.fill(0.0);
        if manual {
            self.playlist.jump_to(index);
            self.consecutive_failures = 0;
        } else {
            self.playlist.set_current(index);
        }
        self.playlist_sel = index;
        self.resume_pending = false;
        self.progress_drag_ratio = None;
        self.playlist_scroll_pending = true;
        self.play_item(&item);
    }

    fn cache_measured_gain(&mut self) {
        let measured = self
            .engine
            .as_ref()
            .and_then(|engine| engine.take_measured_gain_db());
        if self.active_cue.is_none() {
            if let (Some(db), Some(path)) = (measured, self.current.clone()) {
                self.replay_gain_cache.insert(path, db);
            }
        }
    }

    fn drain_residual_events(&mut self) {
        let Some(engine) = &self.engine else {
            return;
        };
        let stale_gain = engine.take_measured_gain_db();
        while engine.poll_track_switched().is_some() {}
        while engine.poll_finished().is_some() {}
        while engine.poll_failed().is_some() {}
        if self.active_cue.is_none() {
            if let (Some(db), Some(path)) = (stale_gain, self.current.clone()) {
                self.replay_gain_cache.insert(path, db);
            }
        }
    }

    fn play_item(&mut self, item: &PlaylistItem) {
        if self.engine.is_none() {
            self.flash("msg.engine_unavailable");
            return;
        }
        // 换曲清零峰帽，白帽不跨曲目残留（与 fx 同口径）。
        self.spectrum_peaks.reset();
        self.vu_peak_left = 0.0;
        self.vu_peak_right = 0.0;
        // 展开当前曲目所在专辑，确保分组视图下可见（与 fx 同口径）。
        self.collapsed_albums
            .remove(&item.album.clone().unwrap_or_default());
        self.drain_residual_events();
        let metadata = TrackMetadata::from_file(&item.path);
        let bookmark_position = self.bookmark_position.take().map(|value| value.max(0.0));
        let resume = if let Some(position) = bookmark_position {
            position
        } else if item.cue.is_some() {
            0.0
        } else {
            tuneux_mediax::resume_secs(
                self.state.positions.get(&item.path).copied(),
                metadata.duration,
            )
            .unwrap_or(0.0)
        };
        let Some(engine) = &self.engine else {
            return;
        };
        if let Some(cue) = &item.cue {
            engine.send(AudioCmd::PlayRange {
                path: item.path.clone(),
                start_secs: cue.start_ms as f64 / 1000.0 + bookmark_position.unwrap_or(0.0),
                end_secs: cue.end_ms.map(|ms| ms as f64 / 1000.0),
            });
        } else if resume > 0.5 {
            engine.send(AudioCmd::PlayResume {
                path: item.path.clone(),
                secs: resume,
            });
        } else {
            engine.send(AudioCmd::Play(item.path.clone()));
        }
        let gain = tuneux_mediax::replay_gain_for_item(
            &self.replay_gain_cache,
            &item.path,
            item.cue.is_some(),
        );
        engine.set_replay_gain(gain);
        self.current = Some(item.path.clone());
        self.active_cue = item.cue.as_ref().map(|cue| ActiveCue {
            start: cue.start_ms as f64 / 1000.0,
            end: cue.end_ms.map(|ms| ms as f64 / 1000.0),
            file_duration: metadata.duration,
            title: cue.title.clone(),
            performer: cue.performer.clone(),
        });
        self.position = resume;
        self.playing = true;
        self.refresh_preload();
    }

    fn add_bookmark(&mut self) {
        let Some(path) = self.current.clone() else {
            self.flash("msg.no_current");
            return;
        };
        let cue_start_ms = self
            .playlist
            .current_index()
            .and_then(|index| self.playlist.items().get(index))
            .and_then(|item| item.cue.as_ref().map(|cue| cue.start_ms));
        let position = self.position.max(0.0);
        let label = self
            .active_cue
            .as_ref()
            .map(|cue| cue.title.clone())
            .or_else(|| {
                self.metadata
                    .as_ref()
                    .and_then(|metadata| metadata.title.clone())
            })
            .or_else(|| {
                path.file_stem()
                    .map(|name| name.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| path.display().to_string());
        let is_new = self
            .state
            .bookmarks
            .add(&path, cue_start_ms, position, &label);
        let key = if is_new {
            "msg.bm_added"
        } else {
            "msg.bm_updated"
        };
        let seconds = format!("{position:.0}");
        let message = self
            .i18n
            .t(key)
            .replacen("{}", &label, 1)
            .replacen("{}", &seconds, 1);
        self.flash_text(message);
        self.persist();
    }

    fn jump_bookmark(&mut self, index: usize) {
        let Some(bookmark) = self.state.bookmarks.items.get(index).cloned() else {
            self.flash("msg.bm_not_found");
            return;
        };
        if !bookmark.path.is_file() {
            self.flash("msg.bm_no_file");
            return;
        }
        let matches = |item: &PlaylistItem| {
            item.path == bookmark.path
                && match bookmark.cue_start_ms {
                    Some(start) => item.cue.as_ref().is_some_and(|cue| cue.start_ms == start),
                    None => item.cue.is_none(),
                }
        };
        let playlist_index = self.playlist.items().iter().position(matches).or_else(|| {
            let (items, _, _) = self.expand_items(&bookmark.path);
            self.add_items(items);
            self.playlist.items().iter().position(matches)
        });
        let playlist_index = playlist_index.or_else(|| {
            if bookmark.cue_start_ms.is_some() {
                return None;
            }
            let metadata = TrackMetadata::from_file(&bookmark.path);
            self.add_items(vec![PlaylistItem {
                path: bookmark.path.clone(),
                album: metadata.album,
                track_number: metadata.track_number,
                cue: None,
            }]);
            self.playlist.items().iter().position(matches)
        });
        let Some(playlist_index) = playlist_index else {
            self.flash("msg.bm_not_found");
            return;
        };
        self.bookmark_position = Some(bookmark.position_secs);
        self.bookmarks_open = false;
        self.play_index(playlist_index);
        let message = self.i18n.t("msg.bm_jump").replace("{}", &bookmark.label);
        self.flash_text(message);
    }

    fn remove_bookmark(&mut self, index: usize) {
        if index >= self.state.bookmarks.items.len() {
            self.flash("msg.bm_not_found");
            return;
        }
        let bookmark = self.state.bookmarks.items.remove(index);
        self.bookmark_sel = self
            .bookmark_sel
            .min(self.state.bookmarks.items.len().saturating_sub(1));
        let message = self.i18n.t("msg.bm_deleted").replace("{}", &bookmark.label);
        self.flash_text(message);
        self.persist();
    }

    fn refresh_preload(&mut self) {
        let next = self
            .playlist
            .peek_next_item(self.cfg.repeat)
            .map(|item| match &item.cue {
                Some(cue) => PreloadTarget::range(
                    item.path.clone(),
                    cue.start_ms as f64 / 1000.0,
                    cue.end_ms.map(|ms| ms as f64 / 1000.0),
                ),
                None => PreloadTarget::whole(item.path.clone()),
            });
        if let Some(engine) = &self.engine {
            engine.send(AudioCmd::PreloadNext(next));
        }
    }

    fn handle_playback_failure(&mut self) {
        let (count, keep_skipping) =
            tuneux_mediax::advance_failure_count(self.consecutive_failures);
        self.consecutive_failures = count;
        if !keep_skipping {
            self.flash("msg.consecutive_fail");
            self.stop();
            return;
        }
        let repeat = if self.cfg.repeat == tuneux_mediax::RepeatMode::Single {
            tuneux_mediax::RepeatMode::Off
        } else {
            self.cfg.repeat
        };
        if let NavOutcome::Switch(index) = self.playlist.next(repeat) {
            self.play_index_auto(index);
        } else {
            self.stop();
        }
    }

    fn advance_ui_on_gapless(&mut self) {
        let NavOutcome::Switch(index) = self.playlist.next(self.cfg.repeat) else {
            return;
        };
        let Some(item) = self.playlist.items().get(index).cloned() else {
            return;
        };
        self.playlist.set_current(index);
        self.playlist_sel = index;
        self.consecutive_failures = 0;
        self.resume_pending = false;
        self.progress_drag_ratio = None;
        self.playlist_scroll_pending = true;
        // 与 play_item 的「换曲清峰帽」同口径，无缝切曲不残留上一曲峰帽。
        self.spectrum_peaks.reset();
        self.vu_peak_left = 0.0;
        self.vu_peak_right = 0.0;
        let same_file = self.current.as_ref() == Some(&item.path);
        let file_duration = same_file
            .then(|| {
                self.metadata
                    .as_ref()
                    .and_then(|metadata| metadata.duration)
            })
            .flatten();
        self.current = Some(item.path.clone());
        self.active_cue = item.cue.as_ref().map(|cue| ActiveCue {
            start: cue.start_ms as f64 / 1000.0,
            end: cue.end_ms.map(|ms| ms as f64 / 1000.0),
            file_duration,
            title: cue.title.clone(),
            performer: cue.performer.clone(),
        });
        let gain = tuneux_mediax::replay_gain_for_item(
            &self.replay_gain_cache,
            &item.path,
            item.cue.is_some(),
        );
        if let Some(engine) = &self.engine {
            engine.set_replay_gain(gain);
        }
        self.refresh_preload();
    }

    fn next_track(&mut self) -> bool {
        self.next_track_impl(true)
    }

    fn next_track_impl(&mut self, manual: bool) -> bool {
        if let Some(engine) = &self.engine {
            engine.diagnostic_log("next_requested", &format!("manual={manual}"));
        }
        if manual {
            self.consecutive_failures = 0;
        }
        if let Some(mode) = ScopedRandom::parse(&self.cfg.shuffle_mode) {
            if self.scoped_candidates(mode).is_err() {
                return false;
            }
        }
        match self.playlist.next(self.cfg.repeat) {
            NavOutcome::Switch(index) => {
                self.play_index_inner(index, manual);
                true
            }
            NavOutcome::Repeat => {
                let index = self.playlist.current_index().unwrap_or(self.playlist_sel);
                if index < self.playlist.len() {
                    self.play_index_inner(index, manual);
                    true
                } else {
                    false
                }
            }
            NavOutcome::End => {
                self.stop();
                false
            }
        }
    }

    fn prev_track(&mut self) -> bool {
        self.consecutive_failures = 0;
        match self.playlist.prev(self.cfg.repeat) {
            NavOutcome::Switch(index) => {
                self.play_index(index);
                true
            }
            NavOutcome::Repeat => {
                let index = self.playlist.current_index().unwrap_or(self.playlist_sel);
                if index < self.playlist.len() {
                    self.play_index(index);
                    true
                } else {
                    false
                }
            }
            NavOutcome::End => false,
        }
    }

    /// 把一个文件展开为播放列表条目：`.cue` 文件按清单展开；整轨音频若同名
    /// `.cue` 存在也展开为分轨；否则单条。返回条目、跳过数和实际音频路径。
    fn expand_items(&self, path: &Path) -> (Vec<PlaylistItem>, usize, PathBuf) {
        // 入口守卫：只接受可播路径（此前兜底分支把任意文件都包成条目
        // ——封面图等非音频文件经单文件入口混入播放列表）。
        if !is_playable_path(path) {
            return (Vec::new(), 0, path.to_path_buf());
        }
        if tuneux_commonx::fs_browser::is_cue_file(path) {
            return match tuneux_mediax::cue::cue_items_from_cue_file(path) {
                Some((items, skipped, audio)) => (items, skipped, audio),
                None => (Vec::new(), 0, path.to_path_buf()),
            };
        }
        let metadata = TrackMetadata::from_file(path);
        let (items, skipped) = tuneux_mediax::cue::cue_items_from(path, &metadata);
        if items.is_empty() {
            (
                vec![PlaylistItem {
                    path: path.to_path_buf(),
                    album: metadata.album.clone(),
                    track_number: metadata.track_number,
                    cue: None,
                }],
                0,
                path.to_path_buf(),
            )
        } else {
            (items, skipped, path.to_path_buf())
        }
    }

    /// 追加条目（按 路径 + CUE 轨号 去重），返回新增数量。
    fn add_items(&mut self, items: Vec<PlaylistItem>) -> usize {
        let mut added = 0;
        for item in items {
            let exists = self.playlist.items().iter().any(|existing| {
                existing.path == item.path
                    && existing.cue.as_ref().map(|cue| cue.index)
                        == item.cue.as_ref().map(|cue| cue.index)
            });
            if !exists {
                self.playlist.add(item);
                added += 1;
            }
        }
        // 加入统一入口补元数据缓存（覆盖文件 / 目录 / 拖拽 / 菜单加入）。
        self.ensure_metadata_cache();
        added
    }

    /// 把缺失标签交给后台池；条目先显示文件名，结果到达后渐进回填。
    fn ensure_metadata_cache(&mut self) {
        for item in self.playlist.items() {
            if self.metadata_cache.contains_key(&item.path)
                || !self.metadata_pending.insert(item.path.clone())
            {
                continue;
            }
            self.metadata_pool.submit(item.path.clone());
        }
    }

    /// 每帧有界合入标签结果；热路径已经填入的当前曲数据不被覆盖。
    fn drain_metadata_cache(&mut self) {
        let mut drained = 0;
        while drained < 64 {
            let Some((path, metadata)) = self.metadata_pool.try_recv() else {
                break;
            };
            self.metadata_pending.remove(&path);
            self.metadata_cache.entry(path).or_insert(metadata);
            drained += 1;
        }
    }

    fn scoped_candidates(&self, mode: ScopedRandom) -> Result<Vec<usize>, &'static str> {
        let current = self.playlist.current_index().ok_or("msg.no_current")?;
        let item = self.playlist.items().get(current).ok_or("msg.no_current")?;
        let current_metadata = self
            .metadata_cache
            .get(&item.path)
            .or(self.metadata.as_ref());
        let current_tag = match scope_tag(item, current_metadata, mode) {
            Some(value) => value,
            None if current_metadata.is_none() => return Err("msg.scope_metadata_pending"),
            None => {
                return Err(match mode {
                    ScopedRandom::Artist => "msg.scope_missing_artist",
                    ScopedRandom::Genre => "msg.scope_missing_genre",
                });
            }
        };
        let mut candidates = Vec::new();
        for (index, item) in self.playlist.items().iter().enumerate() {
            if index == current {
                continue;
            }
            let Some(metadata) = self.metadata_cache.get(&item.path) else {
                return Err("msg.scope_metadata_pending");
            };
            if scope_tag(item, Some(metadata), mode).as_deref() == Some(current_tag.as_str()) {
                candidates.push(index);
            }
        }
        if candidates.is_empty() {
            return Err(match mode {
                ScopedRandom::Artist => "msg.scope_no_artist_matches",
                ScopedRandom::Genre => "msg.scope_no_genre_matches",
            });
        }
        Ok(candidates)
    }

    fn select_scoped_random(&mut self, mode: ScopedRandom) {
        self.ensure_metadata_cache();
        match self.scoped_candidates(mode) {
            Ok(candidates) => {
                self.playlist
                    .set_shuffle_mode(tuneux_mediax::ShuffleMode::TrueRandom);
                self.playlist.set_shuffle_scope(Some(candidates));
                self.cfg.shuffle_mode = mode.as_str().to_string();
                self.refresh_preload();
                self.persist();
                self.flash(match mode {
                    ScopedRandom::Artist => "msg.scope_artist_enabled",
                    ScopedRandom::Genre => "msg.scope_genre_enabled",
                });
            }
            Err(key) => self.flash(key),
        }
    }

    fn apply_scoped_candidates(
        playlist: &mut PlaylistCore,
        result: Result<Vec<usize>, &'static str>,
    ) {
        let Ok(candidates) = result else {
            return;
        };
        if playlist.shuffle_scope() == Some(candidates.as_slice()) {
            return;
        }
        playlist.set_shuffle_mode(tuneux_mediax::ShuffleMode::TrueRandom);
        playlist.set_shuffle_scope(Some(candidates));
    }

    fn sync_scoped_random(&mut self) {
        let Some(mode) = ScopedRandom::parse(&self.cfg.shuffle_mode) else {
            return;
        };
        let result = self.scoped_candidates(mode);
        Self::apply_scoped_candidates(&mut self.playlist, result);
        self.refresh_preload();
    }

    /// 有界合入后台扫描结果；大列表分批出现，错误不因批量导入被吞掉。
    fn drain_scan_results(&mut self) {
        let mut budget = 64usize;
        while budget > 0 {
            match self.scan_pool.try_recv() {
                Some(tuneux_mediax::scan_pool::ScanEvent::Items(batch)) => {
                    budget = budget.saturating_sub(batch.len().max(1));
                    let before = self.playlist.len();
                    let added = self.add_items(batch);
                    if added > 0 {
                        self.open_rollback = None;
                    }
                    if self.play_after_scan && added > 0 {
                        self.play_after_scan = false;
                        self.play_index(before);
                    }
                }
                Some(tuneux_mediax::scan_pool::ScanEvent::CueError { path, message }) => {
                    self.flash_text(format!("{}：{message}", path.display()));
                    budget -= 1;
                }
                None => break,
            }
        }
        self.finish_open_if_idle();
    }

    fn finish_open_if_idle(&mut self) {
        if self.play_after_scan && self.scan_pool.is_idle() {
            self.play_after_scan = false;
            self.restore_open_rollback();
        }
    }

    fn restore_open_rollback(&mut self) {
        let Some(rollback) = self.open_rollback.take() else {
            return;
        };
        self.playlist = PlaylistCore::new_random();
        self.playlist.add_many(rollback.items);
        if let Some(current) = &rollback.current {
            let cue_start = rollback.active_cue.as_ref().map(|cue| cue.start);
            let index = self.playlist.items().iter().position(|item| {
                item.path == *current
                    && cue_start.is_none_or(|start| {
                        item.cue
                            .as_ref()
                            .is_some_and(|cue| cue.start_ms as f64 / 1000.0 == start)
                    })
            });
            if let Some(index) = index {
                self.playlist.set_current(index);
            }
        }
        self.current = rollback.current;
        self.active_cue = rollback.active_cue;
        self.resume_pending = self.current.is_some();
        self.playlist_sources = rollback.sources;
        self.playlist_sel = rollback.selected;
        self.collapsed_albums = rollback.collapsed_albums;
        self.playlist_filter = rollback.filter;
        self.position = rollback.position;
        self.duration = rollback.duration;
        self.media_path = None;
        self.flash("msg.not_audio");
    }

    /// 导入 M3U；replace=true 时先停止并清空当前列表，否则追加并按轨去重。
    fn import_m3u(&mut self, path: &Path, replace: bool) -> Result<usize, String> {
        let paths = m3u::read_paths(path)?;
        if replace {
            self.reset_for_open();
            self.play_after_scan = false;
        }
        let mut added = 0;
        for resolved in paths {
            let (items, _, _) = self.expand_items(&resolved);
            added += self.add_items(items);
        }
        if replace {
            if added == 0 {
                self.restore_open_rollback();
            } else {
                self.open_rollback = None;
            }
        }
        Ok(added)
    }

    fn report_m3u_result(&mut self, result: Result<usize, String>) {
        match result {
            Ok(added) => {
                let prefix = self.i18n.t("msg.m3u_loaded").into_owned();
                self.flash_text(format!("{prefix}：{added}"));
            }
            Err(error) => {
                let prefix = self.i18n.t("msg.load_fail").into_owned();
                self.flash_text(format!("{prefix}：{error}"));
            }
        }
    }

    fn replace_playlist_m3u(&mut self, path: &Path) {
        let result = self.import_m3u(path, true);
        self.report_m3u_result(result);
    }

    /// 加入并播放一个文件（CUE 展开后从第一轨开始）。
    fn add_and_play(&mut self, path: &Path) {
        if tuneux_mediax::m3u::is_playlist_source_path(path) {
            self.remember_recent_file(path);
        }
        if tuneux_commonx::fs_browser::is_m3u_file(path) {
            self.replace_playlist_m3u(path);
            return;
        }
        let (items, skipped, audio_path) = self.expand_items(path);
        if items.is_empty() {
            self.flash("msg.cue_invalid");
            return;
        }
        let first_start_ms = items
            .first()
            .and_then(|item| item.cue.as_ref().map(|cue| cue.start_ms));
        self.add_items(items);
        if skipped > 0 {
            let prefix = self.i18n.t("msg.cue_skipped").into_owned();
            self.flash_text(format!("{prefix}：{skipped}"));
        }
        let index = first_track_index(self.playlist.items(), &audio_path, first_start_ms);
        if let Some(index) = index {
            self.play_index(index);
        } else {
            self.flash("msg.cue_invalid");
        }
    }

    fn browser_go_parent(&mut self) {
        let Some(parent) = self.browser.cwd().parent().map(Path::to_path_buf) else {
            return;
        };
        if self.browser.navigate_to(&parent) {
            self.browser_scroll_pending = true;
        } else {
            let prefix = self.i18n.t("msg.open_failed").into_owned();
            self.flash_text(format!("{prefix}：{}", parent.display()));
        }
    }

    fn activate_browser_entry(&mut self, index: usize) {
        let Some(entry) = self.browser.entries().get(index).cloned() else {
            return;
        };
        match entry {
            Entry::Dir { path, .. } => {
                if self.browser.navigate_to(&path) {
                    self.browser_scroll_pending = true;
                } else {
                    let prefix = self.i18n.t("msg.open_failed").into_owned();
                    self.flash_text(format!("{prefix}：{}", path.display()));
                }
            }
            Entry::File { path, .. } => self.add_and_play(&path),
        }
    }

    fn open_add_dialog(
        &mut self,
        mode: tuneux_commonx::file_picker::FilePickerMode,
        replace: bool,
    ) {
        let initial = self.browser.cwd().to_path_buf();
        self.add_dialog = Some(add_dialog::AddDialog::open(&initial, mode));
        self.add_dialog_replace = replace;
    }

    fn reset_playlist_runtime(&mut self) {
        self.scan_pool.reset();
        self.stop();
        self.playlist = PlaylistCore::new_random();
        self.current = None;
        self.active_cue = None;
        self.resume_pending = false;
        self.playlist_sel = 0;
        self.collapsed_albums.clear();
        self.playlist_filter.clear();
        self.play_after_scan = false;
        self.position = 0.0;
        self.duration = 0.0;
        self.track_envelope.fill(0.0);
    }

    fn reset_for_open(&mut self) {
        self.open_rollback = Some(OpenRollback {
            items: self.playlist.items().to_vec(),
            sources: self.playlist_sources.clone(),
            current: self.current.clone(),
            selected: self.playlist_sel,
            collapsed_albums: self.collapsed_albums.clone(),
            filter: self.playlist_filter.clone(),
            position: self.position,
            duration: self.duration,
            active_cue: self.active_cue.clone(),
        });
        self.reset_playlist_runtime();
        self.playlist_sources.clear();
        self.play_after_scan = true;
    }

    fn remember_recent_file(&mut self, path: &Path) {
        tuneux_commonx::recent::push_recent(&mut self.cfg.recent_files, path.to_path_buf());
        config::save(&self.cfg);
    }

    fn remember_recent_folder(&mut self, path: &Path) {
        tuneux_commonx::recent::push_recent(&mut self.cfg.recent_folders, path.to_path_buf());
        config::save(&self.cfg);
    }

    fn remember_recent_playlist(&mut self, name: &str) {
        self.cfg
            .recent_playlist_names
            .retain(|existing| existing != name);
        self.cfg.recent_playlist_names.insert(0, name.to_string());
        self.cfg
            .recent_playlist_names
            .truncate(tuneux_commonx::recent::RECENT_LIMIT);
        config::save(&self.cfg);
    }

    fn add_picked_files(&mut self, paths: Vec<PathBuf>, replace: bool) {
        let total = paths.len();
        let playable: Vec<PathBuf> = paths
            .into_iter()
            .filter(|path| tuneux_mediax::m3u::is_playlist_source_path(path))
            .collect();
        if playable.is_empty() {
            self.flash_text(format!("{}：{total}", self.i18n.t("msg.not_audio")));
            return;
        }
        if replace {
            self.reset_for_open();
        }
        for path in &playable {
            self.remember_recent_file(path);
        }
        let submitted = playable.len();
        for path in playable {
            self.scan_pool.submit(path);
        }
        let skipped = total - submitted;
        self.flash_text(format!(
            "{}：{submitted}，{}：{skipped}",
            self.i18n.t("msg.picker_files_submitted"),
            self.i18n.t("picker.skipped")
        ));
    }

    fn new_playlist(&mut self) {
        tuneux_commonx::confirm::cancel(&mut self.pending_delete_playlist_at);
        self.persist();
        let mut number = self.state.lists.len() + 1;
        let name = loop {
            let candidate = self
                .i18n
                .t("playlist.default_name")
                .replace("{}", &number.to_string());
            if self.state.lists.iter().any(|list| list.name == candidate) {
                number += 1;
            } else {
                break candidate;
            }
        };
        self.state.lists.push(SavedList {
            name: name.clone(),
            ..SavedList::default()
        });
        self.state.active = self.state.lists.len() - 1;
        self.reset_playlist_runtime();
        self.playlist
            .set_shuffle_mode(tuneux_mediax::ShuffleMode::Off);
        self.playlist.set_shuffle_scope(None);
        self.cfg.shuffle_mode = tuneux_mediax::ShuffleMode::Off.as_str().to_string();
        self.refresh_preload();
        self.playlist_sources.clear();
        self.remember_recent_playlist(&name);
        let _ = config::save_state(&self.state);
        self.flash_text(format!("{}：{name}", self.i18n.t("playlist.created")));
    }

    /// 切换到列表 `index`：先把当前列表的运行态存回，再载入目标列表。
    fn switch_playlist(&mut self, index: usize) {
        self.persist();
        tuneux_commonx::confirm::cancel(&mut self.pending_delete_playlist_at);
        self.load_playlist(index);
    }

    /// 载入列表 `index` 为当前列表（不先把运行态存回旧列表）。
    ///
    /// 与 [`Self::switch_playlist`] 的区别只有一个「保存」：删除列表后调用——
    /// 被删列表的运行态不该存进任何地方，而此时活动下标已指向相邻列表。
    fn load_playlist(&mut self, index: usize) {
        let Some(list) = self.state.lists.get(index).cloned() else {
            return;
        };
        self.state.active = index;
        self.reset_playlist_runtime();
        self.playlist.add_many(list.items.clone());
        self.playlist.set_shuffle_mode(list.shuffle_mode());
        self.playlist.set_shuffle_scope(None);
        self.cfg.shuffle_mode = if list.scoped_random.is_empty() {
            list.shuffle_mode().as_str().to_string()
        } else {
            list.scoped_random.clone()
        };
        self.refresh_preload();
        self.playlist_sources = list.source_dirs.clone();
        self.current = list.current.clone().filter(|path| path.exists());
        if let Some(path) = &self.current {
            let cue_want = list.current_cue;
            let selected = self.playlist.items().iter().position(|item| {
                &item.path == path && item.cue.as_ref().map(|cue| cue.index) == cue_want
            });
            if let Some(selected) = selected {
                self.playlist.set_current(selected);
                self.playlist_sel = selected;
                self.resume_pending = true;
                self.active_cue =
                    self.playlist.items()[selected]
                        .cue
                        .as_ref()
                        .map(|cue| ActiveCue {
                            start: cue.start_ms as f64 / 1000.0,
                            end: cue.end_ms.map(|ms| ms as f64 / 1000.0),
                            file_duration: None,
                            title: cue.title.clone(),
                            performer: cue.performer.clone(),
                        });
            }
        }
        self.remember_recent_playlist(&list.name);
        let _ = config::save_state(&self.state);
        self.flash_text(format!(
            "{}：{}",
            self.i18n.t("playlist.switched"),
            list.name
        ));
    }

    /// 复制当前播放列表：先把运行态存回（复制的是最新内容），副本名加序号、
    /// 插在原列表之后；**不切换**（切不切到副本由用户在「最近播放列表」里选）。
    fn duplicate_playlist(&mut self) {
        tuneux_commonx::confirm::cancel(&mut self.pending_delete_playlist_at);
        self.persist();
        let active = self.state.active;
        let Some(copy) = self.state.duplicate_list(active) else {
            return;
        };
        let name = self
            .state
            .lists
            .get(copy)
            .map(|list| list.name.clone())
            .unwrap_or_default();
        let _ = config::save_state(&self.state);
        self.flash_text(format!("{}：{name}", self.i18n.t("playlist.duplicated")));
    }

    /// 删除当前播放列表：两次确认（5 秒内再次执行才删，与清空播放列表同口径）；
    /// 至少保留一个。删的是正在播放的列表时播放随之停止（载入相邻列表会重置
    /// 运行态），之后切到前一个列表（原是第一个则切到新的第一个）。
    fn delete_playlist(&mut self) {
        if self.state.lists.len() <= 1 {
            tuneux_commonx::confirm::cancel(&mut self.pending_delete_playlist_at);
            self.flash("playlist.last_list");
            return;
        }
        let step =
            tuneux_commonx::confirm::two_step(&mut self.pending_delete_playlist_at, Instant::now());
        if step == tuneux_commonx::confirm::ConfirmStep::Armed {
            self.flash("msg.delete_playlist_confirm");
            return;
        }
        let active = self.state.active;
        let name = self
            .state
            .lists
            .get(active)
            .map(|list| list.name.clone())
            .unwrap_or_default();
        // 不保存被删列表的运行态：remove_list 之后活动下标已指向相邻列表。
        if !self.state.remove_list(active) {
            return;
        }
        self.load_playlist(self.state.active);
        self.flash_text(format!("{}：{name}", self.i18n.t("playlist.deleted")));
    }

    fn rename_playlist(&mut self, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        tuneux_commonx::confirm::cancel(&mut self.pending_delete_playlist_at);
        let active = self.state.active;
        if self
            .state
            .lists
            .iter()
            .enumerate()
            .any(|(index, list)| index != active && list.name == name)
        {
            self.flash("playlist.duplicate_name");
            return;
        }
        self.persist();
        if let Some(list) = self.state.lists.get_mut(active) {
            list.name = name.to_string();
        }
        self.remember_recent_playlist(name);
        let _ = config::save_state(&self.state);
        self.flash_text(format!("{}：{name}", self.i18n.t("playlist.renamed")));
    }

    fn rescan_playlist_sources(&mut self) {
        let sources = self.playlist_sources.clone();
        if sources.is_empty() {
            self.flash("playlist.no_sources");
            return;
        }
        for path in sources {
            self.scan_pool.submit(path);
        }
        self.flash_text(format!(
            "{}：{}",
            self.i18n.t("playlist.rescan_started"),
            self.playlist_sources.len()
        ));
    }

    fn remove_missing_paths(&mut self) {
        let mut removed = 0;
        for index in (0..self.playlist.len()).rev() {
            if self
                .playlist
                .items()
                .get(index)
                .is_some_and(|item| !item.path.exists())
            {
                self.remove_at(index);
                removed += 1;
            }
        }
        if removed == 0 {
            self.flash("playlist.no_missing");
        } else {
            self.flash_text(format!(
                "{}：{removed}",
                self.i18n.t("playlist.missing_removed")
            ));
        }
    }

    fn add_selected_browser(&mut self) {
        let Some(entry) = self.browser.current().cloned() else {
            self.flash("msg.empty_selection");
            return;
        };
        // 与 fx 同口径：选中文件 → 加文件（CUE/M3U 展开）；选中目录 →
        // 递归加入目录下全部音频（此前目录分支缺失，按 a 无任何反应）。
        match entry {
            Entry::File { path, .. } => self.add_path(&path),
            Entry::Dir { path, .. } => self.add_dir_recursive(&path),
        }
    }

    /// 加入一个文件（CUE 展开、去重）并提示结果。快捷键 a / 右键「加入」/
    /// 拖拽落地共用同一口径。
    fn add_path(&mut self, path: &Path) {
        if tuneux_mediax::m3u::is_playlist_source_path(path) {
            self.remember_recent_file(path);
        }
        if tuneux_commonx::fs_browser::is_m3u_file(path) {
            let result = self.import_m3u(path, false);
            self.report_m3u_result(result);
            return;
        }
        let (items, skipped, _audio_path) = self.expand_items(path);
        if items.is_empty() {
            self.flash("msg.cue_invalid");
            return;
        }
        let added = self.add_items(items);
        if skipped > 0 {
            let prefix = self.i18n.t("msg.cue_skipped").into_owned();
            self.flash_text(format!("{prefix}：{skipped}"));
        } else if added > 0 {
            self.flash("msg.added");
        } else {
            self.flash("msg.already_added");
        }
    }

    /// 后台递归加入目录；遍历、CUE/M3U 展开与标签读取均不在 UI 线程执行。
    fn add_dir_recursive(&mut self, path: &Path) {
        self.remember_recent_folder(path);
        if !self.playlist_sources.contains(&path.to_path_buf()) {
            self.playlist_sources.push(path.to_path_buf());
        }
        let prefix = self.i18n.t("msg.scan_dir").into_owned();
        self.flash_text(format!("{prefix}：{}", path.display()));
        self.scan_pool.submit(path.to_path_buf());
    }

    /// 移除指定下标（右键「移除」）；移除的是当前播放项则停播。
    fn remove_at(&mut self, index: usize) {
        if index >= self.playlist.len() {
            return;
        }
        // 用「当前播放条目下标」判定，CUE 同文件多分轨不会误停。
        let removed_current = self.playlist.current_index() == Some(index);
        if self.playlist.remove(index) {
            if index < self.playlist_sel {
                self.playlist_sel = self.playlist_sel.saturating_sub(1);
            }
            self.playlist_sel = self.playlist_sel.min(self.playlist.len().saturating_sub(1));
            if removed_current {
                self.stop();
                self.current = None;
                self.resume_pending = false;
            }
            self.refresh_preload();
        }
    }

    /// 执行浏览器右键菜单动作（绘制后统一调用）。
    fn apply_browser_ctx(&mut self, action: BrowserCtx) {
        match action {
            BrowserCtx::Add(path) => self.add_path(&path),
            BrowserCtx::AddPlay(path) => self.add_and_play(&path),
            BrowserCtx::EnterDir(path) => {
                if !self.browser.navigate_to(&path) {
                    let prefix = self.i18n.t("msg.open_failed").into_owned();
                    self.flash_text(format!("{prefix}：{}", path.display()));
                }
            }
            BrowserCtx::AddDir(path) => self.add_dir_recursive(&path),
        }
    }

    /// 执行播放列表右键菜单动作（绘制后统一调用）。
    fn apply_playlist_ctx(&mut self, action: PlaylistCtx) {
        match action {
            PlaylistCtx::Play(index) => self.play_index(index),
            PlaylistCtx::Remove(index) => self.remove_at(index),
        }
    }

    /// 拖拽落地：目录递归加入，文件按 CUE 展开加入。
    fn add_dropped(&mut self, entry: DragEntry) {
        if entry.is_dir {
            self.add_dir_recursive(&entry.path);
        } else {
            self.add_path(&entry.path);
        }
    }

    fn set_volume(&mut self, volume: f32) {
        let volume = volume.clamp(0.0, 1.0);
        self.cfg.volume = volume;
        if let Some(engine) = &self.engine {
            engine.send(AudioCmd::SetVolume(volume));
        }
    }

    fn toggle_play(&mut self) {
        if self.engine.is_none() {
            self.flash("msg.engine_unavailable");
            return;
        }
        // 播放列表非空但尚未装载当前曲（例如重启后从未起播）：直接起播选中项，
        // 不能对空闲引擎发 Resume（会显示播放中却无声）。
        if self.current.is_none() && !self.playlist.is_empty() {
            let index = self.playlist_sel.min(self.playlist.len() - 1);
            self.play_index(index);
            return;
        }
        let Some(engine) = &self.engine else {
            return;
        };
        let cue = self
            .playlist
            .current_index()
            .and_then(|index| self.playlist.items().get(index))
            .and_then(|item| item.cue.as_ref());
        // 末尾判定必须用绝对时间轴：engine.duration() 在区间播放下是区间长度，
        // 与绝对坐标的 engine.position() 量纲不同（末轨无 end_ms 时误判「已到末尾」）。
        let end_secs = self
            .active_cue
            .as_ref()
            .and_then(|cue| cue.end)
            .or_else(|| self.active_cue.as_ref().and_then(|cue| cue.file_duration))
            .unwrap_or(0.0);
        let at_end = self.resume_pending
            || engine.at_eof()
            || (end_secs > 0.0 && engine.position() >= end_secs - 0.1);
        match tuneux_mediax::toggle_decision(engine.is_playing(), at_end, cue) {
            tuneux_mediax::PlaybackDecision::Pause => {
                if self.active_cue.is_none() {
                    if let Some(path) = &self.current {
                        self.state.save_position(path, engine.position());
                    }
                }
                engine.send(AudioCmd::Pause);
                self.playing = false;
            }
            tuneux_mediax::PlaybackDecision::Resume => {
                engine.send(AudioCmd::Resume);
                self.playing = true;
            }
            tuneux_mediax::PlaybackDecision::Play
            | tuneux_mediax::PlaybackDecision::PlayRange { .. } => {
                let index = self
                    .playlist
                    .current_index()
                    .unwrap_or(self.playlist_sel)
                    .min(self.playlist.len().saturating_sub(1));
                if self.playlist.is_empty() {
                    self.flash("msg.empty_selection");
                } else {
                    self.play_index(index);
                }
            }
            _ => {}
        }
    }

    fn stop(&mut self) {
        if let Some(engine) = &self.engine {
            if self.active_cue.is_none() {
                if let Some(path) = &self.current {
                    self.state.save_position(path, engine.position());
                }
            }
            engine.send(AudioCmd::Stop);
            engine.send(AudioCmd::PreloadNext(None));
        }
        self.playing = false;
        self.position = 0.0;
        self.duration = 0.0;
        self.progress_drag_ratio = None;
        self.active_cue = None;
        self.resume_pending = self.current.is_some();
        self.spectrum_peaks.reset();
        self.vu_peak_left = 0.0;
        self.vu_peak_right = 0.0;
    }

    fn seek_by(&mut self, delta: f64) {
        if self.duration <= 0.0 {
            return;
        }
        self.seek_to(self.position + delta);
    }

    /// 定位到分轨内目标秒（已含 CUE 起点换算；目标越界时钳制）。
    fn seek_to(&mut self, target: f64) {
        if self.duration <= 0.0 {
            return;
        }
        let target = target.clamp(0.0, self.duration);
        let absolute = target + self.active_cue.as_ref().map_or(0.0, |cue| cue.start);
        if let Some(engine) = &self.engine {
            engine.send(AudioCmd::Seek(absolute));
            self.position = target;
        }
    }

    fn remove_selected(&mut self) {
        if self.playlist.is_empty() {
            return;
        }
        let index = self.playlist_sel.min(self.playlist.len() - 1);
        self.remove_at(index);
    }

    fn clear_playlist(&mut self) {
        self.scan_pool.reset();
        self.playlist_sources.clear();
        self.play_after_scan = false;
        self.open_rollback = None;
        self.playlist.clear();
        self.pending_clear_at = None;
        self.playlist_sel = 0;
        self.stop();
        self.current = None;
        self.resume_pending = false;
        self.metadata_cache.clear();
    }

    fn request_clear_playlist(&mut self) {
        if self
            .pending_clear_at
            .is_some_and(|at| at.elapsed() >= Duration::from_secs(5))
        {
            self.pending_clear_at = None;
        }
        if self.pending_clear_at.is_some() {
            self.clear_playlist();
            self.pending_clear_at = None;
            self.flash("msg.cleared");
        } else if !self.playlist.is_empty() {
            self.pending_clear_at = Some(Instant::now());
            self.flash("msg.clear_confirm");
        }
    }

    /// 启动浏览器递归后台搜索（代次防陈旧结果覆盖新查询）。
    fn start_browser_search(&mut self) {
        self.browser_search.generation = self.browser_search.generation.wrapping_add(1);
        let generation = self.browser_search.generation;
        let cwd = self.browser.cwd().to_path_buf();
        let query = self.browser_search.query.trim().to_lowercase();
        let (tx, rx) = bounded(1);
        std::thread::spawn(move || {
            let (entries, truncated) = collect_recursive_entries(
                &cwd,
                FsBrowserConfig {
                    audio_exts: KNOWN_AUDIO_EXTS,
                },
            );
            let entries = entries
                .into_iter()
                .filter(|entry| entry_matches_query(entry, &query))
                .collect::<Vec<_>>();
            let _ = tx.send((generation, entries, truncated));
        });
        self.browser_search.results.clear();
        self.browser_search.selected = 0;
        self.browser_search.truncated = false;
        self.browser_search.job = Some(SearchJob { rx });
        self.search_debounce = None;
    }

    /// 轮询后台搜索结果（只接受代次匹配的结果）。
    fn poll_browser_search(&mut self) {
        let Some(job) = &self.browser_search.job else {
            return;
        };
        match job.rx.try_recv() {
            Ok((generation, entries, truncated))
                if generation == self.browser_search.generation =>
            {
                self.browser_search.results = entries;
                self.browser_search.selected = 0;
                self.browser_search.truncated = truncated;
                self.browser_search.job = None;
            }
            Ok(_) | Err(crossbeam_channel::TryRecvError::Empty) => {}
            Err(crossbeam_channel::TryRecvError::Disconnected) => {
                self.browser_search.job = None;
            }
        }
    }

    /// 激活搜索结果条目（目录进入 / 文件加入并播放），并清空搜索态。
    fn activate_browser_search_result(&mut self, index: usize) {
        let Some(entry) = self.browser_search.results.get(index).cloned() else {
            return;
        };
        self.browser_search.query.clear();
        self.browser_search.results.clear();
        self.browser_search.job = None;
        match entry {
            Entry::Dir { path, .. } => {
                let _ = self.browser.navigate_to(&path);
            }
            Entry::File { path, .. } => self.add_and_play(&path),
        }
    }

    /// 播放列表过滤结果的真实下标（保持插入序）。
    fn playlist_filtered_indices(&self) -> Vec<usize> {
        let filter = self.playlist_filter.trim().to_lowercase();
        self.playlist
            .items()
            .iter()
            .enumerate()
            .filter(|(_, item)| playlist_matches(&filter, item))
            .map(|(index, _)| index)
            .collect()
    }

    /// 播放列表当前实际可见的曲目下标（含专辑组头过滤与折叠规则），保持显示序。
    fn visible_playlist_track_indices(&self) -> Vec<usize> {
        let filter_active = !self.playlist_filter.trim().is_empty();
        let view = if filter_active {
            tuneux_mediax::PlaylistView::Flat
        } else {
            self.cfg.playlist_view
        };
        let mut rows = playlist_rows::visible_rows(
            playlist_rows::display_rows(&self.playlist, view),
            &self.collapsed_albums,
        );
        if filter_active {
            let keep: HashSet<usize> = self.playlist_filtered_indices().into_iter().collect();
            rows.retain(|row| match row {
                PlaylistRow::Track { item_index } => keep.contains(item_index),
                PlaylistRow::AlbumHeader { .. } => false,
            });
        }
        rows.into_iter()
            .filter_map(|row| match row {
                PlaylistRow::Track { item_index } => Some(item_index),
                PlaylistRow::AlbumHeader { .. } => None,
            })
            .collect()
    }

    /// 在当前可见（过滤 / 折叠后）的播放列表行内移动选中，正负定方向。
    fn move_playlist_selection(&mut self, delta: i32) {
        let visible = self.visible_playlist_track_indices();
        if visible.is_empty() {
            return;
        }
        let step = delta.signum();
        let steps = delta.unsigned_abs() as usize;
        let mut current = visible.iter().position(|&index| index == self.playlist_sel);
        for _ in 0..steps {
            let next = match current {
                Some(pos) => {
                    let pos = pos as i64 + i64::from(step);
                    if pos < 0 || pos >= visible.len() as i64 {
                        current.map(|pos| pos as i64).unwrap_or(0) as usize
                    } else {
                        pos as usize
                    }
                }
                None => {
                    if step < 0 {
                        visible.len() - 1
                    } else {
                        0
                    }
                }
            };
            current = Some(next);
        }
        if let Some(pos) = current {
            self.playlist_sel = visible[pos];
            self.playlist_scroll_pending = true;
        }
    }

    /// 轮询系统媒体键：启用时回灌播放状态/标题并分派事件；禁用时保持监听句柄但不动作。
    fn poll_media_keys(&mut self) {
        if !self.cfg.media_keys_enabled {
            return;
        }
        let events = {
            let Some(handle) = &self.media_keys else {
                return;
            };
            if let Some(playing) = &handle.playing {
                playing.store(self.playing, Ordering::Relaxed);
            }
            if let Some(title) = &handle.title {
                if let Ok(mut guard) = title.lock() {
                    *guard = self
                        .active_cue
                        .as_ref()
                        .map(|cue| cue.title.clone())
                        .or_else(|| {
                            self.current
                                .as_ref()
                                .and_then(|path| path.file_name())
                                .map(|name| name.to_string_lossy().into_owned())
                        })
                        .unwrap_or_default();
                }
            }
            drain_media_key_events(&handle.rx, MEDIA_KEY_DRAIN_LIMIT)
        };
        for event in events {
            self.apply_action_name(event.action());
        }
    }

    /// 按键位动作名执行（自定义键位与媒体键共用）。
    fn apply_action_name(&mut self, name: &str) {
        match name {
            "toggle_play" => self.toggle_play(),
            "next" => {
                self.next_track();
            }
            "prev" => {
                self.prev_track();
            }
            "volume_up" => self.set_volume(self.cfg.volume + 0.05),
            "volume_down" => self.set_volume(self.cfg.volume - 0.05),
            "cycle_repeat" => self.cycle_repeat(),
            "toggle_shuffle" => self.toggle_shuffle(),
            "toggle_browser" => self.show_left_view(LeftView::Browser),
            "toggle_cover" | "cycle_cover" => self.show_left_view(self.view.left.cycle()),
            "toggle_lyrics" => self.toggle_lyrics_view(),
            "cycle_spectrum" | "cycle_visual" => self.view.spectrum = self.view.spectrum.next(),
            "cycle_medium" => self.cycle_medium(),
            "toggle_group_view" => self.toggle_group_view(),
            _ => {}
        }
    }

    fn cycle_repeat(&mut self) {
        self.cfg.repeat = self.cfg.repeat.next();
        self.refresh_preload();
        config::save(&self.cfg);
    }

    fn toggle_shuffle(&mut self) {
        let mode = self.playlist.shuffle_mode().next();
        self.playlist.set_shuffle_mode(mode);
        self.playlist.set_shuffle_scope(None);
        self.cfg.shuffle_mode = mode.as_str().to_string();
        self.refresh_preload();
        config::save(&self.cfg);
    }

    /// g 键：分组 ↔ 平铺切换（持久化；序号口径随视图切换）。
    fn toggle_group_view(&mut self) {
        self.cfg.playlist_view = match self.cfg.playlist_view {
            tuneux_mediax::PlaylistView::ByAlbum => tuneux_mediax::PlaylistView::Flat,
            tuneux_mediax::PlaylistView::Flat => tuneux_mediax::PlaylistView::ByAlbum,
        };
        config::save(&self.cfg);
    }

    fn toggle_replay_gain(&mut self) {
        self.cfg.replay_gain = !self.cfg.replay_gain;
        if let Some(engine) = &self.engine {
            engine.set_replay_gain_enabled(self.cfg.replay_gain);
        }
        let state = if self.cfg.replay_gain {
            self.i18n.t("msg.rg_on")
        } else {
            self.i18n.t("msg.rg_off")
        };
        self.flash_text(format!("{}：{state}", self.i18n.t("msg.rg_state")));
        config::save(&self.cfg);
    }

    fn cycle_medium(&mut self) {
        let all = PlaybackMedium::ALL;
        let current = self
            .cfg
            .playback_medium
            .parse()
            .unwrap_or(PlaybackMedium::None);
        let index = all
            .iter()
            .position(|medium| *medium == current)
            .unwrap_or(0);
        let next = all[(index + 1) % all.len()];
        self.apply_medium(next);
    }

    fn apply_medium(&mut self, medium: PlaybackMedium) {
        self.cfg.playback_medium = medium.as_str().to_string();
        if let Some(engine) = &self.engine {
            engine.set_medium(medium);
        }
        self.flash_text(format!(
            "{}：{}",
            self.i18n.t("msg.medium"),
            self.i18n.t(medium_label(medium))
        ));
        config::save(&self.cfg);
    }

    /// 执行命令模式输入。
    fn execute_command(&mut self, ctx: &egui::Context, input: &str) {
        match command::parse(input) {
            Ok(Command::Quit) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Ok(Command::Volume(volume)) => self.set_volume(volume),
            Ok(Command::Repeat(mode)) => {
                self.cfg.repeat = mode;
                self.refresh_preload();
                config::save(&self.cfg);
            }
            Ok(Command::Shuffle(mode)) => {
                self.playlist.set_shuffle_mode(mode);
                self.playlist.set_shuffle_scope(None);
                self.cfg.shuffle_mode = mode.as_str().to_string();
                self.refresh_preload();
                config::save(&self.cfg);
            }
            Ok(Command::Clear) => self.clear_playlist(),
            Ok(Command::About) => self.about_open = true,
            Ok(Command::Help) => {
                let text = format!(
                    "{}：{}",
                    self.i18n.t("command.help_title").into_owned(),
                    command::HELP
                );
                self.flash_text(text);
            }
            Ok(Command::SaveM3u(path)) => {
                let mut paths = Vec::new();
                for item in self.playlist.items() {
                    if !paths.contains(&item.path) {
                        paths.push(item.path.clone());
                    }
                }
                let (content, skipped) = m3u::serialize_with_report(&paths);
                match std::fs::write(&path, content) {
                    Ok(()) => {
                        let mut message = self.i18n.t("msg.m3u_saved").into_owned();
                        if skipped > 0 {
                            let suffix = self
                                .i18n
                                .t("msg.m3u_skipped")
                                .replace("{}", &skipped.to_string());
                            message = format!("{message}（{suffix}）");
                        }
                        self.flash_text(message);
                    }
                    Err(error) => {
                        let prefix = self.i18n.t("msg.save_failed").into_owned();
                        self.flash_text(format!("{prefix}：{error}"));
                    }
                }
            }
            Ok(Command::LoadM3u(path)) => self.replace_playlist_m3u(&path),
            Err(message) => self.flash_text(message),
        }
    }

    fn toggle_media_keys(&mut self) {
        self.cfg.media_keys_enabled = !self.cfg.media_keys_enabled;
        if self.cfg.media_keys_enabled {
            if self.media_keys.is_none() {
                self.media_keys =
                    spawn_media_key_listener("org.mpris.MediaPlayer2.tuneux-max", "tuneux-max");
            }
            self.flash("msg.media_keys_on");
        } else {
            // 监听线程没有停止通道：句柄常驻，开关只关闭事件分派。
            // 丢弃句柄后重开会累积系统钩子或造成 MPRIS 注册竞争。
            self.flash("msg.media_keys_off");
        }
        config::save(&self.cfg);
    }

    /// 当前应生效的皮肤：与 fx 同名同序，未知项或缺件时回落内置藏青。
    fn configured_skin(&self) -> theme::Skin {
        if self.cfg.skin.is_empty() || self.cfg.skin == "终端原生" {
            return theme::Skin::named("终端原生");
        }
        if self.cfg.skin == theme::NAVY_NAME {
            return theme::Skin::navy();
        }
        self.plugins
            .skins
            .iter()
            .find(|loaded| loaded.name == self.cfg.skin)
            .map(|loaded| loaded.skin.clone())
            .unwrap_or_else(theme::Skin::navy)
    }

    /// max 宿主试验只作用于实际解析到的皮肤，不能污染缺件后的藏青回退。
    fn apply_host_skin_overrides(skin: &mut theme::Skin) {
        match skin.name.as_str() {
            "经典青" => {
                skin.bg = Some(egui::Color32::BLACK);
                skin.band_low = skin.band_mid;
            }
            "深蓝" => {
                skin.menu_bg = Some(egui::Color32::from_rgb(0x00, 0xaa, 0xaa));
                skin.menu_fg = Some(egui::Color32::WHITE);
                skin.dialog_bg = Some(egui::Color32::from_rgb(0xaa, 0xaa, 0xaa));
                skin.dialog_fg = Some(egui::Color32::BLACK);
                skin.playing = Some(egui::Color32::from_rgb(0x55, 0xff, 0x55));
                skin.level_high = Some(egui::Color32::from_rgb(0xff, 0x55, 0x55));
                skin.band_low = Some(egui::Color32::from_rgb(0xff, 0xff, 0x55));
                skin.band_mid = Some(egui::Color32::from_rgb(0xff, 0xff, 0x55));
                skin.band_high = Some(egui::Color32::from_rgb(0xff, 0xff, 0x55));
            }
            "灰白" => theme::configure_stn_graywhite(skin),
            "暗彩" => {
                skin.playing = skin.fg;
                skin.peak = skin.peak.map(|color| color.gamma_multiply(0.78));
            }
            _ => {}
        }
    }

    /// 应用配置记录的皮肤，并按新皮肤即时重建封面纹理。
    fn apply_configured_skin(&mut self, ctx: &egui::Context) {
        if self.cfg.skin.is_empty() || self.cfg.skin == "终端原生" {
            theme::apply(ctx);
        } else {
            let mut skin = self.configured_skin();
            Self::apply_host_skin_overrides(&mut skin);
            theme::apply_skin(ctx, &skin);
        }
        self.refresh_cover_texture(ctx);
    }

    /// 重载全部插件（释放旧槽位后重新验签装载）。
    fn reload_plugins(&mut self, ctx: &egui::Context) {
        if let Some(engine) = &self.engine {
            if let Some(eq) = &self.plugins.eq {
                engine.free_eq_slot(eq.slot);
            }
            if let Some(comp) = &self.plugins.comp {
                engine.free_compressor_slot(comp.slot);
            }
        }
        self.plugins = plugins::load_all(self.engine.as_ref());
        self.visual_index = self
            .visual_index
            .filter(|index| *index < self.plugins.visuals.len());
        self.apply_configured_skin(ctx);
        self.flash("msg.plugins_reloaded");
    }

    /// 选择并应用指定皮肤（按名持久化，重启 / 重载后恢复同一选择）。
    fn select_skin(&mut self, ctx: &egui::Context, name: &str) {
        self.cfg.skin = name.to_string();
        self.apply_configured_skin(ctx);
        config::save(&self.cfg);
    }

    /// 当前可视化插件逐帧 tick（未选 / 频谱隐藏时跳过）。
    fn tick_visual(&mut self) {
        if matches!(
            self.view.spectrum,
            SpectrumView::Hidden | SpectrumView::Vu | SpectrumView::Meter
        ) {
            return;
        }
        let Some(index) = self.visual_index else {
            return;
        };
        let Some(engine) = &self.engine else {
            return;
        };
        let spectrum = engine.spectrum_lr();
        let mut bands = [0.0f32; N_BANDS];
        for (index, band) in bands.iter_mut().enumerate() {
            *band = (spectrum[0][index] + spectrum[1][index]) * 0.5;
        }
        let Some(visual) = self.plugins.visuals.get_mut(index) else {
            return;
        };
        visual.plugin.set_meter(&bands);
        if visual.plugin.call_tick().is_ok() {
            if let Some(text) = visual.plugin.read_visual() {
                self.visual_text = text;
            }
        }
    }

    /// 均衡器面板（引擎槽位直控；插件只负责装载验签与默认参数）。
    fn draw_eq_dialog(&mut self, ctx: &egui::Context) {
        if !self.eq_open {
            return;
        }
        let palette = Palette::current(ctx);
        let i18n = &self.i18n;
        let engine = self.engine.as_ref();
        let slot = self.plugins.eq.as_ref().map(|plugin| plugin.slot);
        let mut close = false;
        let shown = ui::dialog::dialog(i18n.t("panel.eq").into_owned())
            .collapsible(false)
            .min_width(520.0)
            .show(ctx, |ui| {
                let Some(engine) = engine else {
                    ui.label(i18n.t("msg.engine_unavailable").into_owned());
                    return;
                };
                let Some(slot) = slot else {
                    ui.label(i18n.t("plugin.none").into_owned());
                    return;
                };
                let slots = engine.eq_slots();
                let Some(params) = slots.get(slot as usize) else {
                    ui.label(i18n.t("plugin.none").into_owned());
                    return;
                };
                for band in 0..EQ_BANDS {
                    let frequency = EQ_FREQS.get(band).copied().unwrap_or(0.0);
                    let mut gain = params.band(band);
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(format!("{frequency:>6.0} Hz"))
                                .monospace()
                                .color(palette.dim),
                        );
                        let slider = egui::Slider::new(&mut gain, EQ_GAIN_MIN_DB..=EQ_GAIN_MAX_DB);
                        if ui.add(slider).changed() {
                            engine.set_eq_band(slot, band as u32, gain);
                        }
                    });
                }
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button(i18n.t("eq.reset").into_owned()).clicked() {
                        for band in 0..EQ_BANDS {
                            engine.set_eq_band(slot, band as u32, 0.0);
                        }
                    }
                    let enabled = params.enabled();
                    if ui.button(i18n.t("eq.bypass").into_owned()).clicked() {
                        engine.set_eq_enabled(slot, !enabled);
                    }
                    if ui.button(i18n.t("common.close").into_owned()).clicked() {
                        close = true;
                    }
                });
            });
        if shown.is_none() || close || ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.eq_open = false;
        }
    }

    /// 压缩器面板（引擎槽位直控）。
    fn draw_comp_dialog(&mut self, ctx: &egui::Context) {
        if !self.comp_open {
            return;
        }
        let i18n = &self.i18n;
        let engine = self.engine.as_ref();
        let slot = self.plugins.comp.as_ref().map(|plugin| plugin.slot);
        let mut close = false;
        let shown = ui::dialog::dialog(i18n.t("panel.compressor").into_owned())
            .collapsible(false)
            .min_width(420.0)
            .show(ctx, |ui| {
                let Some(engine) = engine else {
                    ui.label(i18n.t("msg.engine_unavailable").into_owned());
                    return;
                };
                let Some(slot) = slot else {
                    ui.label(i18n.t("plugin.none").into_owned());
                    return;
                };
                let slots = engine.compressor_slots();
                let Some(params) = slots.get(slot as usize) else {
                    ui.label(i18n.t("plugin.none").into_owned());
                    return;
                };
                let mut threshold = params.threshold();
                if ui
                    .add(
                        egui::Slider::new(
                            &mut threshold,
                            tuneux_corex::COMP_THRESHOLD_MIN_DB
                                ..=tuneux_corex::COMP_THRESHOLD_MAX_DB,
                        )
                        .text(i18n.t("comp.threshold").into_owned()),
                    )
                    .changed()
                {
                    params.set_threshold(threshold);
                }
                let mut ratio = params.ratio();
                if ui
                    .add(
                        egui::Slider::new(
                            &mut ratio,
                            tuneux_corex::COMP_RATIO_MIN..=tuneux_corex::COMP_RATIO_MAX,
                        )
                        .text(i18n.t("comp.ratio").into_owned()),
                    )
                    .changed()
                {
                    params.set_ratio(ratio);
                }
                let mut attack = params.attack_ms();
                if ui
                    .add(
                        egui::Slider::new(
                            &mut attack,
                            tuneux_corex::COMP_ATTACK_MIN_MS..=tuneux_corex::COMP_ATTACK_MAX_MS,
                        )
                        .text(i18n.t("comp.attack").into_owned()),
                    )
                    .changed()
                {
                    params.set_attack_ms(attack);
                }
                let mut release = params.release_ms();
                if ui
                    .add(
                        egui::Slider::new(
                            &mut release,
                            tuneux_corex::COMP_RELEASE_MIN_MS..=tuneux_corex::COMP_RELEASE_MAX_MS,
                        )
                        .text(i18n.t("comp.release").into_owned()),
                    )
                    .changed()
                {
                    params.set_release_ms(release);
                }
                let mut makeup = params.makeup();
                if ui
                    .add(
                        egui::Slider::new(
                            &mut makeup,
                            tuneux_corex::COMP_MAKEUP_MIN_DB..=tuneux_corex::COMP_MAKEUP_MAX_DB,
                        )
                        .text(i18n.t("comp.makeup").into_owned()),
                    )
                    .changed()
                {
                    params.set_makeup(makeup);
                }
                ui.separator();
                ui.horizontal(|ui| {
                    let enabled = params.enabled();
                    if ui.button(i18n.t("comp.enabled").into_owned()).clicked() {
                        params.set_enabled(!enabled);
                    }
                    if ui.button(i18n.t("common.close").into_owned()).clicked() {
                        close = true;
                    }
                });
            });
        if shown.is_none() || close || ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.comp_open = false;
        }
    }

    fn draw_add_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.add_dialog.as_mut() else {
            return;
        };
        match dialog.show(ctx, &self.i18n) {
            add_dialog::Outcome::Pending => {}
            add_dialog::Outcome::Closed => self.add_dialog = None,
            add_dialog::Outcome::Selected(selection) => {
                self.add_dialog = None;
                let replace = self.add_dialog_replace;
                match selection {
                    tuneux_commonx::file_picker::FilePickerSelection::Files(paths) => {
                        if let Some(parent) = paths.first().and_then(|path| path.parent()) {
                            self.cfg.last_dir = Some(parent.to_path_buf());
                        }
                        self.add_picked_files(paths, replace);
                    }
                    tuneux_commonx::file_picker::FilePickerSelection::Folder(path) => {
                        self.cfg.last_dir = Some(path.clone());
                        if replace {
                            self.reset_for_open();
                        }
                        self.add_dir_recursive(&path);
                    }
                }
            }
        }
    }

    fn draw_menu_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.menu_dialog.as_mut() else {
            return;
        };
        let mut playlists: Vec<(String, usize)> = Vec::new();
        for name in &self.cfg.recent_playlist_names {
            if let Some((index, list)) = self
                .state
                .lists
                .iter()
                .enumerate()
                .find(|(_, list)| &list.name == name)
            {
                if !playlists.iter().any(|(_, existing)| *existing == index) {
                    playlists.push((list.name.clone(), index));
                }
            }
        }
        for (index, list) in self.state.lists.iter().enumerate() {
            if !playlists.iter().any(|(_, existing)| *existing == index) {
                playlists.push((list.name.clone(), index));
            }
        }
        let outcome = dialog.show(
            ctx,
            &self.i18n,
            &self.cfg.recent_files,
            &self.cfg.recent_folders,
            &playlists,
            self.state.active,
        );
        match outcome {
            menu_dialogs::Outcome::Pending => {}
            menu_dialogs::Outcome::Closed => self.menu_dialog = None,
            menu_dialogs::Outcome::Selected(selection) => {
                self.menu_dialog = None;
                match selection {
                    menu_dialogs::Selection::File(path) => {
                        if path.exists() {
                            self.add_picked_files(vec![path], false);
                        } else {
                            self.flash("msg.open_failed");
                        }
                    }
                    menu_dialogs::Selection::Folder(path) => {
                        if path.exists() {
                            self.add_dir_recursive(&path);
                        } else {
                            self.flash("msg.open_failed");
                        }
                    }
                    menu_dialogs::Selection::Playlist(index) => self.switch_playlist(index),
                    menu_dialogs::Selection::Rename(name) => self.rename_playlist(&name),
                }
            }
        }
    }

    /// 书签列表：鼠标选择/双击跳转，或用方向键、Enter、D/Delete 操作。
    fn draw_bookmarks_dialog(&mut self, ctx: &egui::Context) {
        if !self.bookmarks_open {
            return;
        }
        let i18n = &self.i18n;
        let bookmarks = &self.state.bookmarks.items;
        let mut selected = self.bookmark_sel;
        let mut close = false;
        let mut jump = None;
        let mut remove = None;
        let shown = ui::dialog::dialog(i18n.t("panel.bookmarks").into_owned())
            .collapsible(false)
            .min_width(520.0)
            .show(ctx, |ui| {
                if bookmarks.is_empty() {
                    ui.label(i18n.t("msg.bm_empty").into_owned());
                } else {
                    egui::ScrollArea::vertical()
                        .max_height(420.0)
                        .show(ui, |ui| {
                            for (index, bookmark) in bookmarks.iter().enumerate() {
                                ui.horizontal(|ui| {
                                    let text = format!(
                                        "{} · {} · {}",
                                        bookmark.label,
                                        fmt_time(bookmark.position_secs),
                                        bookmark.path.display()
                                    );
                                    let response = ui.selectable_label(selected == index, text);
                                    if response.clicked() {
                                        selected = index;
                                    }
                                    if response.double_clicked() {
                                        jump = Some(index);
                                    }
                                    if ui.small_button("×").clicked() {
                                        remove = Some(index);
                                    }
                                });
                            }
                        });
                }
                ui.separator();
                ui.label(i18n.t("msg.bm_hint").into_owned());
                if ui.button(i18n.t("common.close").into_owned()).clicked() {
                    close = true;
                }
            });
        self.bookmark_sel = selected;
        if shown.is_none() || close {
            self.bookmarks_open = false;
        }
        if let Some(index) = remove {
            self.remove_bookmark(index);
        }
        if let Some(index) = jump {
            self.jump_bookmark(index);
        }
    }

    /// 插件管理：清单、授予能力、重载入口。
    fn draw_plugins_dialog(&mut self, ctx: &egui::Context) {
        if !self.plugins_open {
            return;
        }
        let i18n = &self.i18n;
        let plugins = &self.plugins;
        let none = i18n.t("plugin.none").into_owned();
        let granted_label = i18n.t("plugin.granted").into_owned();
        let mut close = false;
        let mut reload = false;
        let shown = ui::dialog::dialog(i18n.t("panel.plugins").into_owned())
            .collapsible(false)
            .min_width(460.0)
            .show(ctx, |ui| {
                let mut eq_lines = Vec::new();
                if let Some(plugin) = &plugins.eq {
                    let caps = plugin
                        .granted
                        .iter()
                        .map(|capability| capability.name())
                        .collect::<Vec<_>>()
                        .join(", ");
                    eq_lines.push(format!("{} · {granted_label}: {caps}", plugin.stem));
                }
                plugin_section(ui, i18n.t("plugin.eq").as_ref(), &none, &eq_lines);
                let mut comp_lines = Vec::new();
                if let Some(plugin) = &plugins.comp {
                    let caps = plugin
                        .granted
                        .iter()
                        .map(|capability| capability.name())
                        .collect::<Vec<_>>()
                        .join(", ");
                    comp_lines.push(format!("{} · {granted_label}: {caps}", plugin.stem));
                }
                plugin_section(ui, i18n.t("plugin.compressor").as_ref(), &none, &comp_lines);
                let skins: Vec<String> = plugins
                    .skins
                    .iter()
                    .map(|skin| format!("{} ({})", skin.name, skin.stem))
                    .collect();
                plugin_section(ui, i18n.t("plugin.skins").as_ref(), &none, &skins);
                let visuals: Vec<String> = plugins
                    .visuals
                    .iter()
                    .map(|visual| visual.stem.clone())
                    .collect();
                plugin_section(ui, i18n.t("plugin.visuals").as_ref(), &none, &visuals);
                ui.horizontal(|ui| {
                    if ui
                        .button(i18n.t("menu.reload_plugins").into_owned())
                        .clicked()
                    {
                        reload = true;
                    }
                    if ui.button(i18n.t("common.close").into_owned()).clicked() {
                        close = true;
                    }
                });
            });
        if shown.is_none() || close || ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.plugins_open = false;
        }
        if reload {
            self.reload_plugins(ctx);
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if self.add_dialog.is_some() || self.menu_dialog.is_some() {
            return;
        }
        // 关于弹窗与双 TUI 同口径：任意键盘按下只关闭弹窗，不退出程序或触发其它动作。
        // 按键抬起和鼠标事件不能关闭，否则打开弹窗的按键/菜单点击会在下一帧将其关掉。
        if self.about_open {
            if ctx.input(|input| input.events.iter().any(is_about_close_event)) {
                self.about_open = false;
                self.about_recenter = true;
            }
            return;
        }
        // 命令输入条优先：Enter 执行、Esc 取消，其余按键交给文本输入。
        if self.command_open {
            let enter = ctx.input(|input| input.key_pressed(egui::Key::Enter));
            let escape = ctx.input(|input| input.key_pressed(egui::Key::Escape));
            if escape {
                self.command_open = false;
                self.command_input.clear();
            } else if enter {
                let input = std::mem::take(&mut self.command_input);
                self.command_open = false;
                self.execute_command(ctx, &input);
            }
            return;
        }
        if self.bookmarks_open {
            let count = self.state.bookmarks.items.len();
            if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
                self.bookmarks_open = false;
            } else if ctx.input(|input| input.key_pressed(egui::Key::ArrowUp)) {
                self.bookmark_sel = self.bookmark_sel.saturating_sub(1);
            } else if ctx.input(|input| input.key_pressed(egui::Key::ArrowDown)) {
                self.bookmark_sel = (self.bookmark_sel + 1).min(count.saturating_sub(1));
            } else if ctx.input(|input| input.key_pressed(egui::Key::Enter)) && count > 0 {
                self.jump_bookmark(self.bookmark_sel.min(count - 1));
            } else if ctx.input(|input| {
                input.key_pressed(egui::Key::Delete) || input.key_pressed(egui::Key::D)
            }) && count > 0
            {
                self.remove_bookmark(self.bookmark_sel.min(count - 1));
            }
            return;
        }
        // 文本输入态不触发全局快捷键；搜索框的 Enter 只激活当前结果。
        // 但**空的常驻搜索框**不算输入态：它始终持有焦点，若据此拦截，
        // 所有字母快捷键（a/b/c/l/v…）都会被吞——fx 的搜索框按 `/` 才唤起，
        // max 的常驻搜索框只有在有查询文本或 Esc 时才接管键盘。
        let search_typed = self.browser_search.active();
        // 搜索框持焦（即使查询为空）即视为文本输入态：输入会话由 Esc 结束，
        // 期间不触发全局字母快捷键，避免「输入字符同时触发动作」双响应。
        let search_focused = self.browser_search.input_focus;
        let other_text_input = ctx.wants_keyboard_input() && !self.browser_search.input_focus;
        if (search_typed || search_focused || other_text_input)
            && !ctx.input(|input| input.key_pressed(egui::Key::Escape))
        {
            if self.browser_search.active() && self.browser_search.input_focus {
                if ctx.input(|input| input.key_pressed(egui::Key::Enter)) {
                    self.activate_browser_search_result(self.browser_search.selected);
                } else if ctx.input(|input| input.key_pressed(egui::Key::ArrowUp)) {
                    self.browser_search.selected = self.browser_search.selected.saturating_sub(1);
                    self.browser_scroll_pending = true;
                } else if ctx.input(|input| input.key_pressed(egui::Key::ArrowDown)) {
                    let max = self.browser_search.results.len().saturating_sub(1);
                    self.browser_search.selected = (self.browser_search.selected + 1).min(max);
                    self.browser_scroll_pending = true;
                }
            }
            return;
        }
        let events = ctx.input(|input| input.events.clone());
        for event in events {
            if is_exit_shortcut_event(&event) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                continue;
            }
            let egui::Event::Key {
                key,
                pressed: true,
                repeat,
                modifiers,
                ..
            } = event
            else {
                continue;
            };
            if repeat && !is_repeatable_max_key(key, modifiers) {
                continue;
            }
            if self.pending_clear_at.is_some() {
                let plain_x = key == egui::Key::X && modifiers == egui::Modifiers::NONE;
                let expired = self
                    .pending_clear_at
                    .is_some_and(|at| at.elapsed() >= Duration::from_secs(5));
                if expired || !plain_x {
                    self.pending_clear_at = None;
                }
            }
            // Ctrl/Cmd+S/O 与双 TUI 共用浏览器当前目录的 playlist.m3u。
            if matches!(key, egui::Key::S | egui::Key::O)
                && (modifiers.ctrl || modifiers.command)
                && !modifiers.alt
            {
                let path = self.browser.cwd().join("playlist.m3u");
                if key == egui::Key::S {
                    let command = format!("save-m3u {}", path.display());
                    self.execute_command(ctx, &command);
                } else {
                    self.replace_playlist_m3u(&path);
                }
                continue;
            }
            // Ctrl+Y：检查并移除失效路径（Y = 移除）。与双 TUI 同键；只认 Ctrl、
            // 不占 ⌘（⌘Y 是 macOS 文本编辑的「重做」惯例）。fx / max 另有菜单项。
            if key == egui::Key::Y && modifiers.ctrl && !modifiers.command && !modifiers.alt {
                self.remove_missing_paths();
                continue;
            }
            // 书签使用显式组合键，避免占用浏览器默认 b 键；macOS 同样接受 Cmd。
            if key == egui::Key::B && (modifiers.ctrl || modifiers.command) && !modifiers.alt {
                if modifiers.shift {
                    self.bookmarks_open = true;
                } else {
                    self.add_bookmark();
                }
                continue;
            }
            // Alt+Enter 是 i 属性弹窗的跨平台别名。
            if key == egui::Key::Enter && modifiers.alt && !modifiers.ctrl && !modifiers.command {
                self.properties_open = !self.properties_open;
                continue;
            }
            // 其它按键的自定义映射优先于内置单键默认；退出与书签保留组合键除外。
            if !repeat {
                if let Some(desc) = key_desc(key, modifiers) {
                    let action = self
                        .cfg
                        .keymap
                        .iter()
                        .find_map(|(action, mapped)| (mapped == &desc).then(|| action.clone()));
                    if let Some(action) = action {
                        self.apply_action_name(&action);
                        continue;
                    }
                }
            }
            if modifiers.ctrl || modifiers.command || modifiers.alt {
                continue;
            }
            match key {
                egui::Key::Tab => {
                    self.focus_panel = match self.focus_panel {
                        FocusPanel::Browser => FocusPanel::Playlist,
                        FocusPanel::Playlist if self.view.left == LeftView::Browser => {
                            FocusPanel::Browser
                        }
                        FocusPanel::Playlist => FocusPanel::Playlist,
                    };
                }
                egui::Key::Home => match self.focus_panel {
                    FocusPanel::Browser => {
                        self.browser.move_to_top();
                        self.browser_scroll_pending = true;
                    }
                    FocusPanel::Playlist => {
                        if let Some(&first) = self.visible_playlist_track_indices().first() {
                            self.playlist_sel = first;
                            self.playlist_scroll_pending = true;
                        }
                    }
                },
                egui::Key::End => match self.focus_panel {
                    FocusPanel::Browser => {
                        self.browser.move_to_bottom();
                        self.browser_scroll_pending = true;
                    }
                    FocusPanel::Playlist => {
                        if let Some(&last) = self.visible_playlist_track_indices().last() {
                            self.playlist_sel = last;
                            self.playlist_scroll_pending = true;
                        }
                    }
                },
                egui::Key::Space => self.toggle_play(),
                egui::Key::Enter => {
                    if self.browser_search.active() {
                        self.activate_browser_search_result(self.browser_search.selected);
                    } else {
                        match self.focus_panel {
                            FocusPanel::Browser => {
                                self.activate_browser_entry(self.browser.selected())
                            }
                            FocusPanel::Playlist => {
                                if self.playlist_sel < self.playlist.len() {
                                    self.play_index(self.playlist_sel);
                                }
                            }
                        }
                    }
                }
                egui::Key::ArrowUp | egui::Key::K => {
                    if self.browser_search.active() {
                        self.browser_search.selected =
                            self.browser_search.selected.saturating_sub(1);
                        self.browser_scroll_pending = true;
                    } else {
                        match self.focus_panel {
                            FocusPanel::Browser => {
                                self.browser.move_up();
                                self.browser_scroll_pending = true;
                            }
                            FocusPanel::Playlist => {
                                self.move_playlist_selection(-1);
                            }
                        }
                    }
                }
                egui::Key::ArrowDown | egui::Key::J => {
                    if self.browser_search.active() {
                        let max = self.browser_search.results.len().saturating_sub(1);
                        self.browser_search.selected = (self.browser_search.selected + 1).min(max);
                        self.browser_scroll_pending = true;
                    } else {
                        match self.focus_panel {
                            FocusPanel::Browser => {
                                self.browser.move_down();
                                self.browser_scroll_pending = true;
                            }
                            FocusPanel::Playlist => {
                                self.move_playlist_selection(1);
                            }
                        }
                    }
                }
                egui::Key::PageUp => {
                    if self.browser_search.active() {
                        self.browser_search.selected =
                            self.browser_search.selected.saturating_sub(10);
                        self.browser_scroll_pending = true;
                    } else {
                        match self.focus_panel {
                            FocusPanel::Browser => {
                                for _ in 0..10 {
                                    self.browser.move_up();
                                }
                                self.browser_scroll_pending = true;
                            }
                            FocusPanel::Playlist => self.move_playlist_selection(-10),
                        }
                    }
                }
                egui::Key::PageDown => {
                    if self.browser_search.active() {
                        let max = self.browser_search.results.len().saturating_sub(1);
                        self.browser_search.selected = (self.browser_search.selected + 10).min(max);
                        self.browser_scroll_pending = true;
                    } else {
                        match self.focus_panel {
                            FocusPanel::Browser => {
                                for _ in 0..10 {
                                    self.browser.move_down();
                                }
                                self.browser_scroll_pending = true;
                            }
                            FocusPanel::Playlist => self.move_playlist_selection(10),
                        }
                    }
                }
                egui::Key::Backspace => match self.focus_panel {
                    FocusPanel::Browser => self.browser_go_parent(),
                    FocusPanel::Playlist if self.view.left == LeftView::Browser => {
                        self.focus_panel = FocusPanel::Browser;
                    }
                    FocusPanel::Playlist => {}
                },
                egui::Key::Delete | egui::Key::D => self.remove_selected(),
                egui::Key::ArrowLeft => self.seek_by(-5.0),
                egui::Key::ArrowRight => self.seek_by(5.0),
                egui::Key::Plus | egui::Key::Equals => self.set_volume(self.cfg.volume + 0.05),
                egui::Key::Minus => self.set_volume(self.cfg.volume - 0.05),
                egui::Key::P => {
                    self.prev_track();
                }
                egui::Key::N => {
                    self.next_track();
                }
                egui::Key::R => self.cycle_repeat(),
                egui::Key::S => self.toggle_shuffle(),
                egui::Key::M => self.cycle_medium(),
                egui::Key::G => self.toggle_group_view(),
                egui::Key::A if self.view.left == LeftView::Browser => self.add_selected_browser(),
                egui::Key::X => self.request_clear_playlist(),
                egui::Key::Q => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                egui::Key::B => self.show_left_view(LeftView::Browser),
                egui::Key::C => self.show_left_view(self.view.left.cycle()),
                egui::Key::L => self.toggle_lyrics_view(),
                egui::Key::E => self.eq_open = !self.eq_open,
                egui::Key::V => self.view.spectrum = self.view.spectrum.next(),
                egui::Key::Questionmark => self.about_open = !self.about_open,
                egui::Key::Slash if modifiers.shift => self.about_open = true,
                egui::Key::I => self.properties_open = !self.properties_open,
                egui::Key::Slash => {
                    self.show_left_view(LeftView::Browser);
                    self.search_focus = true;
                }
                egui::Key::Colon => {
                    self.command_open = true;
                    self.command_input.clear();
                    self.command_focus = true;
                }
                egui::Key::Escape => {
                    if self.properties_open {
                        self.properties_open = false;
                    }
                    self.browser_search.query.clear();
                    self.browser_search.results.clear();
                    self.browser_search.job = None;
                    self.playlist_filter.clear();
                }
                _ => {}
            }
        }
    }

    fn apply_action(&mut self, ctx: &egui::Context, action: Action) {
        match action {
            Action::None => {}
            Action::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Action::TogglePlay => self.toggle_play(),
            Action::Stop => self.stop(),
            Action::SeekTo(target) => self.seek_to(target),
            Action::BookmarkAdd => self.add_bookmark(),
            Action::BookmarkList => {
                self.bookmarks_open = true;
                self.bookmark_sel = self
                    .bookmark_sel
                    .min(self.state.bookmarks.items.len().saturating_sub(1));
            }
            Action::Prev => {
                self.prev_track();
            }
            Action::Next => {
                self.next_track();
            }
            Action::AddSelected => self.add_selected_browser(),
            Action::AddFiles => {
                self.open_add_dialog(tuneux_commonx::file_picker::FilePickerMode::Files, false)
            }
            Action::AddFolder => {
                self.open_add_dialog(tuneux_commonx::file_picker::FilePickerMode::Folder, false)
            }
            Action::OpenFiles => {
                self.open_add_dialog(tuneux_commonx::file_picker::FilePickerMode::Files, true)
            }
            Action::OpenFolder => {
                self.open_add_dialog(tuneux_commonx::file_picker::FilePickerMode::Folder, true)
            }
            Action::RecentFiles => {
                self.menu_dialog = Some(menu_dialogs::MenuDialog::new(
                    menu_dialogs::DialogKind::RecentFiles,
                    "",
                ))
            }
            Action::RecentFolders => {
                self.menu_dialog = Some(menu_dialogs::MenuDialog::new(
                    menu_dialogs::DialogKind::RecentFolders,
                    "",
                ))
            }
            Action::NewPlaylist => self.new_playlist(),
            Action::RenamePlaylist => {
                let name = self
                    .state
                    .lists
                    .get(self.state.active)
                    .map(|list| list.name.clone())
                    .unwrap_or_else(|| "默认".to_string());
                self.menu_dialog = Some(menu_dialogs::MenuDialog::new(
                    menu_dialogs::DialogKind::RenamePlaylist,
                    name,
                ));
            }
            Action::RecentPlaylists => {
                self.menu_dialog = Some(menu_dialogs::MenuDialog::new(
                    menu_dialogs::DialogKind::RecentPlaylists,
                    "",
                ))
            }
            Action::DuplicatePlaylist => self.duplicate_playlist(),
            Action::DeletePlaylist => self.delete_playlist(),
            Action::RescanPlaylist => self.rescan_playlist_sources(),
            Action::RemoveMissing => self.remove_missing_paths(),
            Action::RemoveSelected => self.remove_selected(),
            Action::ClearPlaylist => self.clear_playlist(),
            Action::SetLangZh => self.set_lang("zh"),
            Action::SetLangEn => self.set_lang("en"),
            Action::About => self.about_open = true,
            Action::ShowBrowser => self.show_left_view(LeftView::Browser),
            Action::ToggleCover => self.show_left_view(self.view.left.cycle()),
            Action::ToggleLyrics => self.toggle_lyrics_view(),
            Action::CycleSpectrum => self.view.spectrum = self.view.spectrum.next(),
            Action::ToggleMediaKeys => self.toggle_media_keys(),
            Action::OpenCommand => {
                self.command_open = true;
                self.command_input.clear();
                self.command_focus = true;
            }
            Action::OpenEq => self.eq_open = true,
            Action::OpenCompressor => self.comp_open = true,
            Action::OpenPlugins => self.plugins_open = true,
            Action::ReloadPlugins => self.reload_plugins(ctx),
            Action::SetSkin(name) => self.select_skin(ctx, &name),
            Action::ToggleReplayGain => self.toggle_replay_gain(),
            Action::SetMedium(medium) => self.apply_medium(medium),
            Action::SetSequential => {
                self.cfg.repeat = tuneux_mediax::RepeatMode::Off;
                self.playlist
                    .set_shuffle_mode(tuneux_mediax::ShuffleMode::Off);
                self.playlist.set_shuffle_scope(None);
                self.cfg.shuffle_mode = tuneux_mediax::ShuffleMode::Off.as_str().to_string();
                self.refresh_preload();
                self.persist();
            }
            Action::SetRepeat(mode) => {
                self.cfg.repeat = mode;
                self.refresh_preload();
                config::save(&self.cfg);
            }
            Action::SetShuffle(mode) => {
                self.playlist.set_shuffle_mode(mode);
                self.playlist.set_shuffle_scope(None);
                self.cfg.shuffle_mode = mode.as_str().to_string();
                self.refresh_preload();
                self.persist();
            }
            Action::SetScopedRandom(mode) => self.select_scoped_random(mode),
            Action::SetVisualBuiltin => {
                self.visual_index = None;
                self.visual_text.clear();
            }
            Action::SetVisual(index) => {
                self.visual_index = Some(index);
                self.visual_text.clear();
            }
        }
    }

    fn set_lang(&mut self, lang: &str) {
        if self.cfg.lang == lang {
            return;
        }
        self.cfg.lang = lang.to_string();
        self.i18n = i18n::build(lang);
        config::save(&self.cfg);
    }

    fn persist(&mut self) {
        if let Some(engine) = &self.engine {
            self.cfg.volume = engine.volume();
        }
        self.cfg.last_dir = Some(self.browser.cwd().to_path_buf());
        self.cfg.shuffle_mode =
            persisted_shuffle_mode(&self.cfg.shuffle_mode, self.playlist.shuffle_mode());
        config::save(&self.cfg);
        let items = self.playlist.items().to_vec();
        let mut state = self.state.clone();
        // 保留其它已保存列表，只更新活跃列表（旧实现整体覆盖会丢列表）。
        let active = state.active.min(state.lists.len().saturating_sub(1));
        let name = state
            .lists
            .get(active)
            .map(|list| list.name.clone())
            .unwrap_or_else(|| "默认".to_string());
        let saved = SavedList {
            name,
            items,
            current: self.current.clone(),
            current_cue: self
                .playlist
                .current_index()
                .and_then(|index| self.playlist.items().get(index))
                .and_then(|item| item.cue.as_ref())
                .map(|cue| cue.index),
            shuffle: self.playlist.is_shuffle(),
            shuffle_mode: self.playlist.shuffle_mode().as_str().to_string(),
            scoped_random: ScopedRandom::parse(&self.cfg.shuffle_mode)
                .map(|mode| mode.as_str().to_string())
                .unwrap_or_default(),
            source_dirs: self.playlist_sources.clone(),
        };
        let mut lists = std::mem::take(&mut state.lists);
        if let Some(slot) = lists.get_mut(active) {
            *slot = saved;
        } else {
            lists.push(saved);
        }
        state.lists = lists;
        state.active = active;
        state.current = None;
        state.items.clear();
        state.shuffle = false;
        // 只有确实在播放或已有有效进度时才覆盖断点；启动/暂停在 0 位置
        // 定时保存不得把上次断点清掉（与 fx 的落盘口径一致）。
        if self.active_cue.is_none() && (self.playing || self.position > 0.5) {
            if let Some(path) = &self.current {
                state.save_position(path, self.position);
            }
        }
        state.positions.retain(|path, _| path.exists());
        self.replay_gain_cache.retain(|path, _| path.exists());
        state.replay_gain = self.replay_gain_cache.clone();
        self.state = state.clone();
        if let Ok(skipped) = config::save_state(&state) {
            if skipped > 0 && !self.non_utf8_save_warned {
                let message = self
                    .i18n
                    .t("msg.m3u_skipped")
                    .replace("{}", &skipped.to_string());
                self.flash_text(message);
                self.non_utf8_save_warned = true;
            }
        }
    }

    /// 顶部三栏条：当前曲目 60% / 三桶频段 15% / 电平表 25%。
    fn draw_top_strip(&mut self, ctx: &egui::Context) {
        let palette = Palette::current(ctx);
        let i18n = &self.i18n;
        let spectrum = self
            .engine
            .as_ref()
            .map(|engine| engine.spectrum_lr())
            .unwrap_or([[0.0f32; N_BANDS]; 2]);
        let levels = self
            .engine
            .as_ref()
            .map(|engine| engine.level_lr())
            .unwrap_or((0.0, 0.0));
        let bitstream = self
            .engine
            .as_ref()
            .map(|engine| engine.status().bitstream)
            .unwrap_or(false);
        egui::TopBottomPanel::top("top_strip")
            .exact_height(118.0)
            .show(ctx, |ui| {
                let rect = ui.max_rect().shrink(4.0);
                let width = rect.width();
                // 三列宽度：左 60%、中 15%（限 70..=140）、右吃剩余。
                let w1 = (width * 0.60).clamp(160.0, width - 160.0);
                let w2 = (width * 0.15).clamp(70.0, 140.0);
                let gap = 6.0;
                let left = egui::Rect::from_min_size(rect.min, egui::vec2(w1, rect.height()));
                let mid = egui::Rect::from_min_size(
                    rect.min + egui::vec2(w1 + gap, 0.0),
                    egui::vec2(w2, rect.height()),
                );
                let right = egui::Rect::from_min_size(
                    rect.min + egui::vec2(w1 + gap + w2 + gap, 0.0),
                    egui::vec2((width - w1 - w2 - gap * 2.0).max(70.0), rect.height()),
                );
                let seed = spectrum_time_tick(ctx.input(|input| input.time));
                let (title, artist, album, tech) = self.track_info_lines();
                // 左栏：当前曲目（边框 + 标题 + 四行；标题独占顶行，内容区
                // 从标题下缘起——标题与 [播] 状态前缀不再同一行）。
                paint_track_panel(
                    ui,
                    left,
                    palette,
                    i18n,
                    self.playing,
                    bitstream,
                    &title,
                    &artist,
                    &album,
                    &tech,
                );
                // 中栏：三桶频段（边框 + 标题 + 三行字符条，与 fx 同款）。
                let band_inner = paint_bordered_panel(ui, mid, i18n.t("panel.bands"), palette);
                let maxima = band_maxima(&spectrum);
                let rows = [
                    (
                        i18n.t("spectrum.high").into_owned(),
                        maxima[2],
                        palette.band_high,
                    ),
                    (
                        i18n.t("spectrum.mid").into_owned(),
                        maxima[1],
                        palette.band_mid,
                    ),
                    (
                        i18n.t("spectrum.low").into_owned(),
                        maxima[0],
                        palette.band_low,
                    ),
                ];
                paint_bands(ui, band_inner, &rows, palette, seed);
                // 右栏：电平表（边框 + 标题 + L/R 两行字符条，与 fx 同款）。
                let meter_inner = paint_bordered_panel(ui, right, i18n.t("panel.level"), palette);
                let half = meter_inner.height() / 2.0;
                let left_rect = egui::Rect::from_min_size(
                    meter_inner.min,
                    egui::vec2(meter_inner.width(), half),
                );
                let right_rect = egui::Rect::from_min_size(
                    meter_inner.min + egui::vec2(0.0, half),
                    egui::vec2(meter_inner.width(), half),
                );
                paint_meter(ui, left_rect, "L", levels.0, palette, seed);
                paint_meter(ui, right_rect, "R", levels.1, palette, seed);
            });
    }

    fn track_info_lines(&self) -> (String, String, String, String) {
        let fallback = self
            .current
            .as_ref()
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.i18n.t("msg.empty_selection").into_owned());
        let Some(metadata) = &self.metadata else {
            let title = self
                .active_cue
                .as_ref()
                .map(|cue| cue.title.clone())
                .unwrap_or(fallback);
            return (title, String::new(), String::new(), String::new());
        };
        let mut title = metadata.title.clone().unwrap_or(fallback);
        let mut artist = metadata.artist.clone().unwrap_or_default();
        if let Some(cue) = &self.active_cue {
            title = cue.title.clone();
            if let Some(performer) = &cue.performer {
                artist = performer.clone();
            }
        }
        let album = metadata.album.clone().unwrap_or_default();
        // 仿 fx / 基础版口径：编码 · 码率 · 采样率 · 位深/有损。元数据优先，
        // 缺失段回落引擎实测源参数（FFmpeg 长尾格式探测兜底时仍有真实参数）。
        // 无损显 "N bit"、有损显 "有损"，码率恒显示；时长在进度区单独呈现，
        // 不入 tech 行（与 fx 一致）。
        let eng_status = self.engine.as_ref().map(|e| e.status());
        let eng_codec = self.engine.as_ref().and_then(|e| e.src_codec());
        let tech = metadata.tech_line_with_engine(
            eng_codec.as_deref(),
            eng_status.and_then(|s| s.src_sample_rate),
            eng_status.and_then(|s| s.src_bits),
            &self.i18n.t("msg.unknown_format"),
        );
        (title, artist, album, tech)
    }

    /// 工作区底部停靠的频谱、指针表与测量面板（半屏 / VU / 测量）。
    /// 关与全屏不停靠：全屏由 [`Self::draw_full_spectrum`] 占满主区。
    fn draw_spectrum_panel(&mut self, ctx: &egui::Context) {
        let Some(ratio) = self.view.spectrum.docked_height_ratio() else {
            return;
        };
        let palette = Palette::current(ctx);
        let i18n = &self.i18n;
        let is_vu = self.view.spectrum == SpectrumView::Vu;
        let is_meter = self.view.spectrum == SpectrumView::Meter;
        let (level_left, level_right) = self
            .engine
            .as_ref()
            .map(|engine| engine.level_lr())
            .unwrap_or((0.0, 0.0));
        let metrics = self
            .engine
            .as_ref()
            .map(|engine| engine.metering())
            .unwrap_or_default();
        if level_left.is_finite() {
            self.vu_peak_left = self.vu_peak_left.max(level_left.max(0.0));
        }
        if level_right.is_finite() {
            self.vu_peak_right = self.vu_peak_right.max(level_right.max(0.0));
        }
        let face = vu::face_for_preference(&self.cfg.vu_face, theme::active_skin().as_ref());
        let dt = ctx.input(|input| input.unstable_dt).max(0.0);
        let spectrum = self
            .engine
            .as_ref()
            .map(|engine| engine.spectrum_lr())
            .unwrap_or([[0.0f32; N_BANDS]; 2]);
        let min_height = if is_meter {
            360.0
        } else if is_vu {
            320.0
        } else {
            140.0
        };
        let height = (ctx.screen_rect().height() * ratio).max(min_height);
        let label = if is_meter {
            i18n.t("panel.meter").into_owned()
        } else if is_vu {
            i18n.t("panel.vu").into_owned()
        } else {
            i18n.t("panel.spectrum").into_owned()
        };
        let face_caption = format!(
            "{}：{}",
            i18n.t("vu.face"),
            i18n.t(vu::face_preference_label_key(&self.cfg.vu_face))
        );
        let visual_active = self.visual_index.is_some();
        let visual_text = self.visual_text.clone();
        let visual_none = i18n.t("plugin.none").into_owned();
        egui::TopBottomPanel::bottom("spectrum_view")
            .exact_height(height)
            .show(ctx, |ui| {
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(label).monospace().color(palette.dim));
                    if is_vu && ui.small_button(face_caption).clicked() {
                        self.cfg.vu_face = vu::next_face_preference(&self.cfg.vu_face).to_string();
                        config::save(&self.cfg);
                    }
                    if is_meter
                        && ui
                            .small_button(format!("0 VU = {} dBFS", self.cfg.meter_reference_db))
                            .clicked()
                    {
                        self.cfg.meter_reference_db =
                            meter::next_reference(self.cfg.meter_reference_db);
                        config::save(&self.cfg);
                    }
                });
                if is_meter {
                    let (rect, _) =
                        ui.allocate_exact_size(ui.available_size(), egui::Sense::hover());
                    meter::paint(
                        ui,
                        rect,
                        metrics,
                        (level_left, level_right),
                        self.cfg.meter_reference_db,
                    );
                } else if is_vu {
                    let left = self
                        .vu_left
                        .update(vu::level_to_frac_for_face(level_left, face), dt);
                    let right = self
                        .vu_right
                        .update(vu::level_to_frac_for_face(level_right, face), dt);
                    vu::advance_ghost(&mut self.vu_ghost_left, left, dt);
                    vu::advance_ghost(&mut self.vu_ghost_right, right, dt);
                    self.stn_left.push(left, dt);
                    self.stn_right.push(right, dt);
                    let (rect, _) =
                        ui.allocate_exact_size(ui.available_size(), egui::Sense::hover());
                    vu::paint_panel(
                        ui,
                        rect,
                        vu::Channel {
                            level: level_left,
                            frac: left,
                            ghost: self.vu_ghost_left,
                            peak_level: self.vu_peak_left,
                            peak_frac: vu::level_to_frac_for_face(self.vu_peak_left, face),
                            history: self.stn_left.history(),
                        },
                        vu::Channel {
                            level: level_right,
                            frac: right,
                            ghost: self.vu_ghost_right,
                            peak_level: self.vu_peak_right,
                            peak_frac: vu::level_to_frac_for_face(self.vu_peak_right, face),
                            history: self.stn_right.history(),
                        },
                        face,
                        palette,
                    );
                } else if visual_active {
                    if visual_text.is_empty() {
                        ui.label(
                            egui::RichText::new(visual_none)
                                .monospace()
                                .color(palette.dim),
                        );
                    } else {
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            for line in visual_text.lines() {
                                ui.label(
                                    egui::RichText::new(line)
                                        .monospace()
                                        .size(12.0)
                                        .color(palette.fg),
                                );
                            }
                        });
                    }
                } else {
                    let size = ui.available_size();
                    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
                    // 双击内置频谱区切换全屏（与 tuneux / fx 的 `Full` 档同义）。
                    if response.double_clicked() {
                        self.view.spectrum = self.view.spectrum.toggle_full();
                    }
                    // L/R 平均合并单声道（与 fx / 共享 TUI 渲染同口径），
                    // 峰帽经 corex 按秒衰减更新（dt 取 egui 帧间隔）。
                    let merged = merge_spectrum_channels(&spectrum);
                    let dt = ctx.input(|input| input.unstable_dt).max(0.0);
                    let peaks = self
                        .spectrum_peaks
                        .update(&merged, std::time::Duration::from_secs_f32(dt));
                    paint_spectrum_chars(
                        ui,
                        rect,
                        &merged,
                        &peaks,
                        spectrum_time_tick(ctx.input(|input| input.time)),
                        palette,
                    );
                }
            });
    }

    /// 全屏频谱：与 tuneux / fx 的 `Full` 档同义——占满整个工作区。
    /// 左面板、歌词与播放列表本帧不绘制（状态保留，退出后原样恢复）；
    /// 顶部三栏条与底部各栏照常。`v` 与视图菜单继续循环到下一档；
    /// 双击频谱区或点「退出全屏」回到半屏停靠。
    fn draw_full_spectrum(&mut self, ctx: &egui::Context) {
        let palette = Palette::current(ctx);
        let title = format!(
            "{} · {}",
            self.i18n.t("panel.spectrum"),
            self.i18n.t("view.spectrum_full")
        );
        let exit_label = self.i18n.t("view.spectrum_exit_full").into_owned();
        let spectrum = self
            .engine
            .as_ref()
            .map(|engine| engine.spectrum_lr())
            .unwrap_or([[0.0f32; N_BANDS]; 2]);
        let frame = egui::Frame::central_panel(&ctx.style()).fill(palette.bg);
        egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(title).monospace().color(palette.dim));
                if ui.small_button(exit_label).clicked() {
                    self.view.spectrum = SpectrumView::Half;
                }
            });
            let (rect, response) =
                ui.allocate_exact_size(ui.available_size(), egui::Sense::click());
            if response.double_clicked() {
                self.view.spectrum = SpectrumView::Half;
            }
            // 与停靠面板同一绘制口径：L/R 平均合并单声道，
            // 峰帽经 corex 按秒衰减更新（dt 取 egui 帧间隔）。
            let merged = merge_spectrum_channels(&spectrum);
            let dt = ctx.input(|input| input.unstable_dt).max(0.0);
            let peaks = self
                .spectrum_peaks
                .update(&merged, std::time::Duration::from_secs_f32(dt));
            paint_spectrum_chars(
                ui,
                rect,
                &merged,
                &peaks,
                spectrum_time_tick(ctx.input(|input| input.time)),
                palette,
            );
        });
    }

    /// 显示左面板（b / c / 搜索 / 菜单入口）：全屏频谱下先回落到半屏停靠。
    fn show_left_view(&mut self, view: LeftView) {
        self.view.dock_if_full();
        self.view.left = view;
    }

    /// 切换歌词面板（l / 菜单入口）：全屏频谱下先回落到半屏停靠。
    fn toggle_lyrics_view(&mut self) {
        self.view.dock_if_full();
        self.view.lyrics = !self.view.lyrics;
    }

    /// 左侧面板：浏览器或封面。
    fn draw_left_panel(
        &mut self,
        ctx: &egui::Context,
        select: &mut Option<usize>,
        activate: &mut Option<usize>,
        browser_ctx: &mut Option<BrowserCtx>,
    ) {
        match self.view.left {
            LeftView::Browser => self.draw_browser(ctx, select, activate, browser_ctx),
            LeftView::Cover => self.draw_cover(ctx),
            LeftView::CoverWall => self.draw_cover_wall(ctx),
        }
    }

    fn draw_browser(
        &mut self,
        ctx: &egui::Context,
        select: &mut Option<usize>,
        activate: &mut Option<usize>,
        ctx_action: &mut Option<BrowserCtx>,
    ) {
        let palette = Palette::current(ctx);
        let ctx_add_label = self.i18n.t("action.add").into_owned();
        let ctx_add_play_label = self.i18n.t("ctx.add_play").into_owned();
        let ctx_open_label = self.i18n.t("ctx.open").into_owned();
        let ctx_add_folder_label = self.i18n.t("ctx.add_folder").into_owned();
        let cwd = self.browser.cwd().to_path_buf();
        let browser_title = format!(
            "{} · {}",
            self.i18n.t("panel.browser").into_owned(),
            cwd.display()
        );
        let search_hint = self.i18n.t("search.hint").into_owned();
        let searching_label = self.i18n.t("search.searching").into_owned();
        let none_label = self.i18n.t("search.none").into_owned();
        let truncated_label = self.i18n.t("search.truncated").into_owned();
        let empty_label = self.i18n.t("empty.browser").into_owned();
        let width = (ctx.screen_rect().width() * self.cfg.browser_ratio).max(220.0);
        let search_active = self.browser_search.active();
        let search_results = self.browser_search.results.clone();
        let search_selected = self.browser_search.selected;
        let browser_selected = self.browser.selected();
        let browser_scroll = self.browser_scroll_pending;
        let browser_entries = self.browser.entries().to_vec();
        let searching = self.browser_search.searching();
        let truncated = self.browser_search.truncated;
        let mut query_changed = false;
        let mut clear_search = false;
        let mut go_parent = false;
        let mut focus_pending = self.search_focus;
        self.search_focus = false;
        egui::SidePanel::left("browser_panel")
            .exact_width(width)
            .show(ctx, |ui| {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui.button(self.i18n.t("browser.up").into_owned()).clicked() {
                        go_parent = true;
                    }
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(browser_title.clone())
                                .monospace()
                                .color(palette.dim),
                        )
                        .truncate(),
                    );
                });
                ui.horizontal(|ui| {
                    // 先画清空按钮，再让输入框吃掉“按钮之后”的剩余宽度：
                    // 输入框宽度若按整行可用宽度计算，加上按钮会超出面板；
                    // egui 的 SidePanel 会把内容实际宽度存为下一帧面板宽度，
                    // 每次重绘就向右膨胀一次。
                    if ui.button("×").clicked() {
                        clear_search = true;
                    }
                    let edit_width = ui.available_width().max(40.0);
                    let response = ui.add(
                        egui::TextEdit::singleline(&mut self.browser_search.query)
                            .hint_text(search_hint.clone())
                            .desired_width(edit_width),
                    );
                    if focus_pending {
                        response.request_focus();
                        focus_pending = false;
                    }
                    self.browser_search.input_focus = response.has_focus();
                    // 输入会话持续到 Esc：此前「空查询框不保留焦点」会在 `/` 唤起
                    // 的同一帧把焦点让渡掉，关键字根本无法输入。
                    // 字母快捷键的吞键风险改由 handle_shortcuts 的 input_focus 分流覆盖。
                    if response.has_focus()
                        && ctx.input(|input| input.key_pressed(egui::Key::Escape))
                    {
                        response.surrender_focus();
                        self.browser_search.input_focus = false;
                    }
                    if response.changed() {
                        query_changed = true;
                    }
                });
                ui.separator();
                if search_active {
                    if searching {
                        ui.label(egui::RichText::new(searching_label.clone()).color(palette.dim));
                    } else if search_results.is_empty() {
                        ui.label(egui::RichText::new(none_label.clone()).color(palette.dim));
                    } else {
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                for (index, entry) in search_results.iter().enumerate() {
                                    let path = entry.path();
                                    let path_buf = path.to_path_buf();
                                    let is_dir = entry.is_dir();
                                    let label = match path.strip_prefix(&cwd) {
                                        Ok(relative) => relative.display().to_string(),
                                        Err(_) => path.display().to_string(),
                                    };
                                    let label = if is_dir {
                                        format!("▸ {label}")
                                    } else {
                                        label
                                    };
                                    let row_id = egui::Id::new(("browser_search_row", index));
                                    let response = ui::row::selectable_row(
                                        ui,
                                        row_id,
                                        egui::vec2(ui.available_width(), 22.0),
                                        index == search_selected,
                                        &label,
                                        egui::Sense::click_and_drag(),
                                    );
                                    if browser_scroll && index == search_selected {
                                        response.scroll_to_me(Some(egui::Align::Center));
                                    }
                                    if ui.ctx().is_being_dragged(row_id) {
                                        egui::DragAndDrop::set_payload(
                                            ui.ctx(),
                                            DragEntry {
                                                path: path_buf.clone(),
                                                is_dir,
                                            },
                                        );
                                    }
                                    if response.clicked() {
                                        *select = Some(index);
                                    }
                                    if response.double_clicked() {
                                        *activate = Some(index);
                                    }
                                    response.context_menu(|ui| {
                                        if is_dir {
                                            if ui.button(ctx_open_label.as_str()).clicked() {
                                                *ctx_action =
                                                    Some(BrowserCtx::EnterDir(path_buf.clone()));
                                                ui.close();
                                            }
                                            if ui.button(ctx_add_folder_label.as_str()).clicked() {
                                                *ctx_action =
                                                    Some(BrowserCtx::AddDir(path_buf.clone()));
                                                ui.close();
                                            }
                                        } else {
                                            if ui.button(ctx_add_label.as_str()).clicked() {
                                                *ctx_action =
                                                    Some(BrowserCtx::Add(path_buf.clone()));
                                                ui.close();
                                            }
                                            if ui.button(ctx_add_play_label.as_str()).clicked() {
                                                *ctx_action =
                                                    Some(BrowserCtx::AddPlay(path_buf.clone()));
                                                ui.close();
                                            }
                                        }
                                    });
                                }
                            });
                        if truncated {
                            ui.label(
                                egui::RichText::new(truncated_label.clone()).color(palette.dim),
                            );
                        }
                    }
                } else {
                    if browser_entries.is_empty() {
                        ui.label(egui::RichText::new(empty_label.clone()).color(palette.dim));
                        return;
                    }
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for (index, entry) in browser_entries.iter().enumerate() {
                                let is_dir = entry.is_dir();
                                let path = entry.path().to_path_buf();
                                let label = if is_dir {
                                    format!("▸ {}", entry.name())
                                } else {
                                    entry.name().to_string()
                                };
                                // 单一 click_and_drag widget：单击选中/双击激活/
                                // 右键菜单/左键拖拽互不吞事件。
                                let row_id = egui::Id::new(("browser_row", index));
                                let response = ui::row::selectable_row(
                                    ui,
                                    row_id,
                                    egui::vec2(ui.available_width(), 22.0),
                                    index == browser_selected,
                                    &label,
                                    egui::Sense::click_and_drag(),
                                );
                                if browser_scroll && index == browser_selected {
                                    response.scroll_to_me(Some(egui::Align::Center));
                                }
                                // 拖拽中：设置 dnd 载荷，供播放列表放置区接收。
                                if ui.ctx().is_being_dragged(row_id) {
                                    egui::DragAndDrop::set_payload(
                                        ui.ctx(),
                                        DragEntry {
                                            path: path.clone(),
                                            is_dir,
                                        },
                                    );
                                }
                                if response.clicked() {
                                    *select = Some(index);
                                }
                                if response.double_clicked() {
                                    *activate = Some(index);
                                }
                                // 右键菜单：与快捷键 a / 拖拽并行的第三种加入方式。
                                response.context_menu(|ui| {
                                    if is_dir {
                                        if ui.button(ctx_open_label.as_str()).clicked() {
                                            *ctx_action = Some(BrowserCtx::EnterDir(path.clone()));
                                            ui.close();
                                        }
                                        if ui.button(ctx_add_folder_label.as_str()).clicked() {
                                            *ctx_action = Some(BrowserCtx::AddDir(path.clone()));
                                            ui.close();
                                        }
                                    } else {
                                        if ui.button(ctx_add_label.as_str()).clicked() {
                                            *ctx_action = Some(BrowserCtx::Add(path.clone()));
                                            ui.close();
                                        }
                                        if ui.button(ctx_add_play_label.as_str()).clicked() {
                                            *ctx_action = Some(BrowserCtx::AddPlay(path.clone()));
                                            ui.close();
                                        }
                                    }
                                });
                            }
                        });
                }
            });
        // 滚动跟随为一次性：绘后清除，避免之后手动滚动被逐帧拉回。
        self.browser_scroll_pending = false;
        if query_changed {
            if self.browser_search.active() {
                // 防抖：每敲一个字符就全树递归扫描会并发堆积 IO 线程；
                // 200ms 无输入才真正启动（update 中检查到期）。
                self.search_debounce = Some(Instant::now());
            } else {
                self.browser_search.results.clear();
                self.browser_search.job = None;
            }
        }
        if clear_search {
            self.browser_search.query.clear();
            self.browser_search.results.clear();
            self.browser_search.job = None;
        }
        if go_parent {
            self.browser_go_parent();
        }
    }

    fn draw_cover(&mut self, ctx: &egui::Context) {
        let palette = Palette::current(ctx);
        let i18n = &self.i18n;
        let width = (ctx.screen_rect().width() * self.cfg.browser_ratio).max(220.0);
        egui::SidePanel::left("cover_panel")
            .exact_width(width)
            .show(ctx, |ui| {
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(i18n.t("panel.cover").into_owned())
                        .monospace()
                        .color(palette.dim),
                );
                ui.separator();
                let Some(texture) = &self.cover_texture else {
                    ui.label(
                        egui::RichText::new(i18n.t("empty.cover").into_owned()).color(palette.dim),
                    );
                    return;
                };
                let available = ui.available_size();
                let size = fit_size(texture.size_vec2(), available);
                ui.add(egui::Image::new(egui::load::SizedTexture::new(
                    texture.id(),
                    size,
                )));
            });
    }

    /// 封面墙：按专辑去重的封面网格（左面板视图之一）。
    ///
    /// 与 tuneux / fx 的封面浏览同一口径：网格铺满可用宽度、每格「封面 +
    /// 专辑名」、单击选中、双击播放该专辑第一首（鼠标交互仅 max，无键盘网格
    /// 导航——站长裁定）。缩略图由后台池建、每帧有界合入，只为视口内的专辑
    /// 发请求；刚打开时格子先空着、封面陆续出现。
    fn draw_cover_wall(&mut self, ctx: &egui::Context) {
        let palette = Palette::current(ctx);
        let title = self.i18n.t("panel.cover_browser").into_owned();
        let empty = self.i18n.t("empty.playlist").into_owned();
        let width = (ctx.screen_rect().width() * self.cfg.browser_ratio).max(220.0);

        let albums = self.cover_wall_albums();
        // 选中越界钳制（列表变短后）。
        if self.cover_wall_sel >= albums.len() {
            self.cover_wall_sel = albums.len().saturating_sub(1);
        }
        egui::SidePanel::left("cover_wall_panel")
            .exact_width(width)
            .show(ctx, |ui| {
                ui.add_space(4.0);
                ui.label(egui::RichText::new(title).monospace().color(palette.dim));
                ui.separator();
                if albums.is_empty() {
                    ui.label(egui::RichText::new(empty).color(palette.dim));
                    return;
                }
                let px = Self::COVER_WALL_PX as f32;
                // 格宽 = 封面边长 + Frame 左右内边距（4×2）；列间距 8。
                let cell_w = px + 8.0;
                let spacing = 8.0;
                let mut played: Option<PathBuf> = None;
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    // 网格按可用宽度定列数，内容永不横向超出；关掉横向滚动条
                    //（否则垂直滚动条出现/消失时宽度抖动几像素会冒出一条横向滚动条）。
                    .hscroll(false)
                    .show_viewport(ui, |ui, viewport| {
                        // 显式网格：`horizontal_wrapped` 放在 ScrollArea 里不会按
                        // 面板宽度换行（子元素宽度受标签长度影响），第三格会越出
                        // 面板被裁掉。这里按可用宽度算列数、固定格宽、专辑名截断
                        // 到格宽——与 TUI 的网格口径一致（每行固定列数、名字截断）。
                        // 网格宽度 = cols × 格宽 + (cols − 1) × 列间距，必须 ≤ 可用宽度。
                        // 可用宽度已由 ScrollArea 扣掉垂直滚动条（非浮动时），这里再
                        // 留 1px 容差，避免像素取整让最后一列被裁或冒出横向滚动条。
                        let avail = ui.available_width().max(cell_w);
                        let cols = (((avail - 1.0 + spacing) / (cell_w + spacing)).floor()
                            as usize)
                            .max(1);
                        // 只为视口内的专辑提交请求（与 TUI「仅可见格提交」同口径）：
                        // 大曲库不会因为打开一次封面墙就全库读标签建图。
                        // row_extent 取保守的 px + 8（实际还含标签与间距），只会
                        // 多请求一行、不会漏。
                        let row_extent = px + 8.0;
                        let first_row = (viewport.min.y / row_extent).floor().max(0.0) as usize;
                        let last_row =
                            ((viewport.max.y / row_extent).ceil() as usize).max(first_row);
                        let vis_start = first_row.saturating_sub(1) * cols;
                        let vis_end = ((last_row + 2) * cols).min(albums.len());
                        if vis_start < vis_end {
                            self.request_cover_wall_thumbs(&albums[vis_start..vis_end], 8);
                        }
                        for row_start in (0..albums.len()).step_by(cols) {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = spacing;
                                for (index, (album, path)) in
                                    albums.iter().enumerate().skip(row_start).take(cols)
                                {
                                    let selected = index == self.cover_wall_sel;
                                    let frame = egui::Frame::default()
                                        .inner_margin(4.0)
                                        .corner_radius(4.0)
                                        .stroke(if selected {
                                            egui::Stroke::new(2.0_f32, palette.fg)
                                        } else {
                                            egui::Stroke::NONE
                                        })
                                        .fill(if selected {
                                            palette.fg.gamma_multiply(0.10)
                                        } else {
                                            egui::Color32::TRANSPARENT
                                        });
                                    let frame_response = frame.show(ui, |ui| {
                                        ui.set_width(px);
                                        ui.vertical(|ui| {
                                            ui.add_space(2.0);
                                            match self.cover_wall_texture_for(ctx, path) {
                                                Some(texture) => {
                                                    let size = fit_size(
                                                        texture.size_vec2(),
                                                        egui::vec2(px, px),
                                                    );
                                                    ui.add(egui::Image::new(
                                                        egui::load::SizedTexture::new(
                                                            texture.id(),
                                                            size,
                                                        ),
                                                    ));
                                                }
                                                // 无封面 / 尚未建好：同尺寸的暗色占位块，
                                                // 让网格布局稳定、不随加载跳动。
                                                None => {
                                                    let (rect, _) = ui.allocate_exact_size(
                                                        egui::vec2(px, px),
                                                        egui::Sense::hover(),
                                                    );
                                                    ui.painter().rect_filled(
                                                        rect,
                                                        4.0,
                                                        palette.fg.gamma_multiply(0.06),
                                                    );
                                                }
                                            }
                                            ui.add(
                                                egui::Label::new(
                                                    egui::RichText::new(album).monospace(),
                                                )
                                                .truncate(),
                                            );
                                        });
                                    });
                                    // Frame 自身是 hover 响应；显式加一个点击感应层，
                                    // 供单击选中 / 双击播放专辑第一首。
                                    let resp = ui.interact(
                                        frame_response.response.rect,
                                        ui.id().with(("cover_wall_item", index)),
                                        egui::Sense::click(),
                                    );
                                    // 选中专辑的第一首（按列表顺序）。
                                    let first_track = self
                                        .playlist
                                        .items()
                                        .iter()
                                        .position(|it| it.path == *path);
                                    if resp.clicked() {
                                        self.cover_wall_sel = index;
                                    }
                                    if resp.double_clicked() && first_track.is_some() {
                                        played = Some(path.clone());
                                    }
                                }
                            });
                            ui.add_space(spacing);
                        }
                    });
                if let Some(path) = played {
                    if let Some(index) = self.playlist.items().iter().position(|it| it.path == path)
                    {
                        self.cover_wall_sel = albums
                            .iter()
                            .position(|(_, p)| *p == path)
                            .unwrap_or(self.cover_wall_sel);
                        self.play_index(index);
                    }
                }
            });
    }

    /// 右侧歌词面板。
    fn draw_lyrics_panel(&mut self, ctx: &egui::Context) {
        if !self.view.lyrics {
            return;
        }
        let palette = Palette::current(ctx);
        let i18n = &self.i18n;
        let position = self.position;
        let current = self
            .lyrics
            .as_ref()
            .map(|lyrics| lyrics.current_line(position));
        egui::SidePanel::right("lyrics_panel")
            .exact_width(320.0)
            .show(ctx, |ui| {
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(i18n.t("panel.lyrics").into_owned())
                        .monospace()
                        .color(palette.dim),
                );
                ui.separator();
                let Some(lyrics) = &self.lyrics else {
                    ui.label(
                        egui::RichText::new(i18n.t("empty.lyrics").into_owned()).color(palette.dim),
                    );
                    return;
                };
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for (index, line) in lyrics.lines.iter().enumerate() {
                            let highlighted = current == Some(index);
                            let color = if highlighted { palette.fg } else { palette.dim };
                            let response = ui.label(
                                egui::RichText::new(&line.text)
                                    .monospace()
                                    .color(color)
                                    .size(if highlighted { 16.0 } else { 14.0 }),
                            );
                            if highlighted {
                                response.scroll_to_me(Some(egui::Align::Center));
                            }
                        }
                    });
            });
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_playlist(
        &mut self,
        ctx: &egui::Context,
        action: &mut Action,
        select: &mut Option<usize>,
        activate: &mut Option<usize>,
        ctx_action: &mut Option<PlaylistCtx>,
        dropped: &mut Option<DragEntry>,
        collapse: &mut Option<String>,
    ) {
        let palette = Palette::current(ctx);
        // 只补未缓存项（暖缓存后无读盘），保证任意加入入口的曲目都有标题。
        self.ensure_metadata_cache();
        let i18n = &self.i18n;
        let ctx_play_label = self.i18n.t("ctx.play").into_owned();
        let ctx_remove_label = self.i18n.t("ctx.remove").into_owned();
        let unknown_album = self.i18n.t("group.unknown_album").into_owned();
        let track_count_fmt = self.i18n.t("group.track_count").into_owned();
        let various_artists = self.i18n.t("group.various").into_owned();
        let unknown_artist = self.i18n.t("group.unknown_artist").into_owned();
        let items = self.playlist.items().to_vec();
        let selected = self.playlist_sel;
        let playlist_scroll = self.playlist_scroll_pending;
        let filter_active = !self.playlist_filter.trim().is_empty();
        // 过滤态退化为平铺：分组下命中曲目可能被折叠 / 空组隐藏，平铺保证
        // 命中全可见；序号仍读全局预扫描（与过滤 / 折叠无关）。
        let effective_view = if filter_active {
            tuneux_mediax::PlaylistView::Flat
        } else {
            self.cfg.playlist_view
        };
        let mut rows = playlist_rows::visible_rows(
            playlist_rows::display_rows(&self.playlist, effective_view),
            &self.collapsed_albums,
        );
        // 组头歌手与总时长（三产品统一格式：▾ 专辑 - 歌手 (N首) (总时长)）。
        // 在闭包外按组预算好：闭包内不便同时借用 self.metadata_cache 与 self。
        // 键用 String（拥有所有权）：不借住 rows，后面过滤态的 rows.retain 才能可变借用。
        let mut header_artists: HashMap<String, String> = HashMap::new();
        let mut header_totals: HashMap<String, String> = HashMap::new();
        for row in &rows {
            let PlaylistRow::AlbumHeader {
                album,
                track_indices,
            } = row
            else {
                continue;
            };
            let durations: Vec<_> = track_indices
                .iter()
                .filter_map(|&i| self.playlist.items().get(i))
                .map(|item| {
                    let file_duration =
                        self.metadata_cache.get(&item.path).and_then(|m| m.duration);
                    match &item.cue {
                        Some(cue) => (Some(cue.start_ms), cue.end_ms, file_duration),
                        None => (None, None, file_duration),
                    }
                })
                .collect();
            let all_present = track_indices.len() == durations.len();
            let summary = tuneux_mediax::album_summary(&durations, !all_present);
            let artists = tuneux_mediax::album_artists(
                track_indices
                    .iter()
                    .filter_map(|&i| self.playlist.items().get(i))
                    .filter_map(|item| self.metadata_cache.get(&item.path))
                    .map(|m| m.artist.as_deref()),
                3,
            );
            // 歌手结论以「元数据读齐」为前提：只读到部分曲目时歌手名单
            // 不完整（4 位歌手只读到 2 位会显示「甲、乙」而非「群星」）。
            // 未读齐一律留空，读齐后再下结论。
            let artist_label = if !summary.complete {
                String::new()
            } else if artists.is_various {
                various_artists.clone()
            } else if !artists.names.is_empty() {
                artists.names.join("、")
            } else {
                unknown_artist.clone()
            };
            let total_label = if summary.complete {
                fmt_time(summary.total_secs as f64)
            } else {
                "--:--".to_string()
            };
            header_artists.insert(album.clone(), artist_label);
            header_totals.insert(album.clone(), total_label);
        }
        let filtered = self.playlist_filtered_indices();
        if filter_active {
            let keep: HashSet<usize> = filtered.iter().copied().collect();
            rows.retain(|row| match row {
                PlaylistRow::Track { item_index } => keep.contains(item_index),
                PlaylistRow::AlbumHeader { .. } => false,
            });
        }
        let sequences = playlist_rows::track_sequences(&self.playlist, effective_view);
        // 底部统计栏（三产品统一口径）：「共 N 首 · 总时长」；过滤时
        // 「匹配 N / 共 M 首 · 总时长」。时长未读齐显示 --:--。
        let durations: Vec<_> = self
            .playlist
            .items()
            .iter()
            .map(|item| {
                tuneux_mediax::item_duration_triple(
                    item,
                    self.metadata_cache.get(&item.path).and_then(|m| m.duration),
                )
            })
            .collect();
        let playlist_total = tuneux_mediax::playlist_summary(&durations, false);
        let footer_time = if playlist_total.complete {
            fmt_time(playlist_total.total_secs as f64)
        } else {
            "--:--".to_string()
        };
        let footer_text = tuneux_mediax::playlist_summary_text(
            &playlist_total,
            if filter_active {
                Some(filtered.len())
            } else {
                None
            },
            self.playlist.len(),
            &self.i18n.t("group.list_summary"),
            &self.i18n.t("group.list_summary_filtered"),
            &footer_time,
        );
        let playlist_frame = egui::Frame::central_panel(&ctx.style()).fill(palette.bg);
        let playlist_panel = egui::CentralPanel::default().frame(playlist_frame);
        playlist_panel.show(ctx, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "{}（{}）",
                        i18n.t("panel.playlist").into_owned(),
                        items.len()
                    ))
                    .monospace()
                    .color(palette.dim),
                );
                if ui.button(i18n.t("action.add").into_owned()).clicked() {
                    *action = Action::AddSelected;
                }
                if ui.button(i18n.t("action.remove").into_owned()).clicked() {
                    *action = Action::RemoveSelected;
                }
                if ui.button(i18n.t("action.clear").into_owned()).clicked() {
                    *action = Action::ClearPlaylist;
                }
                let filter_width = ui.available_width().clamp(60.0, 200.0);
                let filter_resp = ui.add(
                    egui::TextEdit::singleline(&mut self.playlist_filter)
                        .hint_text(i18n.t("playlist.filter").into_owned())
                        .desired_width(filter_width),
                );
                // 过滤框焦点持续到 Esc（口径同浏览器搜索框）：空框同帧让渡会使
                // 点击聚焦后无法输入任何字符。
                if filter_resp.has_focus()
                    && ctx.input(|input| input.key_pressed(egui::Key::Escape))
                {
                    filter_resp.surrender_focus();
                }
            });
            ui.separator();
            // 拖拽放置区：浏览器条目拖到此处即加入（空列表也可放置）。
            let (_drop_inner, dropped_payload) =
                ui.dnd_drop_zone::<DragEntry, _>(egui::Frame::default().inner_margin(0.0), |ui| {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            if items.is_empty() {
                                ui.label(
                                    egui::RichText::new(i18n.t("empty.playlist").into_owned())
                                        .color(palette.dim),
                                );
                            } else if rows.is_empty() {
                                ui.label(
                                    egui::RichText::new(i18n.t("search.none").into_owned())
                                        .color(palette.dim),
                                );
                            } else {
                                for row in &rows {
                                    match row {
                                        PlaylistRow::AlbumHeader {
                                            album,
                                            track_indices,
                                        } => {
                                            // 组头：折叠箭头 + 粗体专辑名 + 曲数；
                                            // 点击折叠 / 展开（不参与选中）。
                                            let collapsed = self.collapsed_albums.contains(album);
                                            let name = if album.is_empty() {
                                                unknown_album.clone()
                                            } else {
                                                album.clone()
                                            };
                                            let count = track_count_fmt
                                                .replace("{}", &track_indices.len().to_string());
                                            let arrow = if collapsed { "▸" } else { "▾" };
                                            let artist_label = header_artists
                                                .get(album)
                                                .cloned()
                                                .unwrap_or_default();
                                            let total_label = header_totals
                                                .get(album)
                                                .cloned()
                                                .unwrap_or_else(|| "--:--".to_string());
                                            let rich = egui::RichText::new(format!(
                                                "{arrow} {name} - {artist_label} ({count}) ({total_label})"
                                            ))
                                            .monospace()
                                            .size(14.0)
                                            .strong()
                                            .color(palette.fg);
                                            let response = ui::row::header_row(
                                                ui,
                                                egui::vec2(ui.available_width(), 22.0),
                                                rich,
                                            );
                                            if response.clicked() {
                                                *collapse = Some(album.clone());
                                            }
                                        }
                                        PlaylistRow::Track { item_index } => {
                                            let index = *item_index;
                                            let Some(item) = items.get(index) else {
                                                continue;
                                            };
                                            // 标题仿 fx：CUE 用 cue.title、非 CUE
                                            // 用元数据标题回落文件名去扩展名。
                                            let title = track_title(
                                                item,
                                                self.metadata_cache.get(&item.path),
                                            );
                                            // 序号：分组 = 专辑内 1..N，平铺 = 全局
                                            // 大排行；右对齐 + "." 仿 fx 列观感。
                                            let seq = sequences.get(&index).copied().unwrap_or(0);
                                            // 艺术家与时长（仿 fx 列口径）：CUE 用
                                            // PERFORMER / 区间长度；非 CUE 用元数据。
                                            let md = self.metadata_cache.get(&item.path);
                                            let artist = if let Some(cue) = &item.cue {
                                                cue.performer
                                                    .clone()
                                                    .or_else(|| md.and_then(|m| m.artist.clone()))
                                            } else {
                                                md.and_then(|m| m.artist.clone())
                                            }
                                            .unwrap_or_default();
                                            let duration = if let Some(cue) = &item.cue {
                                                match cue.end_ms {
                                                    Some(end) => fmt_time(
                                                        (end.saturating_sub(cue.start_ms)) as f64
                                                            / 1000.0,
                                                    ),
                                                    None => md
                                                        .and_then(|m| m.duration)
                                                        .map(|d| {
                                                            fmt_time(
                                                                (d - cue.start_ms as f64 / 1000.0)
                                                                    .max(0.0),
                                                            )
                                                        })
                                                        .unwrap_or_default(),
                                                }
                                            } else {
                                                md.and_then(|m| m.duration)
                                                    .map(fmt_time)
                                                    .unwrap_or_default()
                                            };
                                            let is_current =
                                                self.playlist.current_index() == Some(index);
                                            let icon = if is_current {
                                                if self.playing {
                                                    "▶"
                                                } else {
                                                    "‖"
                                                }
                                            } else {
                                                ""
                                            };
                                            let response = ui::row::playlist_track_row(
                                                ui,
                                                egui::Id::new(("playlist_row", index)),
                                                egui::vec2(ui.available_width(), 22.0),
                                                index == selected,
                                                seq,
                                                icon,
                                                &title,
                                                &artist,
                                                &duration,
                                                egui::Sense::click(),
                                            );
                                            if playlist_scroll && index == selected {
                                                response.scroll_to_me(Some(egui::Align::Center));
                                            }
                                            if response.clicked() {
                                                *select = Some(index);
                                            }
                                            if response.double_clicked() {
                                                *activate = Some(index);
                                            }
                                            // 右键菜单：播放 / 移除（作用于曲目行）。
                                            response.context_menu(|ui| {
                                                if ui.button(ctx_play_label.as_str()).clicked() {
                                                    *ctx_action = Some(PlaylistCtx::Play(index));
                                                    ui.close();
                                                }
                                                if ui.button(ctx_remove_label.as_str()).clicked() {
                                                    *ctx_action = Some(PlaylistCtx::Remove(index));
                                                    ui.close();
                                                }
                                            });
                                        }
                                    }
                                }
                            }
                        });
                    // 列表统计栏：靠左、次要色。过滤态的命中数已并入同一行文案。
                    ui.label(
                        egui::RichText::new(footer_text.clone())
                            .monospace()
                            .color(palette.dim),
                    );
                });
            if let Some(payload) = dropped_payload {
                *dropped = Some(payload.as_ref().clone());
            }
        });
        // 滚动跟随一次性：绘后清除。
        self.playlist_scroll_pending = false;
    }

    fn draw_menu(&mut self, ctx: &egui::Context, action: &mut Action) {
        let i18n = &self.i18n;
        let view = self.view;
        let media_keys_enabled = self.cfg.media_keys_enabled;
        let plugins = &self.plugins;
        let visual_index = self.visual_index;
        let skin_name = self.configured_skin().name;
        let palette = Palette::current(ctx);
        let menu_panel = egui::TopBottomPanel::top("menu_bar")
            .frame(egui::Frame::side_top_panel(&ctx.style()).fill(palette.menu_bg));
        menu_panel.show(ctx, |ui| {
            let custom_colors = palette.menu_bg != palette.bg || palette.menu_fg != palette.fg;
            theme::apply_menu_style(ui.style_mut(), palette);
            // 菜单栏字号：比正文（14）大一号，与其他面板标题一致、更易点读。
            for ts in ui.style_mut().text_styles.values_mut() {
                ts.size = (ts.size + 1.0).max(15.0);
            }
            let mut menu_bar = egui::MenuBar::new();
            if custom_colors {
                menu_bar = menu_bar.config(egui::containers::menu::MenuConfig::default().style(
                    egui::style::StyleModifier::new(move |style| {
                        theme::apply_menu_style(style, palette);
                    }),
                ));
            }
            menu_bar.ui(ui, |ui| {
                ui.menu_button(i18n.t("menu.file").into_owned(), |ui| {
                    if ui.button(i18n.t("menu.add_files").into_owned()).clicked() {
                        *action = Action::AddFiles;
                        ui.close();
                    }
                    if ui.button(i18n.t("menu.add_folder").into_owned()).clicked() {
                        *action = Action::AddFolder;
                        ui.close();
                    }
                    ui.separator();
                    if ui.button(i18n.t("menu.open_files").into_owned()).clicked() {
                        *action = Action::OpenFiles;
                        ui.close();
                    }
                    if ui.button(i18n.t("menu.open_folder").into_owned()).clicked() {
                        *action = Action::OpenFolder;
                        ui.close();
                    }
                    ui.menu_button(i18n.t("menu.recent").into_owned(), |ui| {
                        if ui
                            .button(i18n.t("menu.recent_files").into_owned())
                            .clicked()
                        {
                            *action = Action::RecentFiles;
                            ui.close();
                        }
                        if ui
                            .button(i18n.t("menu.recent_folders").into_owned())
                            .clicked()
                        {
                            *action = Action::RecentFolders;
                            ui.close();
                        }
                        if ui
                            .button(i18n.t("menu.recent_playlists").into_owned())
                            .clicked()
                        {
                            *action = Action::RecentPlaylists;
                            ui.close();
                        }
                    });
                    ui.separator();
                    let playlist_name = self
                        .state
                        .lists
                        .get(self.state.active)
                        .map(|list| list.name.as_str())
                        .unwrap_or("默认");
                    ui.label(format!("{}：{playlist_name}", i18n.t("playlist.current")));
                    if ui
                        .button(i18n.t("menu.new_playlist").into_owned())
                        .clicked()
                    {
                        *action = Action::NewPlaylist;
                        ui.close();
                    }
                    if ui
                        .button(i18n.t("menu.rename_playlist").into_owned())
                        .clicked()
                    {
                        *action = Action::RenamePlaylist;
                        ui.close();
                    }
                    if ui
                        .button(i18n.t("menu.duplicate_playlist").into_owned())
                        .clicked()
                    {
                        *action = Action::DuplicatePlaylist;
                        ui.close();
                    }
                    if ui
                        .button(i18n.t("menu.delete_playlist").into_owned())
                        .clicked()
                    {
                        *action = Action::DeletePlaylist;
                        ui.close();
                    }
                    if ui
                        .button(i18n.t("menu.rescan_playlist").into_owned())
                        .clicked()
                    {
                        *action = Action::RescanPlaylist;
                        ui.close();
                    }
                    if ui
                        .button(i18n.t("menu.remove_missing").into_owned())
                        .clicked()
                    {
                        *action = Action::RemoveMissing;
                        ui.close();
                    }
                    ui.separator();
                    if ui.button(i18n.t("action.add").into_owned()).clicked() {
                        *action = Action::AddSelected;
                        ui.close();
                    }
                    if ui.button(i18n.t("action.remove").into_owned()).clicked() {
                        *action = Action::RemoveSelected;
                        ui.close();
                    }
                    if ui.button(i18n.t("action.clear").into_owned()).clicked() {
                        *action = Action::ClearPlaylist;
                        ui.close();
                    }
                    ui.separator();
                    if ui.button(i18n.t("menu.quit").into_owned()).clicked() {
                        *action = Action::Quit;
                        ui.close();
                    }
                });
                ui.menu_button(i18n.t("menu.playback").into_owned(), |ui| {
                    if ui.button(i18n.t("menu.play_pause").into_owned()).clicked() {
                        *action = Action::TogglePlay;
                        ui.close();
                    }
                    if ui.button(i18n.t("menu.stop").into_owned()).clicked() {
                        *action = Action::Stop;
                        ui.close();
                    }
                    if ui.button(i18n.t("menu.prev").into_owned()).clicked() {
                        *action = Action::Prev;
                        ui.close();
                    }
                    if ui.button(i18n.t("menu.next").into_owned()).clicked() {
                        *action = Action::Next;
                        ui.close();
                    }
                });
                ui.menu_button(i18n.t("menu.bookmark").into_owned(), |ui| {
                    if ui.button(i18n.t("menu.bm_add").into_owned()).clicked() {
                        *action = Action::BookmarkAdd;
                        ui.close();
                    }
                    if ui.button(i18n.t("menu.bm_list").into_owned()).clicked() {
                        *action = Action::BookmarkList;
                        ui.close();
                    }
                });
                ui.menu_button(i18n.t("menu.effects").into_owned(), |ui| {
                    if ui.button(i18n.t("menu.eq").into_owned()).clicked() {
                        *action = Action::OpenEq;
                        ui.close();
                    }
                    if ui.button(i18n.t("menu.compressor").into_owned()).clicked() {
                        *action = Action::OpenCompressor;
                        ui.close();
                    }
                    ui.menu_button(i18n.t("menu.medium").into_owned(), |ui| {
                        for medium in PlaybackMedium::ALL {
                            let mark = if self.cfg.playback_medium == medium.as_str() {
                                "√ "
                            } else {
                                "  "
                            };
                            if ui
                                .button(format!("{mark}{}", i18n.t(medium_label(medium))))
                                .clicked()
                            {
                                *action = Action::SetMedium(medium);
                                ui.close();
                            }
                        }
                    });
                    let replay_mark = if self.cfg.replay_gain { "√ " } else { "  " };
                    if ui
                        .button(format!("{replay_mark}{}", i18n.t("menu.replaygain")))
                        .clicked()
                    {
                        *action = Action::ToggleReplayGain;
                        ui.close();
                    }
                    ui.separator();
                    if ui.button(i18n.t("menu.plugins").into_owned()).clicked() {
                        *action = Action::OpenPlugins;
                        ui.close();
                    }
                    if ui
                        .button(i18n.t("menu.reload_plugins").into_owned())
                        .clicked()
                    {
                        *action = Action::ReloadPlugins;
                        ui.close();
                    }
                });
                ui.menu_button(i18n.t("menu.view").into_owned(), |ui| {
                    let browser_mark = if view.left == LeftView::Browser {
                        "√ "
                    } else {
                        "  "
                    };
                    if ui
                        .button(format!(
                            "{browser_mark}{}",
                            i18n.t("menu.view_browser").into_owned()
                        ))
                        .clicked()
                    {
                        *action = Action::ShowBrowser;
                        ui.close();
                    }
                    let cover_mark = if view.left == LeftView::Cover {
                        "√ "
                    } else {
                        "  "
                    };
                    if ui
                        .button(format!(
                            "{cover_mark}{}",
                            i18n.t("menu.view_cover").into_owned()
                        ))
                        .clicked()
                    {
                        *action = Action::ToggleCover;
                        ui.close();
                    }
                    let lyrics_mark = if view.lyrics { "√ " } else { "  " };
                    if ui
                        .button(format!(
                            "{lyrics_mark}{}",
                            i18n.t("menu.view_lyrics").into_owned()
                        ))
                        .clicked()
                    {
                        *action = Action::ToggleLyrics;
                        ui.close();
                    }
                    let spectrum_label = format!(
                        "{}：{}",
                        i18n.t("menu.view_spectrum").into_owned(),
                        i18n.t(view.spectrum.label_key()).into_owned()
                    );
                    if ui.button(spectrum_label).clicked() {
                        *action = Action::CycleSpectrum;
                        ui.close();
                    }
                    ui.separator();
                    ui.menu_button(i18n.t("menu.visual").into_owned(), |ui| {
                        let builtin_mark = if visual_index.is_none() { "√ " } else { "  " };
                        if ui
                            .button(format!(
                                "{builtin_mark}{}",
                                i18n.t("menu.visual_builtin").into_owned()
                            ))
                            .clicked()
                        {
                            *action = Action::SetVisualBuiltin;
                            ui.close();
                        }
                        for (index, visual) in plugins.visuals.iter().enumerate() {
                            let mark = if visual_index == Some(index) {
                                "√ "
                            } else {
                                "  "
                            };
                            if ui.button(format!("{mark}{}", visual.stem)).clicked() {
                                *action = Action::SetVisual(index);
                                ui.close();
                            }
                        }
                    });
                });
                ui.menu_button(i18n.t("menu.settings").into_owned(), |ui| {
                    ui.menu_button(i18n.t("menu.skin").into_owned(), |ui| {
                        for name in skin_menu_names(&plugins.skins) {
                            let mark = if name == skin_name { "√ " } else { "  " };
                            if ui.button(format!("{mark}{name}")).clicked() {
                                *action = Action::SetSkin(name);
                                ui.close();
                            }
                        }
                    });
                    ui.menu_button(i18n.t("menu.lang").into_owned(), |ui| {
                        if ui.button(i18n.t("menu.lang_zh").into_owned()).clicked() {
                            *action = Action::SetLangZh;
                            ui.close();
                        }
                        if ui.button(i18n.t("menu.lang_en").into_owned()).clicked() {
                            *action = Action::SetLangEn;
                            ui.close();
                        }
                    });
                    ui.separator();
                    let mark = if media_keys_enabled { "√ " } else { "  " };
                    if ui
                        .button(format!("{mark}{}", i18n.t("menu.media_keys").into_owned()))
                        .clicked()
                    {
                        *action = Action::ToggleMediaKeys;
                        ui.close();
                    }
                    if ui.button(i18n.t("menu.command").into_owned()).clicked() {
                        *action = Action::OpenCommand;
                        ui.close();
                    }
                });
                ui.menu_button(i18n.t("menu.help").into_owned(), |ui| {
                    if ui.button(i18n.t("menu.about").into_owned()).clicked() {
                        *action = Action::About;
                        ui.close();
                    }
                });
            });
        });
    }

    fn draw_status(&mut self, ctx: &egui::Context, action: &mut Action, volume: &mut Option<f32>) {
        // 提示超时即清除（旧实现只停显不清，status 永驻）。
        if self
            .status
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() >= Duration::from_secs(3))
        {
            self.status = None;
        }
        let palette = Palette::current(ctx);
        let mut volume_value = self.cfg.volume;
        egui::TopBottomPanel::bottom("status_bar")
            .exact_height(30.0)
            .show(ctx, |ui| {
                // 整条手绘切分（不嵌套布局）：左 = 传输按钮 + 状态图标（固定宽），
                // 右 = 时间 | 循环/随机菜单 | 音量 N%（按文字实测宽），中间 = 进度条吃剩余。
                let full = ui.max_rect().shrink2(egui::vec2(6.0, 2.0));
                let font = egui::FontId::monospace(14.0);
                let painter = ui.painter_at(full);
                // —— 右段文字与菜单（先量宽）——
                let shuffle_s = if self.playlist.is_shuffle() {
                    self.i18n.t("status.shuffle").into_owned()
                } else {
                    String::new()
                };
                if self.duration <= 0.0 {
                    self.progress_drag_ratio = None;
                }
                let display_position = self
                    .progress_drag_ratio
                    .map(|ratio| (ratio.clamp(0.0, 1.0)) * self.duration)
                    .unwrap_or(self.position);
                let time_text = format!(
                    "{} / {}",
                    fmt_time(display_position),
                    fmt_time(self.duration)
                );
                let mode_text = format!("{}{} ▾", self.repeat_label(), shuffle_s);
                let volume_text = format!(
                    "{} {}%",
                    self.i18n.t("status.volume"),
                    (volume_value * 100.0) as u32
                );
                let time_galley = painter.layout_no_wrap(time_text, font.clone(), palette.dim);
                let mode_galley =
                    painter.layout_no_wrap(mode_text.clone(), font.clone(), palette.dim);
                let volume_galley = painter.layout_no_wrap(volume_text, font.clone(), palette.dim);
                let gap = 12.0;
                let slider_w = 90.0;
                let right_w = time_galley.size().x
                    + mode_galley.size().x
                    + volume_galley.size().x
                    + slider_w
                    + gap * 3.0;
                let right_x = full.right() - right_w;
                let mode_x = right_x + time_galley.size().x + gap;
                let volume_x = mode_x + mode_galley.size().x + gap;
                let mode_rect = egui::Rect::from_min_size(
                    egui::pos2(mode_x - 4.0, full.center().y - 10.0),
                    egui::vec2(mode_galley.size().x + 8.0, 20.0),
                );
                let current_shuffle = self.playlist.shuffle_mode();
                let mut mode_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(mode_rect)
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                mode_ui.menu_button(mode_text, |ui| {
                    let sequential = self.cfg.repeat == tuneux_mediax::RepeatMode::Off
                        && current_shuffle == tuneux_mediax::ShuffleMode::Off;
                    let mark = if sequential { "√ " } else { "  " };
                    if ui
                        .button(format!("{mark}{}", self.i18n.t("order.sequential")))
                        .clicked()
                    {
                        *action = Action::SetSequential;
                        ui.close();
                    }
                    ui.separator();
                    for (mode, key) in [
                        (tuneux_mediax::RepeatMode::Single, "order.repeat_one"),
                        (tuneux_mediax::RepeatMode::List, "order.repeat_all"),
                    ] {
                        let mark = if self.cfg.repeat == mode {
                            "√ "
                        } else {
                            "  "
                        };
                        if ui.button(format!("{mark}{}", self.i18n.t(key))).clicked() {
                            *action = Action::SetRepeat(mode);
                            ui.close();
                        }
                    }
                    ui.separator();
                    for (mode, key) in [
                        (tuneux_mediax::ShuffleMode::Albums, "order.shuffle_albums"),
                        (tuneux_mediax::ShuffleMode::Tracks, "order.shuffle_tracks"),
                        (tuneux_mediax::ShuffleMode::TrueRandom, "order.true_random"),
                    ] {
                        let mark = if self.cfg.shuffle_mode == mode.as_str() {
                            "√ "
                        } else {
                            "  "
                        };
                        if ui.button(format!("{mark}{}", self.i18n.t(key))).clicked() {
                            *action = Action::SetShuffle(mode);
                            ui.close();
                        }
                    }
                    for (mode, key) in [
                        (ScopedRandom::Artist, "order.shuffle_artist"),
                        (ScopedRandom::Genre, "order.shuffle_genre"),
                    ] {
                        let mark = if self.cfg.shuffle_mode == mode.as_str() {
                            "√ "
                        } else {
                            "  "
                        };
                        if ui.button(format!("{mark}{}", self.i18n.t(key))).clicked() {
                            *action = Action::SetScopedRandom(mode);
                            ui.close();
                        }
                    }
                });
                // 滑条（egui 控件，固定宽度）。
                let slider_rect = egui::Rect::from_min_size(
                    egui::pos2(full.right() - slider_w, full.center().y - 9.0),
                    egui::vec2(slider_w - 6.0, 18.0),
                );
                let mut slider_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(slider_rect)
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                let slider = egui::Slider::new(&mut volume_value, 0.0..=1.0)
                    .show_value(false)
                    .trailing_fill(true);
                if slider_ui.add(slider).changed() {
                    *volume = Some(volume_value);
                }
                // Painter::galley 以左上角定位：按行高垂直居中。
                painter.galley(
                    egui::pos2(right_x, full.center().y - time_galley.size().y / 2.0),
                    time_galley,
                    palette.dim,
                );
                painter.galley(
                    egui::pos2(volume_x, full.center().y - volume_galley.size().y / 2.0),
                    volume_galley,
                    palette.dim,
                );
                // —— 左段：传输按钮 + 状态图标 ——
                let mut left_x = full.left();
                let btn_rect = |x: f32| {
                    egui::Rect::from_min_size(
                        egui::pos2(x, full.center().y - 10.0),
                        egui::vec2(28.0, 20.0),
                    )
                };
                let mut b1 = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(btn_rect(left_x))
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                if b1
                    .add(egui::Button::new("⏮").small().frame(false))
                    .on_hover_text(self.i18n.t("action.prev").into_owned())
                    .clicked()
                {
                    *action = Action::Prev;
                }
                left_x += 28.0;
                let mut b2 = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(btn_rect(left_x))
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                if b2
                    .add(
                        egui::Button::new(if self.playing { "⏸" } else { "▶" })
                            .small()
                            .frame(false),
                    )
                    .clicked()
                {
                    *action = Action::TogglePlay;
                }
                left_x += 28.0;
                let mut b3 = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(btn_rect(left_x))
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                if b3
                    .add(egui::Button::new("⏹").small().frame(false))
                    .clicked()
                {
                    *action = Action::Stop;
                }
                left_x += 28.0;
                let mut b4 = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(btn_rect(left_x))
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                if b4
                    .add(egui::Button::new("⏭").small().frame(false))
                    .clicked()
                {
                    *action = Action::Next;
                }
                left_x += 34.0;
                // 状态图标（与 fx 同口径：[播] 绿 / [停] 灰）。
                let icon = if self.playing {
                    self.i18n.t("status.playing").into_owned()
                } else {
                    self.i18n.t("status.stopped").into_owned()
                };
                let icon_color = if self.playing {
                    palette.playing
                } else {
                    palette.dim
                };
                painter.text(
                    egui::pos2(left_x, full.center().y),
                    egui::Align2::LEFT_CENTER,
                    icon,
                    font.clone(),
                    icon_color,
                );
                left_x += 44.0;
                // —— 中段：字符进度条（剩余宽度，手绘 + 支持鼠标点击/拖动定位）——
                let bar_left = left_x + 4.0;
                let bar_right = right_x - 12.0;
                let advance = ui.fonts(|f| f.glyph_width(&font, 'M')).max(1.0);
                let cols = ((bar_right - bar_left) / advance).floor().max(0.0) as usize;
                if cols > 0 {
                    let bar_rect = egui::Rect::from_min_max(
                        egui::pos2(bar_left - 2.0, full.center().y - 9.0),
                        egui::pos2(bar_right + 2.0, full.center().y + 9.0),
                    );
                    let bar_resp = ui.interact(
                        bar_rect,
                        egui::Id::new("status_progress_bar"),
                        egui::Sense::click_and_drag(),
                    );
                    if self.duration > 0.0 {
                        if bar_resp.hovered() || bar_resp.dragged() {
                            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if bar_resp.dragged() {
                            if let Some(pos) = bar_resp.interact_pointer_pos() {
                                self.progress_drag_ratio =
                                    Some(progress_ratio_from_x(pos.x, bar_left, bar_right));
                            }
                        } else if bar_resp.drag_stopped() {
                            let final_ratio = bar_resp
                                .interact_pointer_pos()
                                .map(|pos| progress_ratio_from_x(pos.x, bar_left, bar_right))
                                .or(self.progress_drag_ratio);
                            self.progress_drag_ratio = None;
                            if let Some(target_ratio) = final_ratio {
                                *action = Action::SeekTo(target_ratio * self.duration);
                            }
                        } else if bar_resp.clicked() {
                            self.progress_drag_ratio = None;
                            if let Some(pos) = bar_resp.interact_pointer_pos() {
                                let target_ratio =
                                    progress_ratio_from_x(pos.x, bar_left, bar_right);
                                *action = Action::SeekTo(target_ratio * self.duration);
                            }
                        } else if let Some(pending_ratio) = self.progress_drag_ratio {
                            if !ctx.input(|input| input.pointer.primary_down()) {
                                self.progress_drag_ratio = None;
                                *action = Action::SeekTo(pending_ratio * self.duration);
                            }
                        }
                    }
                    let bg_alpha = if self.progress_drag_ratio.is_some() {
                        0.18
                    } else {
                        0.10
                    };
                    // 基线背板：进度条区铺一层极淡底色，保证字符在任何主题下
                    // 都有可见的承托（终端原生主题下 grid 色与底色过于接近时，
                    // 字符"画了却看不见"）。
                    painter.rect_filled(bar_rect, 2.0, palette.fg.gamma_multiply(bg_alpha));
                    let actual_ratio = if self.duration > 0.0 {
                        (self.position / self.duration).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let ratio = self.progress_drag_ratio.unwrap_or(actual_ratio);
                    let wave_str = progress_chars(ratio, cols, &self.track_envelope);
                    let pos_col = (ratio * cols as f64) as usize;
                    for (col, ch) in wave_str.chars().enumerate() {
                        // 已播段用柱体色；未播段用较亮的网格色（保证基线可见，
                        // 不能暗到与面板底色融为一体）。
                        let color = if col <= pos_col && self.duration > 0.0 {
                            palette.bar
                        } else {
                            palette.fg.gamma_multiply(0.55)
                        };
                        painter.text(
                            egui::pos2(bar_left + col as f32 * advance, full.center().y),
                            egui::Align2::LEFT_CENTER,
                            ch.to_string(),
                            font.clone(),
                            color,
                        );
                    }
                }
            });
        // 瞬时提示条（单独一帧高，不挤压状态栏布局）。
        if let Some((text, at)) = &self.status {
            if at.elapsed() < Duration::from_secs(3) {
                let palette = Palette::current(ctx);
                egui::TopBottomPanel::bottom("status_flash")
                    .exact_height(18.0)
                    .show(ctx, |ui| {
                        ui.label(
                            egui::RichText::new(text.clone())
                                .monospace()
                                .color(palette.dim),
                        );
                    });
            }
        }
    }

    /// 循环模式显示短标签（与 fx 同键：repeat.off/single/list）。
    fn repeat_label(&self) -> String {
        let key = match self.cfg.repeat {
            tuneux_mediax::RepeatMode::Off => "repeat.off",
            tuneux_mediax::RepeatMode::Single => "repeat.single",
            tuneux_mediax::RepeatMode::List => "repeat.list",
        };
        self.i18n.t(key).into_owned()
    }

    fn draw_function_bar(&mut self, ctx: &egui::Context) {
        let palette = Palette::current(ctx);
        let hint = self.i18n.t("fbar.hint").into_owned();
        egui::TopBottomPanel::bottom("function_bar").show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                let segments: Vec<&str> = hint.split(" · ").collect();
                for (index, segment) in segments.iter().enumerate() {
                    let (key, description) = segment.split_once(' ').unwrap_or((segment, ""));
                    ui.label(egui::RichText::new(key).monospace().color(palette.key));
                    if !description.is_empty() {
                        ui.label(
                            egui::RichText::new(description)
                                .monospace()
                                .color(palette.dim),
                        );
                    }
                    if index + 1 < segments.len() {
                        ui.label(egui::RichText::new("·").monospace().color(palette.dim));
                    }
                }
            });
        });
    }

    /// 命令输入条（`:` 唤起，Enter 执行、Esc 取消）。
    fn draw_command_bar(&mut self, ctx: &egui::Context) {
        if !self.command_open {
            return;
        }
        let palette = Palette::current(ctx);
        let i18n = &self.i18n;
        egui::TopBottomPanel::bottom("command_bar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(":").monospace().color(palette.fg));
                let response = ui.add(
                    egui::TextEdit::singleline(&mut self.command_input)
                        .hint_text(i18n.t("command.hint").into_owned())
                        .desired_width(f32::INFINITY),
                );
                if self.command_focus {
                    response.request_focus();
                    self.command_focus = false;
                }
            });
        });
    }

    /// 当前曲目属性弹窗：标题 / 表演者 / 专辑 / 扩展标签行（专辑艺术家、日期、碟号、
    /// 曲号、作曲、指挥、演奏者，有则显示）/ 时长 / 技术参数 / 路径。
    fn draw_properties(&mut self, ctx: &egui::Context) {
        if !self.properties_open {
            return;
        }
        let i18n = &self.i18n;
        // 行的文字与顺序由 mediax 统一给出（三产品逐字一致，含「标签: 值」分隔）。
        let mut rows: Vec<tuneux_mediax::metadata::PropertyRow> = self
            .metadata
            .as_ref()
            .map(|md| md.property_rows(self.current.as_deref(), |k| i18n.t(k).into_owned()))
            .unwrap_or_default();
        let (fallback_title, _, _, _) = self.track_info_lines();
        if let Some(cue) = &self.active_cue {
            // CUE 分轨：曲名与表演者取分轨信息（与顶部条同源）。
            if let Some(first) = rows.first_mut() {
                first.text = cue.title.clone();
            }
            if let Some(performer) = &cue.performer {
                if let Some(artist_row) = rows.get_mut(1) {
                    artist_row.text = tuneux_mediax::metadata::property_line(
                        &i18n.t("metadata.artist_label"),
                        performer,
                    );
                }
            }
        }
        if self.duration > 0.0 {
            // 时长以引擎为准：CUE 分轨是区间长度，文件总时长不对。
            if let Some(duration_row) = rows
                .iter_mut()
                .find(|row| row.kind == tuneux_mediax::metadata::PropertyRowKind::Duration)
            {
                duration_row.text = tuneux_mediax::metadata::property_line(
                    &i18n.t("prop.duration"),
                    &fmt_time(self.duration),
                );
            }
        }
        if rows.is_empty() {
            // 没有元数据（尚未解码）：仍给出曲名（CUE 分轨名或文件名）与路径。
            rows.push(tuneux_mediax::metadata::PropertyRow {
                text: fallback_title,
                kind: tuneux_mediax::metadata::PropertyRowKind::Title,
            });
            if let Some(path) = &self.current {
                rows.push(tuneux_mediax::metadata::PropertyRow {
                    text: tuneux_mediax::metadata::property_line(
                        &i18n.t("prop.path"),
                        &path.display().to_string(),
                    ),
                    kind: tuneux_mediax::metadata::PropertyRowKind::Path,
                });
            }
        }
        let mut close = false;
        let shown = ui::dialog::dialog(i18n.t("popup.properties").into_owned())
            .collapsible(false)
            .min_width(420.0)
            .default_width(460.0)
            .show(ctx, |ui| {
                let palette = Palette::current(ctx);
                let font = egui::FontId::monospace(14.0);
                for row in &rows {
                    if row.kind == tuneux_mediax::metadata::PropertyRowKind::Title {
                        ui.label(
                            egui::RichText::new(&row.text)
                                .monospace()
                                .size(15.0)
                                .color(palette.fg)
                                .strong(),
                        );
                        continue;
                    }
                    // 「标签: 值」在同一个文本作业里分两段颜色（标签暗、值亮）：
                    // 不用两个控件并排——并排间距由 item_spacing 决定，与 TUI 的
                    // 单个空格对不上；一个作业在任何系统的字体与 DPI 下与 TUI 同形。
                    let (head, value) = row
                        .text
                        .split_once(tuneux_mediax::PROPERTY_SEPARATOR)
                        .map_or((row.text.as_str(), ""), |(head, value)| (head, value));
                    let mut job = egui::text::LayoutJob::default();
                    job.append(
                        &tuneux_mediax::metadata::property_line(head, ""),
                        0.0,
                        egui::text::TextFormat {
                            font_id: font.clone(),
                            color: palette.dim,
                            ..Default::default()
                        },
                    );
                    job.append(
                        value,
                        0.0,
                        egui::text::TextFormat {
                            font_id: font.clone(),
                            color: palette.fg,
                            ..Default::default()
                        },
                    );
                    ui.label(job);
                }
                ui.add_space(6.0);
                if ui.button(i18n.t("common.close").into_owned()).clicked() {
                    close = true;
                }
            });
        let _ = shown;
        if close {
            self.properties_open = false;
        }
    }

    fn draw_about(&mut self, ctx: &egui::Context) {
        if !self.about_open {
            return;
        }
        let i18n = &self.i18n;
        let recenter = std::mem::take(&mut self.about_recenter);
        let width = ctx.screen_rect().width().min(560.0);
        let mut close = false;
        let shown = ui::dialog::dialog(i18n.t("menu.about").into_owned())
            .collapsible(false)
            .default_width(width)
            .recenter(recenter)
            .show(ctx, |ui| {
                ui.label(format!(
                    "tuneux-max · FreeYouth v{}",
                    env!("CARGO_PKG_VERSION")
                ));
                ui.label(i18n.t("about.desc").into_owned());
                ui.separator();
                ui.label(i18n.t("about.formats").into_owned());
                ui.label(i18n.t("about.offline").into_owned());
                ui.separator();
                ui.label(i18n.t("about.license").into_owned());
                ui.label(i18n.t("about.deps").into_owned());
                for key in [
                    "about.dep_audio",
                    "about.dep_gui",
                    "about.dep_common",
                    "about.dep_plugin",
                    "about.dep_platform",
                ] {
                    ui.label(i18n.t(key).into_owned());
                }
                ui.separator();
                ui.label(i18n.t("about.copyright").into_owned());
                ui.add_space(6.0);
                ui.label(i18n.t("about.close").into_owned());
                if ui.button(i18n.t("common.close").into_owned()).clicked() {
                    close = true;
                }
            });
        if shown.is_none() || close {
            self.about_open = false;
            self.about_recenter = true;
        }
    }
}

/// 路径是否可直接成为一条播放条目——转调 mediax 的条目判据（音频 / `.cue`）。
///
/// **`.m3u` 不在其中**：它是列表容器，调用方必须先经 `m3u::read_paths`
/// 展开成所引用的音频再逐条加入；把它当条目加入会使歌名显示成文件名。
/// 单文件入口守卫（expand_items）与加载期清洗共用本判据。
fn is_playable_path(path: &Path) -> bool {
    tuneux_mediax::m3u::is_playlist_item_path(path)
}

fn first_track_index(
    items: &[PlaylistItem],
    audio_path: &Path,
    first_start_ms: Option<u64>,
) -> Option<usize> {
    match first_start_ms {
        Some(start_ms) => items.iter().position(|item| {
            item.path == audio_path && item.cue.as_ref().map(|cue| cue.start_ms) == Some(start_ms)
        }),
        None => items.iter().position(|item| item.path == audio_path),
    }
}

fn entry_matches_query(entry: &Entry, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    query.is_empty() || entry.name().to_lowercase().contains(&query)
}

fn cue_relative_progress(position: f64, cue: &ActiveCue, fallback_end: f64) -> (f64, f64) {
    let file_end = cue.end.or(cue.file_duration).unwrap_or(fallback_end);
    let duration = (file_end - cue.start).max(0.0);
    ((position - cue.start).clamp(0.0, duration), duration)
}

fn cue_contains(item: &PlaylistItem, saved: Option<f64>) -> bool {
    let Some(cue) = &item.cue else {
        return true;
    };
    let Some(position) = saved.filter(|position| *position > 0.5) else {
        return true;
    };
    let start = cue.start_ms as f64 / 1000.0;
    let end = cue.end_ms.map(|ms| ms as f64 / 1000.0);
    position >= start && end.is_none_or(|end| position < end)
}

fn medium_label(medium: PlaybackMedium) -> &'static str {
    match medium {
        PlaybackMedium::None => "medium.none",
        PlaybackMedium::TapeClear => "medium.tape_clear",
        PlaybackMedium::TapeWhite => "medium.tape_white",
        PlaybackMedium::TapeClassic => "medium.tape_classic",
        PlaybackMedium::TapeAged => "medium.tape_aged",
        PlaybackMedium::VinylClean => "medium.vinyl_clean",
        PlaybackMedium::VinylDynamic => "medium.vinyl_dynamic",
        PlaybackMedium::VinylStandard => "medium.vinyl_standard",
        PlaybackMedium::VinylAged => "medium.vinyl_aged",
        _ => "medium.unknown",
    }
}

/// 取初次恢复的播放列表条目：多列表活跃列表优先，旧单列表兜底。
fn initial_items(state: &PlaylistState) -> Vec<PlaylistItem> {
    if let Some(list) = state.lists.get(state.active) {
        return list.items.clone();
    }
    state.items.clone()
}

/// 内置终端原生始终可选；藏青位于深蓝之后，缺件时前移且不与插件重名。
fn skin_menu_names(skins: &[plugins::LoadedSkin]) -> Vec<String> {
    let plugin_names: Vec<&str> = skins
        .iter()
        .filter(|loaded| loaded.name != "终端原生")
        .map(|loaded| loaded.name.as_str())
        .collect();
    let navy_index = plugin_names.len().min(3);
    let mut names = Vec::with_capacity(plugin_names.len() + 2);
    names.push("终端原生".to_string());
    names.extend(
        plugin_names[..navy_index]
            .iter()
            .map(|name| (*name).to_string()),
    );
    names.push(theme::NAVY_NAME.to_string());
    names.extend(
        plugin_names[navy_index..]
            .iter()
            .map(|name| (*name).to_string()),
    );
    names
}

/// 秒数格式化为 `m:ss`。
/// 时间格式化，与 tuneux / fx 同口径：**四舍五入**到整秒（避免 3.999 显示
/// 成 0:03），经共享数据层分解；满一小时进位为 `H:MM:SS`。
///
/// 旧实现截断且不进位小时——同一张 97 分钟的专辑，max 显示 `97:51`，
/// 两款 TUI 显示 `1:37:51`；组头 / 状态栏 / 曲目时长列三端不一致。
fn fmt_time(seconds: f64) -> String {
    // 取整与格式统一在 mediax（三产品同一实现）。
    tuneux_mediax::time::fmt_clock(seconds)
}

/// 在水平布局里放一列固定宽度、占满高度的子区。
/// 三桶频段最大值：低频 / 中频 / 高频（L/R 先平均合并为单声道，再逐桶取 MAX）。
/// 与 fx 频段面板同口径——取最大值保留桶内峰值能量，平均会把尖峰抹平。
fn band_maxima(spectrum: &[[f32; N_BANDS]; 2]) -> [f32; 3] {
    let mut buckets = [0.0f32; 3];
    let third = N_BANDS / 3;
    for (bucket, value) in buckets.iter_mut().enumerate() {
        let start = bucket * third;
        let end = if bucket == 2 { N_BANDS } else { start + third };
        for (left, right) in spectrum[0][start..end].iter().zip(&spectrum[1][start..end]) {
            *value = value.max(((left + right) * 0.5).clamp(0.0, 1.0));
        }
    }
    buckets
}

/// L/R 平均合并为单声道频谱（与 fx / 共享 TUI 渲染同口径），钳制到 0–1。
fn merge_spectrum_channels(spectrum: &[[f32; N_BANDS]; 2]) -> [f32; N_BANDS] {
    std::array::from_fn(|i| ((spectrum[0][i] + spectrum[1][i]) * 0.5).clamp(0.0, 1.0))
}

/// 频谱 / 峰值按显示列池化：列数不少于段数时补零直传；否则每列取区间
/// **最大值**（保留峰值，窄屏不丢尖峰）。
fn pool_to_columns(bands: &[f32], columns: usize) -> Vec<f32> {
    let n = bands.len();
    if columns >= n {
        let mut values = bands.to_vec();
        values.resize(columns, 0.0);
        return values;
    }
    let bands_per_col = n as f32 / columns as f32;
    (0..columns)
        .map(|col| {
            let start = ((col as f32 * bands_per_col) as usize).min(n);
            let end = (((col + 1) as f32 * bands_per_col) as usize)
                .min(n)
                .max(start + 1);
            bands[start..end].iter().copied().fold(0.0f32, f32::max)
        })
        .collect()
}

/// 柱高 / 峰高：能量 × 可用行数向上取整（非零能量至少占一行）。
fn column_height(value: f32, max_h: usize) -> usize {
    (value.clamp(0.0, 1.0) * max_h as f32).ceil() as usize
}

/// 频谱格类型（纯函数，单测守护峰帽行 / 柱身 / 实心填充语义）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpectrumCell {
    /// 留白。
    Blank,
    /// 柱身字符。
    Bar,
    /// 峰帽字符（只占峰高一行）。
    Peak,
    /// 实心柱身填充。
    SolidBar,
    /// 实心峰帽区间填充（柱顶与峰顶之间）。
    SolidPeak,
}

/// 按「距底行距」判定格类型：峰帽只占峰高行、柱身自底填到柱高；
/// 实心模式峰帽区间亦填充（与共享 TUI 渲染逐格同语义）。
fn spectrum_cell(bar_h: usize, peak_h: usize, from_bottom: usize, solid: bool) -> SpectrumCell {
    if solid {
        if peak_h > 0 && from_bottom > bar_h && from_bottom <= peak_h {
            SpectrumCell::SolidPeak
        } else if bar_h > 0 && from_bottom <= bar_h {
            SpectrumCell::SolidBar
        } else {
            SpectrumCell::Blank
        }
    } else if peak_h > 0 && from_bottom == peak_h {
        SpectrumCell::Peak
    } else if bar_h > 0 && from_bottom <= bar_h {
        SpectrumCell::Bar
    } else {
        SpectrumCell::Blank
    }
}

/// 推进 splitmix64 状态（与共享 TUI 渲染同源，字符随机口径一致）。
/// 波形进度字符：能量值 → 八阶半块字符（▁▂▃▄▅▆▇█）。
///
/// 与 fx 的 displayx::wave_char 同口径（增益 1.8x + 底部钳制 0.15）；
/// max 不依赖 displayx（009 红线：displayx 仅服务双 TUI），故本地副本。
fn wave_char(v: f32) -> char {
    let boosted = (v * 1.8).clamp(0.15, 1.0);
    match (boosted * 7.0).round().clamp(0.0, 7.0) as u32 {
        0 => '▁',
        1 => '▂',
        2 => '▃',
        3 => '▄',
        4 => '▅',
        5 => '▆',
        6 => '▇',
        _ => '█',
    }
}

/// 「关于」只响应键盘按下；按键抬起、鼠标和剪贴板事件均不关闭弹窗。
fn is_about_close_event(event: &egui::Event) -> bool {
    matches!(event, egui::Event::Key { pressed: true, .. })
}

/// 非文本输入态的退出事件：Ctrl/Cmd+Q、Ctrl/Cmd+C，以及 egui-winit
/// 将 Ctrl/Cmd+C 转换出的 Copy 事件。文本输入态由调用方先放行复制。
fn is_exit_shortcut_event(event: &egui::Event) -> bool {
    match event {
        egui::Event::Copy => true,
        egui::Event::Key { key, modifiers, .. } => {
            matches!(key, egui::Key::Q | egui::Key::C) && (modifiers.ctrl || modifiers.command)
        }
        _ => false,
    }
}

/// 允许长按连发的列表导航键（无 Ctrl/Cmd/Alt 修饰键）；
/// 切换、删除与播放动作键禁止 Repeat，防长按误操作。
fn is_repeatable_max_key(key: egui::Key, modifiers: egui::Modifiers) -> bool {
    if modifiers.ctrl || modifiers.command || modifiers.alt {
        return false;
    }
    matches!(
        key,
        egui::Key::ArrowUp
            | egui::Key::ArrowDown
            | egui::Key::K
            | egui::Key::J
            | egui::Key::PageUp
            | egui::Key::PageDown
    )
}

/// 将进度条上的指针横坐标映射为 `[0.0, 1.0]` 比例；宽度无效时返回 `0.0`。
fn progress_ratio_from_x(x: f32, bar_left: f32, bar_right: f32) -> f64 {
    let width = f64::from(bar_right - bar_left);
    if !x.is_finite() || !width.is_finite() || width <= 0.0 {
        return 0.0;
    }
    ((f64::from(x) - f64::from(bar_left)) / width).clamp(0.0, 1.0)
}

/// 状态栏字符进度条：波形包络 + 播放位置指示（与 fx 同口径）。
///
/// 位置格画 `●`（ratio∈(0,1)）；其余格按包络峰值 min-max 归一后取
/// [`wave_char`]；包络为空退化为平坦基线。max 本地副本（见 wave_char）。
fn progress_chars(ratio: f64, width: usize, envelope: &[f32]) -> String {
    if width == 0 {
        return String::new();
    }
    let pos = (ratio.clamp(0.0, 1.0) * width as f64) as usize;
    let pos = pos.min(width);
    let n_env = envelope.len().max(1);
    let mut s = String::with_capacity(width);
    // 包络全零（未播放 / 刚切曲）：画平坦基线 `▁`，不做 min-max 归一
    //（全零时 min==max，归一结果为 NaN，字符池会取到非法下标 → 整条不显示）。
    let all_zero = envelope.iter().all(|&v| v <= f32::EPSILON);
    if all_zero {
        for i in 0..width {
            if i == pos && ratio > 0.0 && ratio < 1.0 {
                s.push('●');
            } else {
                s.push(wave_char(0.0));
            }
        }
        return s;
    }
    let min_v = envelope.iter().cloned().fold(f32::INFINITY, f32::min);
    let max_v = envelope.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
    let range = (max_v - min_v).max(0.001);
    for i in 0..width {
        if i == pos && ratio > 0.0 && ratio < 1.0 {
            s.push('●');
        } else {
            let env_idx = (i * n_env / width.max(1)).min(n_env - 1);
            let norm = ((envelope[env_idx] - min_v) / range).clamp(0.0, 1.0);
            s.push(wave_char(norm));
        }
    }
    s
}

fn rng_next(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E3779B97F4A7C15);
    let mut value = *state;
    value = (value ^ (value >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94D049BB133111EB);
    value ^ (value >> 31)
}

fn spectrum_time_tick(time: f64) -> u64 {
    if !time.is_finite() || time <= 0.0 {
        0
    } else {
        (time * 10.0).floor() as u64
    }
}

/// 字符格频谱（egui painter 复刻共享 TUI 渲染语义）：逐列 max-pool、
/// 柱高 / 峰高、非实心逐格取池字符（100ms 时间槽种 splitmix64）、峰帽占一行、
/// 底行基线；实心模式背景填充竖柱 + 峰帽区间填充（单色皮肤）。
/// 字符风格 / 列宽 / 柱色 / 峰色 / 基线色均随皮肤令牌变化。
fn paint_spectrum_chars(
    ui: &egui::Ui,
    rect: egui::Rect,
    spectrum: &[f32],
    peaks: &[f32],
    time_tick: u64,
    palette: Palette,
) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    let is_stn = theme::active_skin()
        .as_ref()
        .is_some_and(theme::uses_stn_rendering);
    let font = egui::FontId::monospace(if is_stn { 20.0 } else { 12.0 });
    let advance = ui.fonts(|fonts| fonts.glyph_width(&font, 'M')).max(1.0);
    let row_h = if is_stn { 24.0 } else { 12.0 };
    // 实心模式柱 2 格 + 缝 1 格；字符模式列宽随风格（汉字 2 其余 1）。
    let col_width = if palette.block_spectrum {
        3
    } else {
        palette.bar_style.col_width().max(1)
    };
    let cell_w = advance * col_width as f32;
    let total_cols = (rect.width() / cell_w) as usize;
    let rows = (rect.height() / row_h) as usize;
    if total_cols == 0 || rows < 2 {
        return;
    }
    let bar_max_h = rows - 1;
    let n = spectrum.len().min(peaks.len());
    let active = total_cols.min(n);
    let display = pool_to_columns(&spectrum[..n], total_cols);
    let display_peaks = pool_to_columns(&peaks[..n], total_cols);
    let pool = palette.bar_style.pool();
    let mut rng = time_tick;
    let painter = ui.painter_at(rect);
    for row in 0..rows {
        let y = rect.top() + row as f32 * row_h;
        if row == rows - 1 {
            // 基线：实心 / 汉字列宽 2 画双格横線，其余单格。
            let baseline = if palette.block_spectrum || col_width == 2 {
                "──"
            } else {
                "─"
            };
            for col in 0..total_cols {
                painter.text(
                    egui::pos2(rect.left() + col as f32 * cell_w, y),
                    egui::Align2::LEFT_TOP,
                    baseline,
                    font.clone(),
                    palette.grid,
                );
            }
            continue;
        }
        let from_bottom = rows - 1 - row;
        for col in 0..active {
            let x = rect.left() + col as f32 * cell_w;
            let cell = spectrum_cell(
                column_height(display[col], bar_max_h),
                column_height(display_peaks[col], bar_max_h),
                from_bottom,
                palette.block_spectrum,
            );
            match cell {
                SpectrumCell::Blank => {}
                SpectrumCell::SolidBar | SpectrumCell::SolidPeak => {
                    let color = if cell == SpectrumCell::SolidBar {
                        palette.bar
                    } else {
                        palette.peak
                    };
                    painter.rect_filled(
                        egui::Rect::from_min_size(
                            egui::pos2(x, y),
                            egui::vec2(advance * 2.0, row_h),
                        ),
                        0.0,
                        color,
                    );
                }
                SpectrumCell::Bar | SpectrumCell::Peak => {
                    let ch = pool[(rng_next(&mut rng) as usize) % pool.len()];
                    let color = if cell == SpectrumCell::Peak {
                        palette.peak
                    } else {
                        palette.bar
                    };
                    if is_stn {
                        vu::paint_dot_text(
                            &painter,
                            egui::pos2(x, y),
                            egui::Align2::LEFT_TOP,
                            ch,
                            2.4,
                            color,
                        );
                    } else {
                        painter.text(
                            egui::pos2(x, y),
                            egui::Align2::LEFT_TOP,
                            ch,
                            font.clone(),
                            color,
                        );
                    }
                }
            }
        }
    }
}

/// 带边框 + 顶行标题的面板（与 fx `Block::borders(ALL).title(..)` 同构）：
/// 返回**内容区 rect**（标题下缘到面板底），调用方在其中手绘内容。
/// 标题独占顶行（约 20px），内容从其下缘起——标题与内容永不同行。
fn paint_bordered_panel(
    ui: &egui::Ui,
    rect: egui::Rect,
    title: std::borrow::Cow<'_, str>,
    palette: Palette,
) -> egui::Rect {
    let painter = ui.painter_at(rect);
    painter.rect_stroke(
        rect,
        2.0,
        egui::Stroke::new(1.0_f32, palette.border),
        egui::StrokeKind::Inside,
    );
    let title_font = egui::FontId::monospace(13.0);
    let title_h = ui.fonts(|f| f.row_height(&title_font)).max(14.0) + 4.0;
    painter.text(
        egui::pos2(rect.left() + 6.0, rect.top() + title_h / 2.0),
        egui::Align2::LEFT_CENTER,
        title,
        title_font,
        palette.border,
    );
    egui::Rect::from_min_max(
        egui::pos2(rect.left() + 6.0, rect.top() + title_h),
        egui::pos2(rect.right() - 6.0, rect.bottom() - 4.0),
    )
}

/// 左栏当前曲目框（与 fx 同构）：边框 + 顶行标题，内容区四行 = 状态+曲名 /
/// 演唱者 / 专辑 / 技术参数。全手绘：每行固定 y 步进，文本按列宽像素截断
/// （尾部省略号），任意窗口尺寸下不重叠、不换行。
#[allow(clippy::too_many_arguments)]
fn paint_track_panel(
    ui: &egui::Ui,
    rect: egui::Rect,
    palette: Palette,
    i18n: &tuneux_commonx::I18n,
    playing: bool,
    bitstream: bool,
    title: &str,
    artist: &str,
    album: &str,
    tech: &str,
) {
    let inner = paint_bordered_panel(ui, rect, i18n.t("panel.now_playing"), palette);
    let painter = ui.painter_at(inner);
    let row_h = (inner.height() / 4.0).max(1.0);
    let font = egui::FontId::monospace(14.0);
    // 状态前缀：播放/停止（绿/灰，与 fx 同口径）。
    let state_text = if playing {
        i18n.t("status.playing").into_owned()
    } else {
        i18n.t("status.stopped").into_owned()
    };
    let state_color = if playing {
        palette.playing
    } else {
        palette.dim
    };
    let lines: [(String, egui::Color32); 4] = [
        (format!("{state_text} {title}"), state_color),
        (format!("{}: {artist}", i18n.t("prop.artist")), palette.fg),
        (format!("{}: {album}", i18n.t("prop.album")), palette.fg),
        (
            tech.to_string(),
            if bitstream {
                palette.passthrough
            } else {
                palette.dim
            },
        ),
    ];
    for (index, (text, color)) in lines.iter().enumerate() {
        let y = inner.top() + index as f32 * row_h + row_h / 2.0;
        let fit = ui::row::truncate_to_px(&painter, text, inner.width(), &font);
        painter.text(
            egui::pos2(inner.left(), y),
            egui::Align2::LEFT_CENTER,
            fit,
            font.clone(),
            *color,
        );
    }
}

/// 在给定矩形内画竖条频谱。
/// 一行电平表（字符条，与 tuneux 同池同规则）：标签 + 乱码字符柱体。
///
/// 柱体每格一个字符（Matrix 默认池 `░▒▓█#@*+` 逐格随机；其余风格随
/// bar_style 池），空白格用 `·` 弱化；颜色按电平阈值（<60% 绿 / 60-85% 黄 /
/// ≥85% 红，与 TUI 同阈值）。`seed` 由调用方按时间槽生成，与重绘次数无关。
fn paint_meter(
    ui: &egui::Ui,
    rect: egui::Rect,
    label: &str,
    value: f32,
    palette: Palette,
    seed: u64,
) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    let painter = ui.painter_at(rect);
    let font = egui::FontId::monospace(14.0);
    let advance = ui.fonts(|f| f.glyph_width(&font, 'M')).max(1.0);
    let col_w = palette.bar_style.col_width().max(1);
    let cell_w = advance * col_w as f32;

    // STN 点阵字形与普通等宽字体 advance 不同，柱体必须按实际字形宽度起排。
    let level = value.clamp(0.0, 1.0);
    let label_text = format!("{label} {:3}% ", (level * 100.0) as u32);
    let is_stn = theme::active_skin()
        .as_ref()
        .is_some_and(theme::uses_stn_rendering);
    let label_w = if is_stn {
        vu::dot_text_width(&label_text, 2.0)
    } else {
        label_text.chars().count() as f32 * advance
    };
    if is_stn {
        vu::paint_dot_text(
            &painter,
            rect.left_center(),
            egui::Align2::LEFT_CENTER,
            &label_text,
            2.0,
            palette.border,
        );
    } else {
        painter.text(
            rect.left_center(),
            egui::Align2::LEFT_CENTER,
            label_text,
            font.clone(),
            palette.border,
        );
    }

    let bar_cols = ((rect.width() - label_w) / cell_w).floor().max(0.0) as usize;
    if bar_cols == 0 {
        return;
    }
    let active = (level * bar_cols as f32).ceil() as usize;
    // 阈值色与 TUI 同口径（<60% 低档 / 60-85% 中档 / ≥85% 高档）。
    let color = if level < 0.6 {
        palette.level_low
    } else if level < 0.85 {
        palette.level_mid
    } else {
        palette.level_high
    };
    // 字符池：Matrix（默认）用方块渐进 + 散点池；其余风格随 bar_style。
    const MATRIX_POOL: &[char] = &['░', '▒', '▓', '█', '#', '@', '*', '+'];
    let style_pool: &[&str] = if palette.bar_style == BarStyle::Matrix {
        &["░", "▒", "▓", "█", "#", "@", "*", "+"]
    } else {
        palette.bar_style.pool()
    };
    let mut rng = seed;
    for col in 0..bar_cols {
        let x = rect.left() + label_w + col as f32 * cell_w;
        let (ch, fg) = if col < active {
            let ch = if palette.bar_style == BarStyle::Matrix {
                MATRIX_POOL[(rng_next(&mut rng) as usize) % MATRIX_POOL.len()].to_string()
            } else {
                style_pool[(rng_next(&mut rng) as usize) % style_pool.len()].to_string()
            };
            (ch, color)
        } else {
            ("·".to_string(), palette.dim)
        };
        if is_stn {
            vu::paint_dot_text(
                &painter,
                egui::pos2(x, rect.center().y),
                egui::Align2::LEFT_CENTER,
                &ch,
                2.0,
                fg,
            );
        } else {
            painter.text(
                egui::pos2(x, rect.center().y),
                egui::Align2::LEFT_CENTER,
                ch,
                font.clone(),
                fg,
            );
        }
    }
}

/// 三行横向频段条（字符条，与 tuneux 同池同规则）：显示序由调用方
/// 给定（高在上 / 中 / 低在下），颜色随桶走；柱体每格一个字符，
/// Matrix（默认）用方块渐进池 `█▓▒░` 按柱位均匀渐变（越左越实），
/// 其余风格随 bar_style 池逐格随机；空白格 `·` 弱化。
fn paint_bands(
    ui: &egui::Ui,
    rect: egui::Rect,
    rows: &[(String, f32, egui::Color32)],
    palette: Palette,
    seed: u64,
) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 || rows.is_empty() {
        return;
    }
    let painter = ui.painter_at(rect);
    let font = egui::FontId::monospace(14.0);
    let advance = ui.fonts(|f| f.glyph_width(&font, 'M')).max(1.0);
    let col_w = palette.bar_style.col_width().max(1);
    let cell_w = advance * col_w as f32;
    let row_height = rect.height() / rows.len() as f32;
    let is_stn = theme::active_skin()
        .as_ref()
        .is_some_and(theme::uses_stn_rendering);
    // STN 中文标签与点阵柱之间增加 12px 间距；其他皮肤保持 TUI 的 2 列口径。
    let label_w = 2.0 * advance + if is_stn { 12.0 } else { 0.0 };
    let bar_cols = ((rect.width() - label_w) / cell_w).floor().max(0.0) as usize;
    // Matrix 渐变池：按柱位均匀分布（越左越实）；其余风格随池逐格随机。
    const BAND_MATRIX_POOL: &[&str] = &["█", "▓", "▒", "░"];
    let matrix = palette.bar_style == BarStyle::Matrix;
    let style_pool: &[&str] = if matrix {
        BAND_MATRIX_POOL
    } else {
        palette.bar_style.pool()
    };
    let mut rng = seed;
    for (index, (label, value, color)) in rows.iter().enumerate() {
        let y = rect.top() + index as f32 * row_height + row_height / 2.0;
        painter.text(
            egui::pos2(rect.left(), y),
            egui::Align2::LEFT_CENTER,
            label,
            font.clone(),
            palette.dim,
        );
        if bar_cols == 0 {
            continue;
        }
        let active = (value.clamp(0.0, 1.0) * bar_cols as f32).ceil() as usize;
        for col in 0..bar_cols {
            let x = rect.left() + label_w + col as f32 * cell_w;
            let (ch, fg) = if col < active {
                let ch = if matrix {
                    style_pool[((col * style_pool.len()) / bar_cols).min(style_pool.len() - 1)]
                } else {
                    style_pool[(rng_next(&mut rng) as usize) % style_pool.len()]
                };
                (ch, *color)
            } else {
                ("·", palette.dim)
            };
            if is_stn {
                vu::paint_dot_text(
                    &painter,
                    egui::pos2(x, y),
                    egui::Align2::LEFT_CENTER,
                    ch,
                    2.0,
                    fg,
                );
            } else {
                painter.text(
                    egui::pos2(x, y),
                    egui::Align2::LEFT_CENTER,
                    ch,
                    font.clone(),
                    fg,
                );
            }
        }
    }
}

/// 插件管理页的分组展示（标题 + 若干行 / 空态）。
fn plugin_section(ui: &mut egui::Ui, label: &str, none: &str, lines: &[String]) {
    ui.label(egui::RichText::new(label).monospace());
    if lines.is_empty() {
        ui.label(none.to_string());
    } else {
        for line in lines {
            ui.label(egui::RichText::new(line).monospace());
        }
    }
    ui.separator();
}

/// 把 egui 按键事件规范化为与 `commonx::keymap` 同口径的键描述。
fn key_desc(key: egui::Key, modifiers: egui::Modifiers) -> Option<String> {
    let base = match key {
        egui::Key::Space => "space",
        egui::Key::Tab => "tab",
        egui::Key::Enter => "enter",
        egui::Key::Escape => "esc",
        egui::Key::Backspace => "backspace",
        egui::Key::ArrowUp => "up",
        egui::Key::ArrowDown => "down",
        egui::Key::ArrowLeft => "left",
        egui::Key::ArrowRight => "right",
        egui::Key::Home => "home",
        egui::Key::End => "end",
        egui::Key::Plus => "+",
        egui::Key::Equals => "=",
        egui::Key::Minus => "-",
        other => {
            let name = format!("{other:?}");
            if name.len() == 1 && name.chars().all(|c| c.is_ascii_alphabetic()) {
                return Some(format_key_desc(&name.to_ascii_lowercase(), modifiers));
            }
            return None;
        }
    };
    Some(format_key_desc(base, modifiers))
}

/// 组合修饰符与键名（shift 仅对单字母有意义，与 commonx 口径一致）。
fn format_key_desc(base: &str, modifiers: egui::Modifiers) -> String {
    let mut out = String::new();
    let letter = base.chars().count() == 1 && base.chars().all(|c| c.is_ascii_alphabetic());
    if modifiers.shift && letter {
        out.push_str("shift+");
    }
    if modifiers.ctrl || modifiers.command {
        out.push_str("ctrl+");
    }
    if modifiers.alt {
        out.push_str("alt+");
    }
    out.push_str(base);
    out
}

/// 播放列表过滤匹配：空过滤恒真；匹配文件名 / 路径 / 专辑 / CUE 标题。
/// 曲目标题（与 fx 同口径）：CUE 分轨用 `cue.title`（纯 cue 标题，不拼文件名）；
/// 非 CUE 用元数据标题，缺失回落**文件名去扩展名**。元数据读取与平台无关，
/// 三 OS 天然一致，不加平台分支。
fn track_title(item: &PlaylistItem, md: Option<&TrackMetadata>) -> String {
    if let Some(cue) = &item.cue {
        return cue.title.clone();
    }
    md.and_then(|meta| meta.title.clone()).unwrap_or_else(|| {
        item.path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| item.path.display().to_string())
    })
}

fn playlist_matches(filter: &str, item: &PlaylistItem) -> bool {
    let filter = filter.trim().to_lowercase();
    if filter.is_empty() {
        return true;
    }
    let mut haystack = item.path.display().to_string().to_lowercase();
    if let Some(album) = &item.album {
        haystack.push('\n');
        haystack.push_str(&album.to_lowercase());
    }
    if let Some(cue) = &item.cue {
        haystack.push('\n');
        haystack.push_str(&cue.title.to_lowercase());
        if let Some(performer) = &cue.performer {
            haystack.push('\n');
            haystack.push_str(&performer.to_lowercase());
        }
    }
    haystack.contains(&filter)
}

/// 在可用区域内等比缩放纹理。
fn fit_size(texture: egui::Vec2, available: egui::Vec2) -> egui::Vec2 {
    if texture.x <= 0.0 || texture.y <= 0.0 || available.x <= 0.0 || available.y <= 0.0 {
        return egui::Vec2::ZERO;
    }
    let scale = (available.x / texture.x).min(available.y / texture.y);
    (texture * scale).max(egui::Vec2::splat(1.0))
}

fn paint_stn_screen_overlay(ctx: &egui::Context) {
    let rect = ctx.screen_rect();
    egui::Area::new("stn_screen_overlay".into())
        .order(egui::Order::Foreground)
        .fixed_pos(rect.min)
        .interactable(false)
        .show(ctx, |ui| {
            vu::paint_stn_overlay(ui, rect, Palette::current(ctx));
        });
}

impl eframe::App for MaxApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.ensure_media_loaded(ctx);
        self.poll_engine();
        self.poll_browser_search();
        self.drain_scan_results();
        self.drain_metadata_cache();
        // 封面墙缩略图：每帧有界合入后台池的结果（请求只在封面墙视图提交）；
        // 池在途时下方保持轮询重绘，让封面随结果陆续出现。
        self.drain_cover_wall_thumbs(16);
        self.sync_scoped_random();
        // 搜索防抖到期且无在途任务才启动后台扫描。
        if self.browser_search.active()
            && self.browser_search.job.is_none()
            && self
                .search_debounce
                .is_some_and(|at| at.elapsed() >= Duration::from_millis(200))
        {
            self.start_browser_search();
        }
        self.poll_media_keys();
        self.tick_visual();
        self.handle_shortcuts(ctx);
        let mut action = Action::None;
        let mut select_browser = None;
        let mut activate_browser = None;
        let mut select_playlist = None;
        let mut activate_playlist = None;
        let mut volume = None;
        let mut browser_ctx = None;
        let mut playlist_ctx = None;
        let mut dropped = None;

        self.draw_function_bar(ctx);
        self.draw_status(ctx, &mut action, &mut volume);
        self.draw_command_bar(ctx);
        self.draw_spectrum_panel(ctx);
        self.draw_menu(ctx, &mut action);
        self.draw_top_strip(ctx);
        // 拖拽在途：全屏会隐藏播放列表放置区而静默丢弃拖放，先回落半屏
        // （口径同 b / c / l），让松手由播放列表接收。
        self.view.dock_if_dragging(ctx);
        // 全屏频谱占满工作区：左面板、歌词与播放列表本帧不绘制。
        if self.view.spectrum == SpectrumView::Full {
            self.draw_full_spectrum(ctx);
        } else {
            self.draw_left_panel(
                ctx,
                &mut select_browser,
                &mut activate_browser,
                &mut browser_ctx,
            );
            self.draw_lyrics_panel(ctx);
            let mut collapse_album = None;
            self.draw_playlist(
                ctx,
                &mut action,
                &mut select_playlist,
                &mut activate_playlist,
                &mut playlist_ctx,
                &mut dropped,
                &mut collapse_album,
            );
            if let Some(album) = collapse_album {
                if !self.collapsed_albums.remove(&album) {
                    self.collapsed_albums.insert(album);
                }
            }
        }
        self.draw_about(ctx);
        self.draw_properties(ctx);
        self.draw_add_dialog(ctx);
        self.draw_menu_dialog(ctx);
        self.draw_eq_dialog(ctx);
        self.draw_comp_dialog(ctx);
        self.draw_bookmarks_dialog(ctx);
        self.draw_plugins_dialog(ctx);
        paint_stn_screen_overlay(ctx);

        if let Some(index) = select_browser {
            self.focus_panel = FocusPanel::Browser;
            if self.browser_search.active() {
                self.browser_search.selected = index;
            } else {
                self.browser.select(index);
            }
        }
        if let Some(index) = activate_browser {
            self.focus_panel = FocusPanel::Browser;
            if self.browser_search.active() {
                self.activate_browser_search_result(index);
            } else {
                self.activate_browser_entry(index);
            }
        }
        if let Some(index) = select_playlist {
            self.focus_panel = FocusPanel::Playlist;
            self.playlist_sel = index;
        }
        if let Some(index) = activate_playlist {
            self.focus_panel = FocusPanel::Playlist;
            self.play_index(index);
        }
        if let Some(ctx_action) = browser_ctx {
            self.apply_browser_ctx(ctx_action);
        }
        if let Some(ctx_action) = playlist_ctx {
            self.apply_playlist_ctx(ctx_action);
        }
        if let Some(entry) = dropped {
            self.add_dropped(entry);
        }
        if let Some(value) = volume {
            self.set_volume(value);
        }
        self.apply_action(ctx, action);

        if self.last_save.elapsed() >= Duration::from_secs(5) {
            self.persist();
            self.last_save = Instant::now();
        }
        let title = self
            .current
            .as_ref()
            .and_then(|path| path.file_name())
            .map(|name| format!("{} - tuneux-max", name.to_string_lossy()))
            .unwrap_or_else(|| "tuneux-max".to_string());
        if title != self.last_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.last_title = title;
        }
        // 播放中 100ms；空闲但媒体键监听/后台搜索在途时也要持续轮询，
        // 否则暂停后按媒体键 Play 没有 winit 事件，主循环不会醒来。
        if self.playing {
            ctx.request_repaint_after(Duration::from_millis(100));
        } else if self.search_debounce.is_some()
            || !self.metadata_pending.is_empty()
            || !self.cover_wall_pending.is_empty()
            || self.scan_pool.pending() > 0
        {
            // 搜索防抖、目录扫描与标签回填都依赖持续轮询，空闲时也要唤醒。
            ctx.request_repaint_after(Duration::from_millis(50));
        } else if self.media_keys.is_some()
            || self.browser_search.job.is_some()
            || self.status.is_some()
        {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.persist();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 左面板视图循环（`c` 键与命令动作共用同一 `cycle`）：
    /// 浏览器 → 当前封面 → 封面墙 → 浏览器，不丢第三态。
    #[test]
    fn left_view_cycle_covers_cover_wall() {
        let v = LeftView::Browser;
        let v = v.cycle();
        assert!(matches!(v, LeftView::Cover));
        let v = v.cycle();
        assert!(matches!(v, LeftView::CoverWall), "第二态应是封面墙");
        let v = v.cycle();
        assert!(matches!(v, LeftView::Browser), "第三态应回到浏览器");
    }

    #[test]
    fn host_skin_overrides_use_resolved_skin_identity() {
        let mut navy = theme::Skin::navy();
        let original_navy = navy.clone();
        MaxApp::apply_host_skin_overrides(&mut navy);
        assert_eq!(navy, original_navy);

        let mut terminal = theme::Skin::named("终端原生");
        let original_terminal = terminal.clone();
        MaxApp::apply_host_skin_overrides(&mut terminal);
        assert_eq!(terminal, original_terminal);

        let mut classic = theme::Skin::named("经典青");
        classic.band_mid = Some(egui::Color32::LIGHT_GREEN);
        MaxApp::apply_host_skin_overrides(&mut classic);
        assert_eq!(classic.bg, Some(egui::Color32::BLACK));
        assert_eq!(classic.band_low, Some(egui::Color32::LIGHT_GREEN));

        let mut deepblue = theme::Skin::named("深蓝");
        MaxApp::apply_host_skin_overrides(&mut deepblue);
        let palette = deepblue.palette();
        assert_eq!(palette.menu_bg, egui::Color32::from_rgb(0x00, 0xaa, 0xaa));
        assert_eq!(palette.menu_fg, egui::Color32::WHITE);
        assert_eq!(palette.dialog_bg, egui::Color32::from_rgb(0xaa, 0xaa, 0xaa));
        assert_eq!(palette.dialog_fg, egui::Color32::BLACK);
        assert_eq!(palette.playing, egui::Color32::from_rgb(0x55, 0xff, 0x55));
        assert_eq!(
            palette.level_high,
            egui::Color32::from_rgb(0xff, 0x55, 0x55)
        );
        let dos_yellow = egui::Color32::from_rgb(0xff, 0xff, 0x55);
        assert_eq!(palette.band_low, dos_yellow);
        assert_eq!(palette.band_mid, dos_yellow);
        assert_eq!(palette.band_high, dos_yellow);

        let mut graywhite = theme::Skin::named("灰白");
        MaxApp::apply_host_skin_overrides(&mut graywhite);
        assert_eq!(graywhite.bg, Some(theme::STN_BACKGROUND));
        assert_eq!(graywhite.playing, Some(theme::STN_INK));

        let original_peak = egui::Color32::from_rgb(0x75, 0x5b, 0x70);
        let mut dimcolor = theme::Skin::named("暗彩");
        dimcolor.fg = Some(egui::Color32::from_rgb(0x2d, 0x35, 0x2d));
        dimcolor.peak = Some(original_peak);
        dimcolor.bar = Some(egui::Color32::from_rgb(0x41, 0x70, 0x6c));
        MaxApp::apply_host_skin_overrides(&mut dimcolor);
        assert_eq!(dimcolor.playing, dimcolor.fg);
        assert_eq!(dimcolor.peak, Some(original_peak.gamma_multiply(0.78)));
        assert!(theme::uses_stn_rendering(&dimcolor));
        assert!(!theme::is_stn_graywhite(&dimcolor));
    }

    #[test]
    fn skin_menu_keeps_terminal_native_and_dedupes_plugin() {
        let loaded = |name: &str| plugins::LoadedSkin {
            stem: format!("皮肤-{name}"),
            name: name.to_string(),
            skin: theme::Skin::named(name),
        };
        let skins = vec![
            loaded("终端原生"),
            loaded("磷光绿"),
            loaded("经典青"),
            loaded("深蓝"),
            loaded("黑白"),
        ];
        assert_eq!(
            skin_menu_names(&skins).join("/"),
            "终端原生/磷光绿/经典青/深蓝/藏青/黑白"
        );
        assert_eq!(skin_menu_names(&[]).join("/"), "终端原生/藏青");
    }

    #[test]
    fn spectrum_randomness_uses_time_not_repaint_count() {
        assert_eq!(spectrum_time_tick(0.01), spectrum_time_tick(0.09));
        assert_ne!(spectrum_time_tick(0.09), spectrum_time_tick(0.10));
        assert_eq!(spectrum_time_tick(1.25), 12);
        assert_eq!(spectrum_time_tick(f64::NAN), 0);
        assert_eq!(spectrum_time_tick(-1.0), 0);
    }

    /// 播放列表条目准入：音频 / .cue 放行；封面图等非音频拒绝；
    /// **.m3u 也拒绝**——它是列表容器，必须先展开成所引用的音频。
    ///
    /// 回归两例真实缺陷：①单文件入口的兜底分支曾把任意文件包成条目，
    /// 专辑目录的 cover.jpg 混入列表；②整个 .m3u 文件被当成一条曲目
    /// （歌名显示成「Linkin Park - Hybrid Theory (2012 REMASTERED)」）。
    #[test]
    fn only_playable_paths_enter_playlist() {
        assert!(is_playable_path(Path::new("/m/a.flac")));
        assert!(
            is_playable_path(Path::new("/m/A.FLAC")),
            "扩展名大小写不敏感"
        );
        assert!(is_playable_path(Path::new("/m/album.cue")));
        assert!(
            !is_playable_path(Path::new("/m/list.m3u8")),
            "m3u 不得直接成为条目"
        );
        assert!(!is_playable_path(Path::new("/m/cover.jpg")));
        assert!(!is_playable_path(Path::new("/m/cover.png")));
        assert!(!is_playable_path(Path::new("/m/notes.txt")));
        assert!(!is_playable_path(Path::new("/m/00.Info.nfo")));
        assert!(!is_playable_path(Path::new("/m/noext")));
    }

    #[test]
    fn fmt_time_formats_minutes() {
        assert_eq!(fmt_time(0.0), "0:00");
        assert_eq!(fmt_time(65.4), "1:05");
        assert_eq!(fmt_time(-3.0), "0:00");
    }

    /// 时间格式与 tuneux / fx 同口径（三产品组头 / 状态栏 / 时长列一致）。
    ///
    /// 回归：旧实现截断且不进位小时——同一张 97 分钟的专辑，max 显示
    /// `97:51`，两款 TUI 显示 `1:37:51`；59.7 秒被截成 `0:59` 而非 `1:00`。
    #[test]
    fn fmt_time_matches_tui_convention() {
        // 四舍五入，不是截断。
        assert_eq!(fmt_time(59.7), "1:00", "59.7s 应进位为 1:00，而非截成 0:59");
        assert_eq!(fmt_time(3.999), "0:04");
        assert_eq!(fmt_time(3.4), "0:03");
        // 满一小时进位为 H:MM:SS。
        assert_eq!(fmt_time(3600.0), "1:00:00");
        assert_eq!(fmt_time(3661.0), "1:01:01");
        // 真实样本：GTA VI 专辑组头 5871 秒——与 mediax 汇总测试同一组数据。
        assert_eq!(fmt_time(5871.0), "1:37:51");
    }

    #[test]
    fn initial_items_prefers_active_saved_list() {
        let state = PlaylistState {
            lists: vec![SavedList {
                name: "默认".to_string(),
                items: vec![PlaylistItem {
                    path: PathBuf::from("/music/a.flac"),
                    album: None,
                    track_number: None,
                    cue: None,
                }],
                current: None,
                current_cue: None,
                shuffle: false,
                shuffle_mode: "off".to_string(),
                scoped_random: String::new(),
                source_dirs: Vec::new(),
            }],
            ..PlaylistState::default()
        };
        assert_eq!(initial_items(&state).len(), 1);
    }

    #[test]
    fn spectrum_view_cycles_and_ratios() {
        assert_eq!(SpectrumView::Hidden.next(), SpectrumView::Half);
        assert_eq!(SpectrumView::Half.next(), SpectrumView::Full);
        assert_eq!(SpectrumView::Full.next(), SpectrumView::Vu);
        assert_eq!(SpectrumView::Vu.next(), SpectrumView::Meter);
        assert_eq!(SpectrumView::Meter.next(), SpectrumView::Hidden);
        // 关与全屏不停靠：全屏占满整个工作区（较双 TUI 更彻底，左面板也让位）。
        assert!(SpectrumView::Hidden.docked_height_ratio().is_none());
        assert!(SpectrumView::Full.docked_height_ratio().is_none());
        let half = SpectrumView::Half.docked_height_ratio().unwrap();
        let vu = SpectrumView::Vu.docked_height_ratio().unwrap();
        let meter = SpectrumView::Meter.docked_height_ratio().unwrap();
        assert!(half < vu && vu < meter && meter < 1.0);
    }

    #[test]
    fn full_spectrum_toggles_by_double_click_and_yields_to_workspace_panels() {
        assert_eq!(SpectrumView::Half.toggle_full(), SpectrumView::Full);
        assert_eq!(SpectrumView::Full.toggle_full(), SpectrumView::Half);
        let mut view = ViewState {
            spectrum: SpectrumView::Full,
            lyrics: false,
            left: LeftView::CoverWall,
        };
        view.dock_if_full();
        assert_eq!(
            view.spectrum,
            SpectrumView::Half,
            "全屏频谱应回落到半屏停靠"
        );
        assert_eq!(view.left, LeftView::CoverWall, "左面板状态保留");
        view.spectrum = SpectrumView::Vu;
        view.dock_if_full();
        assert_eq!(view.spectrum, SpectrumView::Vu, "停靠档不受影响");
    }

    /// 回归：拖拽中途切全屏时播放列表放置区不绘制，拖放曾被静默丢弃；
    /// 现在载荷在途即先回落半屏，松手仍由播放列表接收。
    #[test]
    fn full_spectrum_docks_while_drag_payload_in_flight() {
        let ctx = egui::Context::default();
        let mut view = ViewState {
            spectrum: SpectrumView::Full,
            lyrics: false,
            left: LeftView::Browser,
        };
        view.dock_if_dragging(&ctx);
        assert_eq!(view.spectrum, SpectrumView::Full, "无拖拽载荷全屏保持");
        egui::DragAndDrop::set_payload(
            &ctx,
            DragEntry {
                path: PathBuf::from("/m/a.flac"),
                is_dir: false,
            },
        );
        view.dock_if_dragging(&ctx);
        assert_eq!(
            view.spectrum,
            SpectrumView::Half,
            "拖拽在途应回落半屏以接收放置"
        );
        view.spectrum = SpectrumView::Vu;
        view.dock_if_dragging(&ctx);
        assert_eq!(view.spectrum, SpectrumView::Vu, "停靠档不受影响");
    }

    #[test]
    fn band_maxima_split_low_to_high() {
        let mut spectrum = [[0.0f32; N_BANDS]; 2];
        let mut values = [0.0f32; N_BANDS];
        for (index, value) in values.iter_mut().enumerate() {
            *value = if index < N_BANDS / 3 {
                0.1
            } else if index < (N_BANDS * 2) / 3 {
                0.5
            } else {
                0.9
            };
        }
        spectrum[0] = values;
        spectrum[1] = values;
        let maxima = band_maxima(&spectrum);
        assert!(maxima[0] < maxima[1] && maxima[1] < maxima[2]);
    }

    #[test]
    fn band_maxima_keep_bucket_peak_not_average() {
        // 桶内单根尖峰：取 MAX 应保留尖峰能量（平均值会抹平到接近 0）。
        let mut spectrum = [[0.0f32; N_BANDS]; 2];
        spectrum[0][N_BANDS - 1] = 1.0;
        spectrum[1][N_BANDS - 1] = 1.0;
        let maxima = band_maxima(&spectrum);
        assert_eq!(maxima[0], 0.0);
        assert_eq!(maxima[1], 0.0);
        assert_eq!(maxima[2], 1.0, "高频桶尖峰必须保留");
    }

    #[test]
    fn merge_spectrum_channels_averages_and_clamps() {
        let mut spectrum = [[0.0f32; N_BANDS]; 2];
        spectrum[0][0] = 0.8;
        spectrum[1][0] = 0.4;
        spectrum[0][1] = 1.0;
        spectrum[1][1] = 1.0;
        let merged = merge_spectrum_channels(&spectrum);
        assert!((merged[0] - 0.6).abs() < 1e-6);
        assert_eq!(merged[1], 1.0);
        assert_eq!(merged[2], 0.0);
    }

    #[test]
    fn pool_to_columns_pads_or_max_pools() {
        let bands = [0.1, 0.9, 0.2, 0.3];
        // 列数 >= 段数：补零直传。
        assert_eq!(
            pool_to_columns(&bands, 6),
            vec![0.1, 0.9, 0.2, 0.3, 0.0, 0.0]
        );
        // 列数 < 段数：每列取区间最大值（尖峰保留）。
        assert_eq!(pool_to_columns(&bands, 2), vec![0.9, 0.3]);
    }

    #[test]
    fn column_height_ceils_and_clamps() {
        assert_eq!(column_height(0.0, 10), 0);
        assert_eq!(column_height(0.01, 10), 1, "非零能量至少一行");
        assert_eq!(column_height(0.5, 10), 5);
        assert_eq!(column_height(2.0, 10), 10, "越界钳制");
    }

    #[test]
    fn spectrum_cell_peak_cap_occupies_single_row() {
        // 柱高 3、峰高 6：距底 1..3 柱身、6 峰帽、其余留白。
        assert_eq!(spectrum_cell(3, 6, 1, false), SpectrumCell::Bar);
        assert_eq!(spectrum_cell(3, 6, 3, false), SpectrumCell::Bar);
        assert_eq!(spectrum_cell(3, 6, 4, false), SpectrumCell::Blank);
        assert_eq!(spectrum_cell(3, 6, 6, false), SpectrumCell::Peak);
        assert_eq!(spectrum_cell(3, 6, 7, false), SpectrumCell::Blank);
        // 峰帽不坠到柱身下方：峰高==柱高时该行归峰帽。
        assert_eq!(spectrum_cell(3, 3, 3, false), SpectrumCell::Peak);
        // 零能量全留白。
        assert_eq!(spectrum_cell(0, 0, 1, false), SpectrumCell::Blank);
    }

    #[test]
    fn spectrum_cell_solid_fills_peak_gap() {
        // 实心：柱顶与峰顶之间填峰色，柱身填柱色，峰顶之上留白。
        assert_eq!(spectrum_cell(3, 6, 2, true), SpectrumCell::SolidBar);
        assert_eq!(spectrum_cell(3, 6, 4, true), SpectrumCell::SolidPeak);
        assert_eq!(spectrum_cell(3, 6, 6, true), SpectrumCell::SolidPeak);
        assert_eq!(spectrum_cell(3, 6, 7, true), SpectrumCell::Blank);
    }

    #[test]
    fn rng_next_is_deterministic_per_seed() {
        let mut a = 42u64;
        let mut b = 42u64;
        for _ in 0..8 {
            assert_eq!(rng_next(&mut a), rng_next(&mut b));
        }
        let mut c = 43u64;
        assert_ne!(rng_next(&mut a), rng_next(&mut c));
    }

    #[test]
    fn fit_size_keeps_aspect_ratio() {
        let fitted = fit_size(egui::vec2(200.0, 100.0), egui::vec2(400.0, 400.0));
        assert!((fitted.x - 400.0).abs() < 0.1 && (fitted.y - 200.0).abs() < 0.1);
        let fitted = fit_size(egui::vec2(200.0, 100.0), egui::vec2(100.0, 400.0));
        assert!((fitted.x - 100.0).abs() < 0.1 && (fitted.y - 50.0).abs() < 0.1);
    }

    #[test]
    fn key_desc_matches_commonx_syntax() {
        assert_eq!(
            key_desc(egui::Key::Space, egui::Modifiers::NONE).as_deref(),
            Some("space")
        );
        assert_eq!(
            key_desc(egui::Key::P, egui::Modifiers::NONE).as_deref(),
            Some("p")
        );
        assert_eq!(
            key_desc(egui::Key::P, egui::Modifiers::CTRL).as_deref(),
            Some("ctrl+p")
        );
        assert_eq!(
            key_desc(egui::Key::N, egui::Modifiers::SHIFT).as_deref(),
            Some("shift+n")
        );
        assert_eq!(
            key_desc(egui::Key::Plus, egui::Modifiers::SHIFT).as_deref(),
            Some("+"),
            "符号键的 shift 不写入描述",
        );
        assert_eq!(key_desc(egui::Key::F1, egui::Modifiers::NONE), None);
    }

    #[test]
    fn track_title_cue_uses_cue_title_not_filename() {
        let item = PlaylistItem {
            path: PathBuf::from("/music/album.flac"),
            album: None,
            track_number: None,
            cue: Some(tuneux_mediax::CueRef {
                index: 1,
                title: "Cue Title".to_string(),
                performer: None,
                start_ms: 0,
                end_ms: None,
            }),
        };
        let md = TrackMetadata {
            title: Some("Meta".to_string()),
            ..Default::default()
        };
        assert_eq!(track_title(&item, Some(&md)), "Cue Title");
        assert_eq!(track_title(&item, None), "Cue Title");
    }

    #[test]
    fn track_title_non_cue_prefers_metadata_title() {
        let item = PlaylistItem {
            path: PathBuf::from("/music/01-song.flac"),
            album: None,
            track_number: None,
            cue: None,
        };
        let md = TrackMetadata {
            title: Some("Meta Title".to_string()),
            ..Default::default()
        };
        assert_eq!(track_title(&item, Some(&md)), "Meta Title");
    }

    #[test]
    fn track_title_falls_back_to_file_stem_without_extension() {
        let item = PlaylistItem {
            path: PathBuf::from("/music/01-song.flac"),
            album: None,
            track_number: None,
            cue: None,
        };
        assert_eq!(track_title(&item, None), "01-song");
        // 元数据存在但无 title 同样回落去扩展名文件名。
        assert_eq!(
            track_title(&item, Some(&TrackMetadata::default())),
            "01-song"
        );
    }

    #[test]
    fn playlist_filter_matches_path_album_and_cue() {
        let item = PlaylistItem {
            path: PathBuf::from("/music/Album/Track 01.flac"),
            album: Some("夜曲".to_string()),
            track_number: Some(1),
            cue: Some(tuneux_mediax::CueRef {
                index: 1,
                title: "第一曲".to_string(),
                performer: Some("某人".to_string()),
                start_ms: 0,
                end_ms: None,
            }),
        };
        assert!(playlist_matches("", &item));
        assert!(playlist_matches("track 01", &item));
        assert!(playlist_matches("夜曲", &item));
        assert!(playlist_matches("第一曲", &item));
        assert!(playlist_matches("某人", &item));
        assert!(!playlist_matches("不存在的词", &item));
    }

    #[test]
    fn browser_search_default_is_inactive() {
        let search = BrowserSearch::default();
        assert!(!search.active());
        assert!(!search.searching());
    }

    fn cue_item(index: u32, start_ms: u64, end_ms: Option<u64>) -> PlaylistItem {
        PlaylistItem {
            path: PathBuf::from("/music/album.flac"),
            album: None,
            track_number: Some(index),
            cue: Some(tuneux_mediax::CueRef {
                index,
                title: format!("Track {index}"),
                performer: None,
                start_ms,
                end_ms,
            }),
        }
    }

    #[test]
    fn last_cue_track_uses_file_duration_once() {
        let cue = ActiveCue {
            start: 60.0,
            end: None,
            file_duration: Some(180.0),
            title: "last".to_string(),
            performer: None,
        };
        let (position, duration) = cue_relative_progress(75.0, &cue, 0.0);
        assert_eq!(position, 15.0);
        assert_eq!(duration, 120.0);
    }

    #[test]
    fn first_cue_track_is_found_after_partial_dedup() {
        let items = [
            cue_item(1, 0, Some(60_000)),
            cue_item(2, 60_000, Some(120_000)),
            cue_item(3, 120_000, None),
        ];
        assert_eq!(
            first_track_index(&items, Path::new("/music/album.flac"), Some(0)),
            Some(0)
        );
        assert_eq!(
            first_track_index(&items, Path::new("/music/album.flac"), Some(1)),
            None
        );
    }

    #[test]
    fn cue_resume_candidate_checks_absolute_range() {
        let item = cue_item(2, 60_000, Some(120_000));
        assert!(cue_contains(&item, Some(75.0)));
        assert!(!cue_contains(&item, Some(30.0)));
        assert!(!cue_contains(&item, Some(120.0)));
    }

    #[test]
    fn browser_entry_filter_matches_name_case_insensitively() {
        let entry = Entry::File {
            name: "稻香.mp3".to_string(),
            path: PathBuf::from("/music/稻香.mp3"),
        };
        assert!(entry_matches_query(&entry, "稻香"));
        assert!(entry_matches_query(&entry, "MP3"));
        assert!(!entry_matches_query(&entry, "晴天"));
    }

    #[test]
    fn scoped_tag_prefers_cue_performer_and_normalizes_values() {
        let mut item = cue_item(1, 0, Some(60_000));
        item.cue.as_mut().expect("CUE").performer = Some("  Example Artist  ".to_string());
        let metadata = TrackMetadata {
            artist: Some("Fallback Artist".to_string()),
            genre: Some("  Rock  ".to_string()),
            ..Default::default()
        };
        assert_eq!(
            scope_tag(&item, Some(&metadata), ScopedRandom::Artist).as_deref(),
            Some("example artist")
        );
        assert_eq!(
            scope_tag(&item, Some(&metadata), ScopedRandom::Genre).as_deref(),
            Some("rock")
        );
        item.cue = None;
        assert_eq!(
            scope_tag(&item, Some(&metadata), ScopedRandom::Artist).as_deref(),
            Some("fallback artist")
        );
        assert_eq!(scope_tag(&item, None, ScopedRandom::Genre), None);
    }

    #[test]
    fn scoped_mode_survives_periodic_persistence() {
        assert_eq!(
            persisted_shuffle_mode("artist", tuneux_mediax::ShuffleMode::TrueRandom),
            "artist"
        );
        assert_eq!(
            persisted_shuffle_mode("genre", tuneux_mediax::ShuffleMode::TrueRandom),
            "genre"
        );
        assert_eq!(
            persisted_shuffle_mode("tracks", tuneux_mediax::ShuffleMode::TrueRandom),
            "true_random"
        );
    }

    #[test]
    fn spectrum_view_cycles() {
        assert_eq!(SpectrumView::Hidden.next(), SpectrumView::Half);
    }

    #[test]
    fn repeatable_max_keys_allow_navigation_and_reject_actions() {
        let none = egui::Modifiers::NONE;
        assert!(is_repeatable_max_key(egui::Key::ArrowUp, none));
        assert!(is_repeatable_max_key(egui::Key::ArrowDown, none));
        assert!(is_repeatable_max_key(egui::Key::J, none));
        assert!(is_repeatable_max_key(egui::Key::K, none));
        assert!(is_repeatable_max_key(egui::Key::PageUp, none));
        assert!(is_repeatable_max_key(egui::Key::PageDown, none));
        assert!(!is_repeatable_max_key(egui::Key::Space, none));
        assert!(!is_repeatable_max_key(egui::Key::Enter, none));
        assert!(!is_repeatable_max_key(egui::Key::Delete, none));
        assert!(!is_repeatable_max_key(
            egui::Key::ArrowDown,
            egui::Modifiers::CTRL
        ));
    }

    #[test]
    fn scoped_sync_preserves_existing_scope_on_error() {
        let mut playlist = PlaylistCore::new_random();
        playlist.set_shuffle_scope(Some(vec![0, 2]));
        MaxApp::apply_scoped_candidates(&mut playlist, Err("msg.scope_metadata_pending"));
        assert_eq!(playlist.shuffle_scope(), Some(&[0, 2][..]));
        MaxApp::apply_scoped_candidates(&mut playlist, Ok(vec![1, 3]));
        assert_eq!(playlist.shuffle_scope(), Some(&[1, 3][..]));
        assert_eq!(
            playlist.shuffle_mode(),
            tuneux_mediax::ShuffleMode::TrueRandom
        );
    }

    #[test]
    fn progress_ratio_from_x_clamps_bounds_and_handles_invalid_width() {
        assert_eq!(progress_ratio_from_x(50.0, 100.0, 300.0), 0.0);
        assert!((progress_ratio_from_x(200.0, 100.0, 300.0) - 0.5).abs() < 1e-9);
        assert_eq!(progress_ratio_from_x(350.0, 100.0, 300.0), 1.0);
        assert_eq!(progress_ratio_from_x(150.0, 200.0, 200.0), 0.0);
        assert_eq!(progress_ratio_from_x(f32::NAN, 100.0, 300.0), 0.0);
    }

    #[test]
    fn about_closes_only_on_keyboard_press() {
        let key_event = |pressed| egui::Event::Key {
            key: egui::Key::Questionmark,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::SHIFT,
        };
        assert!(is_about_close_event(&key_event(true)));
        assert!(
            !is_about_close_event(&key_event(false)),
            "打开弹窗后的按键抬起不得将其关闭"
        );
        assert!(!is_about_close_event(&egui::Event::PointerMoved(
            egui::Pos2::ZERO
        )));
        assert!(!is_about_close_event(&egui::Event::PointerButton {
            pos: egui::Pos2::ZERO,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }));
        assert!(!is_about_close_event(&egui::Event::Copy));
    }

    #[test]
    fn copy_event_and_ctrl_q_are_exit_shortcuts() {
        assert!(is_exit_shortcut_event(&egui::Event::Copy));
        for key in [egui::Key::Q, egui::Key::C] {
            let event = egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::CTRL,
            };
            assert!(is_exit_shortcut_event(&event));
        }
        let plain_c = egui::Event::Key {
            key: egui::Key::C,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        assert!(!is_exit_shortcut_event(&plain_c));
    }

    /// 导入回归临时目录：占位音频 + 空子目录，用毕清理
    ///（同 fx file_picker 的 TestDir 口径，不依赖运行机器目录布局）。
    struct ImportTestDir(PathBuf);

    impl ImportTestDir {
        fn new() -> Self {
            static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let id = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("tuneux-max-import-{}-{id}", std::process::id()));
            std::fs::create_dir_all(&path).expect("建临时目录");
            std::fs::write(path.join("a.flac"), b"a").expect("建占位音频");
            std::fs::write(path.join("b.flac"), b"b").expect("建占位音频");
            std::fs::create_dir_all(path.join("empty")).expect("建空目录");
            Self(path)
        }
    }

    impl Drop for ImportTestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// 排空扫描结果直至本轮完成：扫描在后台异步进行，is_idle 要求
    /// 在途计数归零且结果已被取走，故边排空边等。
    fn drain_scan_until_idle(app: &mut MaxApp) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            app.drain_scan_results();
            if app.scan_pool.is_idle() {
                return;
            }
            assert!(Instant::now() < deadline, "扫描未在时限内完成");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// 与 fx `invalid_playlists_keep_existing_playlist` 对齐的回归：
    /// 无效 M3U / CUE / 空目录替换必须保留原列表，且下次正常添加不误播。
    #[test]
    fn invalid_replace_keeps_playlist_and_next_add_stays_silent() {
        let dir = ImportTestDir::new();
        let mut app = MaxApp::new_without_audio();
        app.playlist.add(PlaylistItem {
            path: dir.0.join("a.flac"),
            album: None,
            track_number: None,
            cue: None,
        });
        let before = app.playlist.len();

        // ① 直接导入（Ctrl+O 路径）：无效 M3U 立即报错，原列表不动、
        // 不启动扫描、不进入替换流程。
        for name in ["invalid.m3u", "invalid.m3u8"] {
            std::fs::write(dir.0.join(name), "not a valid playlist").unwrap();
            assert!(app.import_m3u(&dir.0.join(name), true).is_err());
            assert_eq!(app.playlist.len(), before, "{name} 无效不得清空原列表");
            assert_eq!(app.scan_pool.pending(), 0, "{name} 无效不得启动扫描");
            assert!(app.open_rollback.is_none(), "{name} 不得进入替换流程");
        }

        // ② 引用的 CUE 无法展开的 M3U：替换已启动，零新增须回滚快照。
        std::fs::write(dir.0.join("invalid.cue"), "not a valid cue").unwrap();
        std::fs::write(dir.0.join("refs.m3u"), "invalid.cue").unwrap();
        assert_eq!(app.import_m3u(&dir.0.join("refs.m3u"), true).unwrap(), 0);
        assert_eq!(app.playlist.len(), before, "零新增应回滚原列表");
        assert!(!app.play_after_scan, "回滚后不得遗留自动播放标记");

        // ③ 选择器替换：无效 M3U / CUE 走后台扫描，完成后同样回滚。
        for name in ["invalid.m3u", "invalid.m3u8", "invalid.cue"] {
            app.add_picked_files(vec![dir.0.join(name)], true);
            drain_scan_until_idle(&mut app);
            assert_eq!(app.playlist.len(), before, "{name} 无效不得清空原列表");
            assert!(!app.play_after_scan, "{name} 无效不得遗留自动播放标记");
            assert!(!app.playing);
        }

        // ④ 空目录替换（文件夹选择路径）：无条目产出，同样回滚。
        app.reset_for_open();
        app.add_dir_recursive(&dir.0.join("empty"));
        drain_scan_until_idle(&mut app);
        assert_eq!(app.playlist.len(), before, "空目录替换应保留原列表");
        assert!(!app.play_after_scan, "空目录替换不得遗留自动播放标记");

        // ⑤ 下次正常添加不误播：不置当前曲、不起播。
        app.add_picked_files(vec![dir.0.join("b.flac")], false);
        drain_scan_until_idle(&mut app);
        assert_eq!(app.playlist.len(), before + 1, "正常添加应追加");
        assert!(!app.play_after_scan);
        assert!(!app.playing, "正常添加不得自动播放");
        assert!(
            app.playlist.current_index().is_none(),
            "正常添加不得置当前曲"
        );
        assert!(app.current.is_none());
    }
}
