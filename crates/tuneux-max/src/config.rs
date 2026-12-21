//! # 配置与播放状态持久化
//!
//! 配置 `tuneux-max.toml` / 播放状态 `tuneux-max-playlist.toml` 与双 TUI
//! 同口径：可执行文件同目录优先，不可写时回退系统配置目录；原子写。
//! 本文件只放偏好与播放状态的读写，不承载 UI。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};
use tuneux_commonx::atomic_write;
use tuneux_commonx::config_status::{backup_corrupt_file, LoadStatus};
use tuneux_commonx::keymap::parse_key_desc;
use tuneux_commonx::{validate_keymap, LangTable};

static CONFIG_SAVE_LOCKED: AtomicBool = AtomicBool::new(false);
static PLAYLIST_SAVE_LOCKED: AtomicBool = AtomicBool::new(false);
use tuneux_mediax::{PlaylistState, PlaylistView, RepeatMode};

/// 用户偏好配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// 音量 0.0–1.0。
    pub volume: f32,
    /// 循环模式。
    pub repeat: RepeatMode,
    /// 随机模式：全局档沿用 mediax（off / tracks / true_random / albums），
    /// max 另有范围随机档 artist / genre。
    pub shuffle_mode: String,
    /// ReplayGain 响度归一开关（默认关闭）。
    pub replay_gain: bool,
    /// 播放介质风格（默认 none）。
    pub playback_medium: String,
    /// 界面语言（zh 内置；其它语言读 exe 同目录 locales/）。
    pub lang: String,
    /// 当前选中皮肤名（默认终端原生；持久化，启动 / 重载后按名恢复）。
    pub skin: String,
    /// VU 表盘选择：auto 跟随皮肤，或 warm / precision / amber。
    pub vu_face: String,
    /// 平均 VU 的 0 VU 校准基准（仅允许 -18 / -20 dBFS）。
    pub meter_reference_db: i32,
    /// 播放列表显示模式（默认按专辑分组；g 键切换，持久化）。
    pub playlist_view: PlaylistView,
    /// 上次浏览目录。
    pub last_dir: Option<PathBuf>,
    /// 最近添加或打开的文件，最多 10 条。
    pub recent_files: Vec<PathBuf>,
    /// 最近添加或打开的文件夹，最多 10 条。
    pub recent_folders: Vec<PathBuf>,
    /// 最近使用的内部播放列表名，最多 10 条。
    pub recent_playlist_names: Vec<String>,
    /// 浏览器/播放列表横向比例（0.15–0.6）。
    pub browser_ratio: f32,
    /// 是否启用系统媒体键。
    pub media_keys_enabled: bool,
    /// 自定义键位映射：动作名 → 键描述（如 `toggle_play = "space"`）。
    pub keymap: HashMap<String, String>,
}

/// keymap 合法动作白名单（通用动作名 + max 旧别名）。
pub const KEYMAP_ACTIONS: &[&str] = &[
    "toggle_play",
    "next",
    "prev",
    "volume_up",
    "volume_down",
    "cycle_repeat",
    "toggle_shuffle",
    "toggle_browser",
    "cycle_cover",
    "toggle_cover",
    "toggle_lyrics",
    "cycle_visual",
    "cycle_spectrum",
    "cycle_medium",
    "toggle_group_view",
];

/// 保留键：退出与 M3U 快捷入口不可被自定义映射覆盖。
pub const RESERVED_KEYS: &[&str] = &["q", "ctrl+c", "ctrl+q", "ctrl+s", "ctrl+o"];

impl Default for Config {
    fn default() -> Self {
        Self {
            volume: 1.0,
            repeat: RepeatMode::Off,
            shuffle_mode: "off".to_string(),
            replay_gain: false,
            playback_medium: "none".to_string(),
            lang: "zh".to_string(),
            skin: "终端原生".to_string(),
            vu_face: "auto".to_string(),
            meter_reference_db: -18,
            playlist_view: PlaylistView::ByAlbum,
            last_dir: None,
            recent_files: Vec::new(),
            recent_folders: Vec::new(),
            recent_playlist_names: Vec::new(),
            browser_ratio: 0.3,
            media_keys_enabled: true,
            keymap: HashMap::new(),
        }
    }
}

/// 配置文件路径。
pub fn config_path() -> PathBuf {
    tuneux_commonx::portable_path("tuneux-max.toml", "tuneux-max")
}

/// 播放状态文件路径。
pub fn state_path() -> PathBuf {
    tuneux_commonx::portable_path("tuneux-max-playlist.toml", "tuneux-max")
}

/// 诊断日志路径：macOS 优先 .app 同级，避免改写签名 bundle；其余沿用便携路径。
pub fn diagnostic_log_path() -> PathBuf {
    #[cfg(target_os = "macos")]
    if let Ok(exe) = std::env::current_exe() {
        let is_app_bundle = exe
            .ancestors()
            .nth(3)
            .is_some_and(|path| path.extension().is_some_and(|ext| ext == "app"));
        if is_app_bundle {
            if let Some(parent) = exe.ancestors().nth(4) {
                let candidate = parent.join("tuneux-max.log");
                if candidate.exists() || tuneux_commonx::path::is_writable(parent) {
                    return candidate;
                }
            }
        }
    }
    tuneux_commonx::portable_path("tuneux-max.log", "tuneux-max")
}

/// 加载配置并报告损坏状态，供启动界面提示。
pub fn load_with_status() -> (Config, LoadStatus) {
    load_config_from(&config_path(), &CONFIG_SAVE_LOCKED)
}

fn load_config_from(path: &Path, locked: &AtomicBool) -> (Config, LoadStatus) {
    let (mut cfg, status) = match load_from(path) {
        Some(cfg) => (cfg, LoadStatus::Ok),
        None if path.exists() => {
            let backup = backup_corrupt_file(path);
            locked.store(true, Ordering::SeqCst);
            (Config::default(), LoadStatus::Corrupt { backup })
        }
        None => (Config::default(), LoadStatus::Missing),
    };
    validate_keymap(&mut cfg.keymap, KEYMAP_ACTIONS, RESERVED_KEYS);
    tuneux_commonx::recent::prune_recent(&mut cfg.recent_files);
    tuneux_commonx::recent::prune_recent(&mut cfg.recent_folders);
    // 语法合法但运行时按键事件产生不了的描述（数字 / 符号 / shift+具名键）
    // 一并剔除，避免映射保存后静默失效。
    cfg.keymap
        .retain(|_, desc| runtime_key_desc_supported(desc));
    cfg.volume = tuneux_commonx::sanitize_f32(cfg.volume, 1.0);
    cfg.browser_ratio = tuneux_commonx::sanitize_f32(cfg.browser_ratio, 0.3);
    if cfg.lang.trim().is_empty() {
        cfg.lang = "zh".to_string();
    }
    if !matches!(
        cfg.vu_face.as_str(),
        "auto" | "warm" | "precision" | "amber"
    ) {
        cfg.vu_face = "auto".to_string();
    }
    if !matches!(cfg.meter_reference_db, -18 | -20) {
        cfg.meter_reference_db = -18;
    }
    (cfg, status)
}

/// 从指定路径加载配置。
fn load_from(path: &Path) -> Option<Config> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut cfg: Config = toml::from_str(&text).ok()?;
    // 键描述规范化为与按键事件同口径（如 "P" → "p"、"Shift+N" → "shift+n"）。
    for desc in cfg.keymap.values_mut() {
        if let Some(canonical) = parse_key_desc(desc) {
            *desc = canonical;
        }
    }
    Some(cfg)
}

/// 运行时（egui 按键事件）能产生的键描述：具名键、单字母、+ = -。
/// shift 仅对单字母有意义（与 app 侧 key_desc 同口径）。
fn runtime_key_desc_supported(desc: &str) -> bool {
    let base_supported = |base: &str| {
        let mut chars = base.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) => c.is_ascii_alphabetic() || matches!(c, '+' | '-' | '='),
            _ => matches!(
                base,
                "space"
                    | "tab"
                    | "enter"
                    | "esc"
                    | "backspace"
                    | "up"
                    | "down"
                    | "left"
                    | "right"
                    | "home"
                    | "end"
            ),
        }
    };
    if desc.chars().count() == 1 {
        return base_supported(desc);
    }
    let mut parts: Vec<&str> = desc.split('+').collect();
    let Some(base) = parts.pop() else {
        return false;
    };
    if !base_supported(base) {
        return false;
    }
    let mut shift = false;
    for modifier in parts {
        match modifier {
            "shift" => shift = true,
            "ctrl" | "alt" => {}
            _ => return false,
        }
    }
    !shift || (base.len() == 1 && base.chars().all(|c| c.is_ascii_alphabetic()))
}

/// 保存配置（失败静默，不阻塞退出）。
pub fn save(cfg: &Config) {
    let _ = save_to_if_unlocked(&config_path(), cfg, &CONFIG_SAVE_LOCKED);
}

fn save_to_if_unlocked(
    path: &Path,
    cfg: &Config,
    locked: &AtomicBool,
) -> Result<(), Box<dyn std::error::Error>> {
    if locked.load(Ordering::SeqCst) {
        return Ok(());
    }
    save_to(path, cfg)
}

/// 保存配置到指定路径。
fn save_to(path: &Path, cfg: &Config) -> Result<(), Box<dyn std::error::Error>> {
    let text = toml::to_string_pretty(cfg)?;
    Ok(atomic_write(path, &text)?)
}

/// 加载播放状态并报告损坏状态，供启动界面提示。
pub fn load_state_with_status() -> (PlaylistState, LoadStatus) {
    load_state_from(&state_path(), &PLAYLIST_SAVE_LOCKED)
}

fn load_state_from(path: &Path, locked: &AtomicBool) -> (PlaylistState, LoadStatus) {
    let parsed = std::fs::read_to_string(path)
        .ok()
        .and_then(|text| toml::from_str(&text).ok());
    match parsed {
        Some(state) => (state, LoadStatus::Ok),
        None if path.exists() => {
            let backup = backup_corrupt_file(path);
            locked.store(true, Ordering::SeqCst);
            (PlaylistState::default(), LoadStatus::Corrupt { backup })
        }
        None => (PlaylistState::default(), LoadStatus::Missing),
    }
}

/// 保存播放状态，返回因非 UTF-8 路径跳过的条数。
/// 单个无法文本化的路径不再导致整份列表、断点与响度记录全部保存失败。
pub fn save_state(state: &PlaylistState) -> Result<usize, Box<dyn std::error::Error>> {
    let path = state_path();
    save_state_to_if_unlocked(&path, state, &PLAYLIST_SAVE_LOCKED)
}

fn save_state_to_if_unlocked(
    path: &Path,
    state: &PlaylistState,
    locked: &AtomicBool,
) -> Result<usize, Box<dyn std::error::Error>> {
    if locked.load(Ordering::SeqCst) {
        return Ok(0);
    }
    let mut clean = state.clone();
    let mut skipped = 0;
    for list in &mut clean.lists {
        let original = list.items.len();
        list.items.retain(|item| item.path.to_str().is_some());
        skipped += original - list.items.len();
        let current = std::mem::take(&mut list.current);
        list.current = current.filter(|path| {
            let keep = path.to_str().is_some();
            skipped += usize::from(!keep);
            keep
        });
        if list.current.is_none() {
            list.current_cue = None;
        }
    }
    clean.current = clean.current.filter(|path| {
        let keep = path.to_str().is_some();
        skipped += usize::from(!keep);
        keep
    });
    for paths in [&mut clean.positions, &mut clean.replay_gain] {
        let original = paths.len();
        paths.retain(|path, _| path.to_str().is_some());
        skipped += original - paths.len();
    }
    let original_legacy = clean.items.len();
    clean.items.retain(|item| item.path.to_str().is_some());
    skipped += original_legacy - clean.items.len();
    let original_bookmarks = clean.bookmarks.items.len();
    clean
        .bookmarks
        .items
        .retain(|bookmark| bookmark.path.to_str().is_some());
    skipped += original_bookmarks - clean.bookmarks.items.len();
    let text = toml::to_string_pretty(&clean)?;
    Ok(atomic_write(path, &text).map(|_| skipped)?)
}

/// 中文锚表。
///
/// 守卫脚本按「`fn zh_table` 到首个 `}` 区间内的 `key = "..."` 行」提取
/// 中文键集合，因此键行必须保持在该函数体内（语言表移动时同步迁移）。
pub fn zh_table() -> LangTable {
    LangTable::parse(
        r#"
app.title = "tuneux-max"
panel.browser = "浏览器"
panel.playlist = "播放列表"
panel.now_playing = "当前曲目"
empty.browser = "（空目录）"
empty.playlist = "（播放列表为空）"
menu.file = "文件"
menu.quit = "退出"
menu.playback = "播放"
menu.play_pause = "播放 / 暂停"
menu.stop = "停止"
menu.prev = "上一曲"
menu.next = "下一曲"
menu.view = "视图"
menu.theme = "主题"
menu.theme_terminal = "终端原生"
menu.settings = "设置"
menu.lang = "语言"
menu.lang_zh = "中文"
menu.lang_en = "English"
menu.help = "帮助"
menu.about = "关于"
menu.shortcuts = "快捷键"
play.playing = "播放中"
play.paused = "已暂停"
play.stopped = "未播放"
action.add = "加入列表"
action.prev = "上一曲"
action.clear = "清空列表"
action.remove = "移除选中"
ctx.add_play = "加入并播放"
ctx.open = "进入"
ctx.add_folder = "加入文件夹（递归）"
ctx.play = "播放"
ctx.remove = "移除"
msg.engine_unavailable = "音频引擎不可用（请检查系统音频设备）"
msg.engine_error = "音频错误"
msg.added = "已加入播放列表"
msg.empty_selection = "没有选中项"
msg.unknown_format = "未知格式"
panel.status = "状态"
status.playing = "[播]"
status.stopped = "[停]"
status.shuffle = "+随机"
status.volume = "音量"
metadata.unknown_title = "未知曲目"
metadata.unknown_artist = "未知艺人"
metadata.unknown_album = "未知专辑"
metadata.artist_label = "歌手"
metadata.album_label = "专辑"
metadata.track_label = "曲目"
repeat.off = "顺序"
repeat.single = "单曲"
repeat.list = "循环"
order.sequential = "顺序播放"
order.repeat_one = "单曲循环"
order.repeat_all = "列表循环"
order.shuffle_tracks = "随机曲目"
order.shuffle_albums = "随机专辑"
order.true_random = "真随机"
order.shuffle_artist = "同一艺人随机曲目"
order.shuffle_genre = "同一种风格随机曲目"
msg.scope_metadata_pending = "标签仍在加载，请稍后重试"
msg.scope_missing_artist = "当前曲目缺少艺人标签"
msg.scope_missing_genre = "当前曲目缺少风格标签"
msg.scope_no_artist_matches = "没有其它同艺人曲目"
msg.scope_no_genre_matches = "没有其它同风格曲目"
msg.scope_artist_enabled = "已启用同一艺人随机曲目"
msg.scope_genre_enabled = "已启用同一种风格随机曲目"
msg.empty = "（未播放）"
msg.scan_dir = "正在扫描目录"
popup.properties = "属性"
prop.codec = "编码"
prop.channels = "声道"
prop.duration = "时长"
prop.path = "路径"
prop.album_artist = "专辑艺术家"
prop.date = "日期"
prop.disc = "碟号"
prop.track = "曲号"
prop.composer = "作曲"
prop.conductor = "指挥"
prop.performer = "演奏者"
prop.title = "标题"
prop.artist = "表演者"
prop.album = "专辑"
msg.cue_invalid = "CUE 解析失败或音频文件缺失"
msg.cue_skipped = "已跳过数据轨"
msg.already_added = "已在播放列表中"
msg.consecutive_fail = "连续 10 首无法播放，已停止自动切换"
msg.m3u_skipped = "已跳过 {} 条非 UTF-8 路径"
msg.clear_confirm = "再按一次 x 确认清空播放列表"
msg.delete_playlist_confirm = "5 秒内再次执行「删除当前播放列表」确认删除"
msg.config_corrupt = "配置文件损坏：已备份为 {}，本次会话不会自动保存"
msg.config_corrupt_nobackup = "配置文件损坏且自动备份失败：请立即手工复制保存原文件；本次会话不会自动保存"
msg.state_corrupt = "播放列表文件损坏：已备份为 {}，本次会话不会自动保存"
msg.state_corrupt_nobackup = "播放列表文件损坏且自动备份失败：请立即手工复制保存原文件；本次会话不会自动保存"
msg.rg_state = "ReplayGain"
msg.rg_on = "已开启"
msg.rg_off = "已关闭"
msg.medium = "介质"
menu.replaygain = "ReplayGain 响度归一"
menu.medium = "介质"
medium.none = "关闭（原始输出）"
medium.tape_clear = "磁带·透明（高保真）"
medium.tape_white = "磁带·白色（清新）"
medium.tape_classic = "磁带·深棕（经典）"
medium.tape_aged = "磁带·红色（老化）"
medium.vinyl_clean = "黑胶·蓝色（低噪声）"
medium.vinyl_dynamic = "黑胶·红色（高动态）"
medium.vinyl_standard = "黑胶·黑色（标准）"
medium.vinyl_aged = "黑胶·彩胶（老化）"
medium.unknown = "未知介质"
browser.up = "返回上一级"
about.version = "版本"
about.license = "开源许可：木兰宽松许可证，第 2 版（MulanPSL-2.0）"
about.engine = "音频引擎：tuneux-corex"
about.desc = "纯离线原生窗口音乐播放器"
about.formats = "支持 MP3 · FLAC · WAV · OGG · OPUS · WV · M4A · AAC · ALAC · DSF/DFF · 经随包 FFmpeg 支持更多格式（APE · WMA · TAK · 视频音轨）"
about.offline = "纯离线 · 不收集任何数据"
about.deps = "基于以下开源项目构建："
about.dep_audio = "音频 cpal · symphonia · opus-decoder · rubato · rustfft · ringbuf"
about.dep_gui = "界面 egui · eframe · image"
about.dep_common = "通用 serde · toml · dirs · encoding_rs · crossbeam-channel"
about.dep_plugin = "插件 wasmi · ed25519-dalek"
about.dep_platform = "平台 zbus（Linux）· rdev（Windows）"
about.copyright = "© 不羁的青春（FreeYouth）"
about.close = "按任意键关闭"
menu.bookmark = "书签"
menu.bm_add = "添加当前位置"
menu.bm_list = "列表…"
panel.bookmarks = "书签"
msg.bm_hint = "Enter 跳转 · D/Delete 删除 · Esc 关闭"
msg.bm_added = "书签已添加：{} @ {}s"
msg.bm_updated = "书签已更新：{} @ {}s"
msg.bm_deleted = "书签已删除：{}"
msg.bm_jump = "已跳到书签：{}"
msg.bm_empty = "暂无书签"
msg.bm_no_file = "书签对应文件不存在"
msg.bm_not_found = "书签或对应分轨未找到"
msg.no_current = "没有当前曲目"
common.close = "关闭"
common.ok = "好"
common.cancel = "取消"
menu.add_files = "添加文件…"
menu.add_folder = "添加文件夹…"
menu.open_files = "打开文件（替换列表并播放）…"
menu.open_folder = "打开文件夹（替换列表并播放）…"
menu.recent = "最近使用"
menu.recent_files = "最近使用的文件…"
menu.recent_folders = "最近使用的文件夹…"
menu.recent_playlists = "最近播放列表…"
menu.new_playlist = "新建播放列表"
menu.rename_playlist = "重命名当前播放列表…"
menu.duplicate_playlist = "复制当前播放列表"
menu.delete_playlist = "删除当前播放列表"
menu.rescan_playlist = "重新扫描来源文件夹"
menu.remove_missing = "检查并移除失效路径"
recent.empty = "暂无最近记录"
playlist.current = "当前播放列表"
playlist.default_name = "播放列表 {}"
playlist.name = "播放列表名称"
playlist.created = "已新建播放列表"
playlist.switched = "已切换播放列表"
playlist.renamed = "已重命名播放列表"
playlist.duplicated = "已复制播放列表"
playlist.deleted = "已删除播放列表"
playlist.last_list = "至少保留一个播放列表"
playlist.duplicate_name = "播放列表名称已存在，未重命名"
playlist.no_sources = "当前列表没有可重新扫描的来源文件夹"
playlist.rescan_started = "开始重新扫描来源文件夹"
playlist.no_missing = "没有发现失效路径"
playlist.missing_removed = "已移除失效路径"
picker.path = "输入目录路径"
picker.go = "转到"
picker.dir = "目录"
picker.selected_count = "已选文件"
picker.select_all = "全选当前目录文件"
picker.clear_selection = "清空选择"
picker.add_this_folder = "添加此文件夹"
picker.select_first = "请先选择文件"
picker.files_hint = "单击文件多选，双击目录进入；方向键移动，空格选择，Enter 确认，Esc 取消"
picker.folder_hint = "双击目录进入；Enter 添加当前文件夹，Esc 取消"
picker.skipped = "跳过不可播放"
msg.not_audio = "没有可添加的音频文件"
msg.picker_files_submitted = "正在添加文件"
fbar.hint = "空格 播放/暂停 · ↑↓ 选择 · Enter 打开/播放 · Del 移除 · b 浏览器 · c 封面 · l 歌词 · v 频谱 · / 搜索 · : 命令 · Ctrl+Q 退出"
menu.media_keys = "系统媒体键"
menu.command = "命令模式…"
search.hint = "搜索（递归）"
search.searching = "搜索中…"
search.none = "（无匹配）"
search.truncated = "结果过多，仅显示前一部分"
playlist.filter = "过滤播放列表"
command.hint = "输入命令，Enter 执行，Esc 取消"
command.help_title = "命令"
msg.media_keys_on = "已启用系统媒体键"
msg.media_keys_off = "已关闭系统媒体键"
msg.m3u_saved = "播放列表已保存"
msg.m3u_loaded = "播放列表已载入"
msg.load_fail = "载入失败"
msg.m3u_empty = "M3U 中没有有效路径"
msg.save_failed = "保存失败"
msg.open_failed = "打开失败"
menu.effects = "音效"
menu.eq = "均衡器…"
menu.compressor = "压缩器…"
menu.plugins = "插件管理…"
menu.reload_plugins = "重载插件"
menu.skin = "皮肤"
menu.skin_terminal = "终端原生"
menu.visual = "可视化"
menu.visual_builtin = "内置频谱"
panel.eq = "均衡器"
panel.compressor = "压缩器"
panel.plugins = "插件"
plugin.none = "（未加载）"
plugin.eq = "均衡器"
plugin.compressor = "压缩器"
plugin.skins = "皮肤"
plugin.visuals = "可视化"
plugin.granted = "能力"
plugin.count = "数量"
msg.plugins_reloaded = "插件已重载"
eq.band = "频段"
eq.gain = "增益"
eq.bypass = "旁路"
eq.reset = "复位"
comp.threshold = "阈值"
comp.ratio = "压缩比"
comp.attack = "启动"
comp.release = "释放"
comp.makeup = "补偿"
comp.enabled = "启用"
group.unknown_album = "未知专辑"
group.unknown_artist = "未知艺人"
group.various = "群星"
group.track_count = "{}首"
group.list_summary = "共 {} 首 · {}"
group.list_summary_filtered = "匹配 {} / 共 {} 首 · {}"
panel.spectrum = "频谱"
panel.vu = "VU 表"
panel.meter = "测量"
vu.face = "表盘"
vu.face_auto = "自动"
vu.face_warm = "暖黄"
vu.face_precision = "瓷白"
vu.face_amber = "琥珀"
panel.bands = "频段"
panel.level = "电平"
spectrum.high = "高"
spectrum.mid = "中"
spectrum.low = "低"
panel.cover = "封面"
panel.cover_browser = "封面浏览"
panel.lyrics = "歌词"
empty.cover = "（无封面）"
empty.lyrics = "（无歌词）"
menu.view_browser = "浏览器"
menu.view_cover = "封面"
menu.view_lyrics = "歌词"
menu.view_spectrum = "频谱"
view.spectrum_hidden = "关"
view.spectrum_half = "半屏"
view.spectrum_full = "全屏"
view.spectrum_vu = "VU"
view.spectrum_meter = "测量"
view.spectrum_exit_full = "退出全屏"
        "#,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 属性弹窗请求的每个语言表键都必须在中文表里——缺键时界面会原样显示键名
    ///（此前中文表缺 `prop.channels`，技术信息行显示成「prop.channels: 2」）。
    #[test]
    fn property_row_keys_exist_in_zh_table() {
        let i18n = tuneux_commonx::build_i18n("zh", zh_table());
        for key in tuneux_mediax::metadata::PROPERTY_ROW_KEYS {
            assert_ne!(i18n.t(key), *key, "中文表缺键 {key}");
        }
    }

    #[test]
    fn default_config_is_terminal_native() {
        let cfg = Config::default();
        assert_eq!(cfg.skin, "终端原生");
        assert_eq!(cfg.lang, "zh");
        assert!((cfg.volume - 1.0).abs() < 1e-6);
    }

    #[test]
    fn config_roundtrip() {
        let tmp = std::env::temp_dir().join("tuneux_max_config_roundtrip.toml");
        let _ = std::fs::remove_file(&tmp);
        let cfg = Config {
            volume: 0.42,
            repeat: RepeatMode::List,
            shuffle_mode: "tracks".to_string(),
            lang: "en".to_string(),
            browser_ratio: 0.45,
            recent_files: vec![PathBuf::from("/recent/a.flac")],
            recent_folders: vec![PathBuf::from("/recent")],
            recent_playlist_names: vec!["最近列表".to_string()],
            ..Config::default()
        };
        save_to(&tmp, &cfg).expect("保存应成功");
        let loaded = load_from(&tmp).expect("加载应成功");
        assert!((loaded.volume - 0.42).abs() < 1e-6);
        assert_eq!(loaded.lang, "en");
        assert!((loaded.browser_ratio - 0.45).abs() < 1e-6);
        assert_eq!(loaded.repeat, RepeatMode::List);
        assert_eq!(loaded.recent_files, cfg.recent_files);
        assert_eq!(loaded.recent_folders, cfg.recent_folders);
        assert_eq!(loaded.recent_playlist_names, cfg.recent_playlist_names);
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn invalid_keymap_entries_are_filtered_on_load() {
        let tmp = std::env::temp_dir().join("tuneux_max_keymap_filter.toml");
        std::fs::write(
            &tmp,
            "[keymap]\nbogus_action = \"x\"\ntoggle_play = \"foo\"\nnext = \"ctrl+q\"\nprev = \"P\"\n",
        )
        .expect("写测试配置");
        let cfg = load_from(&tmp).expect("加载应成功");
        let mut keymap = cfg.keymap;
        validate_keymap(&mut keymap, KEYMAP_ACTIONS, RESERVED_KEYS);
        assert!(!keymap.contains_key("bogus_action"), "未知动作应剔除");
        assert!(!keymap.contains_key("toggle_play"), "非法键描述应剔除");
        assert!(!keymap.contains_key("next"), "保留键应拒绝映射");
        assert_eq!(
            keymap.get("prev").map(String::as_str),
            Some("p"),
            "合法映射应保留"
        );
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn fixed_shortcuts_are_reserved_and_common_action_names_are_supported() {
        let mut keymap = HashMap::from([
            ("toggle_play".to_string(), "ctrl+c".to_string()),
            ("next".to_string(), "ctrl+s".to_string()),
            ("prev".to_string(), "ctrl+o".to_string()),
            ("cycle_visual".to_string(), "shift+v".to_string()),
            ("cycle_cover".to_string(), "shift+c".to_string()),
            ("cycle_spectrum".to_string(), "v".to_string()),
            ("toggle_cover".to_string(), "c".to_string()),
        ]);
        validate_keymap(&mut keymap, KEYMAP_ACTIONS, RESERVED_KEYS);
        assert!(!keymap.contains_key("toggle_play"), "ctrl+c 必须保留给退出");
        assert!(!keymap.contains_key("next"), "ctrl+s 必须保留给保存");
        assert!(!keymap.contains_key("prev"), "ctrl+o 必须保留给载入");
        assert_eq!(
            keymap.get("cycle_visual").map(String::as_str),
            Some("shift+v")
        );
        assert_eq!(
            keymap.get("cycle_cover").map(String::as_str),
            Some("shift+c")
        );
        assert_eq!(keymap.get("cycle_spectrum").map(String::as_str), Some("v"));
        assert_eq!(keymap.get("toggle_cover").map(String::as_str), Some("c"));
    }

    #[test]
    fn keymap_runtime_unsupported_descs_are_rejected() {
        assert!(runtime_key_desc_supported("space"));
        assert!(runtime_key_desc_supported("p"));
        assert!(runtime_key_desc_supported("shift+p"));
        assert!(runtime_key_desc_supported("ctrl+alt+p"));
        assert!(runtime_key_desc_supported("+"));
        assert!(!runtime_key_desc_supported("1"), "数字键运行时产生不了");
        assert!(!runtime_key_desc_supported("?"), "符号键运行时产生不了");
        assert!(
            !runtime_key_desc_supported("shift+space"),
            "shift 仅对字母有意义"
        );
        assert!(!runtime_key_desc_supported("f1"));
    }

    #[test]
    fn missing_config_falls_back_to_default() {
        let missing = std::env::temp_dir().join("tuneux_max_missing_12345.toml");
        let _ = std::fs::remove_file(&missing);
        assert!(load_from(&missing).is_none());
    }

    #[test]
    fn corrupt_files_are_backed_up_and_never_overwritten() {
        let dir = std::env::temp_dir().join("tuneux_max_corrupt_guard");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("tuneux-max.toml");
        let state_path = dir.join("tuneux-max-playlist.toml");
        std::fs::write(&config_path, "broken = [").unwrap();
        std::fs::write(&state_path, "broken = [").unwrap();

        let config_lock = AtomicBool::new(false);
        let (_, config_status) = load_config_from(&config_path, &config_lock);
        assert!(matches!(config_status, LoadStatus::Corrupt { .. }));
        assert!(config_lock.load(Ordering::SeqCst));
        save_to_if_unlocked(&config_path, &Config::default(), &config_lock)
            .expect("停写应静默成功");
        assert_eq!(std::fs::read_to_string(&config_path).unwrap(), "broken = [");

        let state_lock = AtomicBool::new(false);
        let (_, state_status) = load_state_from(&state_path, &state_lock);
        assert!(matches!(state_status, LoadStatus::Corrupt { .. }));
        assert!(state_lock.load(Ordering::SeqCst));
        save_state_to_if_unlocked(&state_path, &PlaylistState::default(), &state_lock)
            .expect("停写应静默成功");
        assert_eq!(std::fs::read_to_string(&state_path).unwrap(), "broken = [");
        assert!(dir.join("tuneux-max.toml.corrupt.bak").exists());
        assert!(dir.join("tuneux-max-playlist.toml.corrupt.bak").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_state_skips_non_utf8_bookmarks() {
        #[cfg(unix)]
        let invalid = {
            use std::os::unix::ffi::OsStrExt;
            PathBuf::from(std::ffi::OsStr::from_bytes(b"bad-\xff.mp3"))
        };
        #[cfg(windows)]
        let invalid = {
            use std::os::windows::ffi::OsStringExt;
            PathBuf::from(std::ffi::OsString::from_wide(&[0xd800]))
        };
        let valid = PathBuf::from("valid.mp3");
        let mut state = PlaylistState::default();
        state.bookmarks.add(&invalid, None, 1.0, "invalid");
        state.bookmarks.add(&valid, None, 2.0, "valid");
        let path = std::env::temp_dir().join(format!(
            "tuneux-max-bookmark-utf8-{}.toml",
            std::process::id()
        ));
        let skipped = save_state_to_if_unlocked(&path, &state, &AtomicBool::new(false))
            .expect("非 UTF-8 书签不得拖垮整份状态");
        assert_eq!(skipped, 1);
        let text = std::fs::read_to_string(&path).expect("读取保存结果");
        let saved: PlaylistState = toml::from_str(&text).expect("保存结果应可解析");
        assert_eq!(saved.bookmarks.items.len(), 1);
        assert_eq!(saved.bookmarks.items[0].path, valid);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn real_english_table_covers_every_chinese_key() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../locales/en.txt");
        let english = LangTable::load(&path).expect("英文语言表应可加载");
        for key in zh_table().keys() {
            assert!(english.get(key).is_some(), "en.txt 缺少 {key}");
        }
    }
}
