//! # 应用状态与按键分派
//!
//! 持有 TUI 全部运行时状态：音频引擎、文件浏览器、播放列表、元数据缓存、
//! 配色主题、面板焦点、面板开合（浏览器/封面/歌词/频谱）、搜索、关于弹窗等。
//! 所有键盘输入在此分派。
//!
//! 键位与 tuneux 统一：基础层与 tuneux 完全一致，-fx 只做加法（菜单栏 /
//! 命令模式 / 效果器面板等扩展层）。提供面板开合（b/c/v/l）、搜索（/）、
//! 关于（?）、清空二次确认（x x）、均衡器（e）、滤波器（f）、菜单栏（数字 1-8）。
//!
//! 本目录按领域拆分子模块（每个子模块一个 `impl App` 扩展块）：
//! - [`cue`]：CUE 分轨的列表展开与起播偏移
//! - [`media`]：元数据缓存、歌词加载、封面解码
//! - [`menu`]：菜单栏静态表与介质档标签
//! - [`playback`]：播放控制（engine 交互）
//! - [`search`]：搜索与过滤（含 SearchTarget 枚举）

pub mod cue;
pub mod file_picker;
pub mod media;
pub mod menu;
pub mod menu_dialog;
pub mod mouse;
pub mod playback;
pub mod search;

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crossbeam_channel;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use image;
use tuneux_corex as audio;
use tuneux_mediax;

use crate::config::{self, Config, LeftPanel, LyricsMode, PlaylistState, SpectrumMode};
use crate::fs_browser::{self, FsBrowser};
use crate::playlist::{self, Playlist};
use tuneux_mediax::lyrics;
use tuneux_mediax::metadata::TrackMetadata;

use super::theme::Palette;

// 搜索目标重导出：render/layout.rs 依赖 `crate::tui::app::SearchTarget` 路径。
pub use self::search::SearchTarget;

use self::menu::{menus, MenuAction};

/// 应用运行时状态。
pub struct App {
    /// 当前生效的调色板（来自皮肤清单选中项；None = 内置藏青配色）。
    pub skin: Option<Palette>,
    /// 已加载的第一方皮肤清单（验签 Trusted；名称 + 调色板）。
    pub skins: Vec<LoadedSkin>,
    /// 当前皮肤在共享顺序中的序号；第 4 项为内置藏青，其余为插件皮肤。
    pub skin_sel: usize,
    /// 皮肤选择器弹窗开关。
    pub skin_picker: bool,
    /// 语言选择器是否打开（↑↓ 选、Enter 确认立即生效、Esc 取消）。
    pub lang_picker: bool,
    /// 语言选择器当前高亮索引。
    pub lang_picker_sel: usize,
    /// 可用语言列表（启动时扫描 locales/ + 内置 zh，形如 [("zh","中文"),("en","English")]）。
    pub lang_list: Vec<(String, String)>,
    /// 选择器内高亮序号，与 `skin_sel` 共用共享顺序。
    pub skin_picker_sel: usize,
    /// 打开选择器前的生效皮肤（Esc 取消时恢复）。
    skin_prev: Option<Palette>,
    /// 已装载的可视化面板插件清单（「可视化-*」前缀扫描，验签 Trusted）。
    pub visual_plugins: Vec<LoadedVisual>,
    /// 插件面板当前画面（每帧由插件 tick 产出；无插件 / 无画面时为空）。
    pub visual_text: String,
    /// 音频引擎（后台解码 + 播放线程）。初始化失败为 None（播放不可用）。
    pub engine: Option<audio::Engine>,
    /// 文件浏览器（左侧面板）。
    pub browser: FsBrowser,
    /// 添加文件/文件夹弹窗；None 表示未打开。
    pub file_picker: Option<tuneux_commonx::file_picker::FilePicker>,
    /// 本次选择确认后是否替换当前列表并播放。
    pub file_picker_replace: bool,
    /// 最近记录/播放列表管理弹窗。
    pub menu_dialog: Option<menu_dialog::MenuDialog>,
    /// 管理弹窗列表命中矩形。
    pub menu_dialog_list_rect: std::cell::Cell<ratatui::layout::Rect>,
    /// 弹窗是否正在编辑路径。
    pub file_picker_path_edit: bool,
    /// 弹窗列表命中矩形（渲染层每帧写入）。
    pub file_picker_list_rect: std::cell::Cell<ratatui::layout::Rect>,
    /// 目录异步载入通道：后台线程读目录后发回 (代次, 目录, 结果)。
    pub dir_load_tx:
        crossbeam_channel::Sender<(u64, PathBuf, Result<Vec<crate::fs_browser::Entry>, String>)>,
    pub dir_load_rx:
        crossbeam_channel::Receiver<(u64, PathBuf, Result<Vec<crate::fs_browser::Entry>, String>)>,
    /// 目录载入代次：每次导航 +1，用于丢弃陈旧结果（快速连按返回上级时不覆盖新目录）。
    pub dir_load_gen: u64,
    /// 浏览器搜索的异步收集：后台线程递归收集目录树后发回 (代次, 条目, 是否截断)。
    pub search_load_tx: crossbeam_channel::Sender<(u64, Vec<crate::fs_browser::Entry>, bool)>,
    /// 浏览器搜索收集接收端。
    pub search_load_rx: crossbeam_channel::Receiver<(u64, Vec<crate::fs_browser::Entry>, bool)>,
    /// 搜索收集代次：每次进入搜索 +1，用于丢弃陈旧收集（重进搜索 / 切目录后）。
    pub search_load_gen: u64,
    /// 播放列表（右侧主面板，多列展示）。
    pub playlist: Playlist,
    /// 播放列表持久化状态（退出/定时落盘，下次启动恢复）。
    pub playlist_state: PlaylistState,
    /// 当前列表明确加入过的来源文件夹。
    pub playlist_sources: Vec<PathBuf>,
    /// i18n 查询器：请求语言表（`locales/<lang>.txt`）+ zh 内置兜底。
    pub i18n: tuneux_commonx::I18n,
    /// ReplayGain 增益缓存：path → 整曲增益（dB）。首次播放无缓存（增益 1.0），
    /// 播放中引擎测量完成后缓存，下次播放该曲生效。随 tuneux-fx-playlist.toml 落盘。
    pub replay_gain_cache: std::collections::BTreeMap<PathBuf, f64>,
    /// 焦点面板：浏览器 ↔ 播放列表（Tab 切换）。
    pub focus: playlist::Panel,
    /// 左侧面板状态（`b` 浏览器 / `c` 封面，二者互斥；隐藏时列表占满）。
    pub left_panel: LeftPanel,
    /// 频谱显示模式（`v` 键切换：关 → 半屏 → 全屏 → 示波器 → 插件面板 → 指针表 → 关）。
    pub spectrum_mode: SpectrumMode,
    /// 播放介质风格（`m` 键循环 / 菜单选择：无 → 4 磁带 → 4 黑胶 → 无）。
    /// 只作用于声音（corex DSP 修饰），不改变界面布局。
    pub playback_medium: audio::PlaybackMedium,
    /// ReplayGain 响度归一开关（镜像 config，菜单勾选 / 执行共用）。
    pub replay_gain: bool,
    /// 歌词显示模式（`l` 键切换：隐藏 ↔ 显示，可与频谱共存）。
    pub lyrics_mode: LyricsMode,
    /// 当前曲目的歌词（.lrc 优先，内嵌兜底，无则 None）。
    pub current_lyrics: Option<lyrics::Lyrics>,
    /// 封面图解码缓存：(曲目路径, 已解码图)。切歌清空，同曲复用。
    pub cover_cache: Option<(PathBuf, image::DynamicImage)>,
    /// 封面缩略图缓存：(曲目路径, 目标像素宽, 目标像素高, 实际缩放宽, 实际缩放高, RGBA)。
    /// 命中时跳过每帧 resize（仅在封面或面板尺寸变化时 resize 一次）。
    pub cover_thumb: Option<(PathBuf, u32, u32, u32, u32, image::RgbaImage)>,
    /// 封面解码负缓存：记录解码失败的曲目路径。命中后不再重试、不刷屏，
    /// 切到别的曲目（路径不同）自然失效；回到该曲目仍跳过（避免每帧重解码）。
    pub cover_failed_path: Option<PathBuf>,
    /// 无封面负标记：已确认标签里没有封面的文件路径。命中后切回该曲
    /// 不再重复做整文件标签探测（省一次重复解析）。
    pub coverless_files: std::collections::HashSet<PathBuf>,
    /// 封面浏览：选中的专辑索引（0 起）。
    pub cover_browser_sel: usize,
    /// 封面浏览：网格滚动偏移（第一个可见专辑的索引）。
    pub cover_browser_scroll: usize,
    /// 鼠标命中矩形（渲染层每帧写；Cell 使 &App 可写）。
    pub browser_list_rect: std::cell::Cell<ratatui::layout::Rect>,
    /// 主菜单下拉的命中矩形（渲染侧每帧写入，鼠标侧判定用；与浏览器/列表面板同款）。
    pub menu_dropdown_rect: std::cell::Cell<ratatui::layout::Rect>,
    /// 子菜单下拉的命中矩形：与主下拉分记，后画的子菜单不再覆盖主矩形，
    /// 点击解析与渲染同源。
    pub menu_sub_rect: std::cell::Cell<ratatui::layout::Rect>,
    pub playlist_list_rect: std::cell::Cell<ratatui::layout::Rect>,
    /// 上次左键点击（时刻 + 坐标）——双击判定。
    last_click: Option<(std::time::Instant, u16, u16)>,
    /// 封面浏览：当前可视格数（渲染时写入，按键层据此让选中滚入可视窗）。
    pub cover_browser_visible: usize,
    /// 封面浏览：当前可视列数（渲染时写入，按键层据此做左右移动与按行翻页）。
    pub cover_browser_cols: usize,
    /// 封面墙缩略图缓存 + 后台池（三产品共用，口径统一在 mediax）。
    /// 渲染只读已就绪的缓存；未命中时由 `thumb` 提交后台请求并先返回 None。
    pub cover_thumbs: tuneux_mediax::CoverThumbStore,
    /// 连续播放失败计数：列表全损坏时避免自动跳曲无限循环（达到阈值即停止）。
    pub consecutive_failures: u32,
    /// 当前正在播放（或已加载）的文件路径。
    pub current_path: Option<PathBuf>,
    /// 当前曲目元数据（标题/艺术家/时长/技术参数）。
    pub current_metadata: Option<TrackMetadata>,
    /// 元数据缓存（路径 → 元数据），避免重复读盘解析。
    pub metadata_cache: HashMap<PathBuf, TrackMetadata>,
    /// 启动恢复与扫描合入共用的后台元数据池。
    pub metadata_pool: tuneux_mediax::metadata_pool::MetadataPool,
    /// 已提交、尚未回填的路径，防止同一文件在结果到达前重复排队。
    pub metadata_pending: std::collections::HashSet<PathBuf>,
    /// 元数据缓存的使用序（队尾 = 最近使用）：LRU 上限维护，超限逐出队头
    /// （最久未用），但绝不逐出正在播放的曲目。
    pub metadata_order: std::collections::VecDeque<PathBuf>,
    /// 搜索模式：true 时输入框收字符、键全被吃，不再走全局快捷键。
    pub search_mode: bool,
    /// 搜索关键词（空 = 不过滤）。
    pub search_query: String,
    /// 搜索目标面板（播放列表 / 文件浏览器）。
    pub search_target: SearchTarget,
    /// 命令模式：`:` 唤起，输入命令回车执行（fx 扩展层，供后续插件注册命令）。
    pub command_mode: bool,
    /// 当前命令输入内容。
    pub command_query: String,
    /// 共享扫描池（mediax 下沉：1 walker + N 工人，替代单线程 add_dir_async）。
    pub scan_pool: tuneux_mediax::scan_pool::ScanPool,
    pub track_envelope: Vec<f32>,
    /// 菜单栏是否激活（数字 1-8 唤起，方向键/Enter 导航）。
    pub menu_active: bool,
    /// 激活的顶级菜单下标（0-7）。
    pub menu_top: usize,
    /// 当前顶级菜单的下拉是否展开。
    pub menu_dropdown: bool,
    /// 展开下拉中的选中项下标。
    pub menu_item: usize,
    /// 展开的子菜单：值为父项在当前下拉中的下标（None = 未展开）。
    pub menu_sub: Option<usize>,
    /// 子菜单中的选中项下标。
    pub menu_sub_item: usize,
    /// 引擎最近一次错误（短暂显示后自动清除）。
    pub last_error: Option<String>,
    /// 错误产生时刻（用于到期清除）。
    pub last_error_at: Option<Instant>,
    /// 频谱字符的 100ms 时间槽，与重绘次数无关。
    pub spectrum_tick: u64,
    /// 频谱峰值保持状态机（频段维度，0.0-1.0），用于"峰值保持白帽"：
    /// 绿柱实时跟随能量，白帽从峰值缓慢下落。用 RefCell 内部可变，便于渲染侧持 `&App` 更新。
    pub spectrum_peaks: std::cell::RefCell<audio::spectrum::SpectrumPeakHold>,
    /// 指针表针物理（L/R 双针；渲染侧 RefCell 借用更新——与频谱峰帽同口径）。
    pub gauge_needles: std::cell::RefCell<[tuneux_commonx::gauge::NeedlePhys; 2]>,
    /// 鼠标单击列表行后保持当前滚动位置，防止双击第二次点击落到偏移后的行。
    pub keep_scroll_after_click: bool,
    /// "关于"弹窗是否可见（`?` 键切换，任意键关闭）。
    pub about_visible: bool,
    /// 快捷键一览弹窗（内容从菜单静态表生成；任意键关闭）。
    pub shortcuts_visible: bool,
    /// 书签列表弹窗（Enter 跳转、d 删除、Esc 关闭）。
    pub bookmark_popup: bool,
    /// 书签弹窗当前选中下标。
    pub bookmark_sel: usize,
    /// 插件管理页是否可见（只读列表；页内 u 重载已装插件、Esc 关闭）。
    pub plugins_visible: bool,
    /// 插件管理页的行缓存（打开页 / 重载后刷新，渲染不做 IO）。
    pub plugin_rows: Vec<PluginRow>,
    /// 插件目录的展示文本（与 plugin_rows 同批刷新）。
    pub plugin_dir_text: String,
    /// 退出请求标志：菜单「文件 › 退出」经鼠标路径触发时置位，主循环据此退出
    ///（键盘路径由 handle_menu_key 直接返回 false）。
    pub quit_requested: bool,
    /// 当前曲目属性弹窗（i / Alt+Enter）。
    pub properties_visible: bool,
    /// 均衡器面板是否可见（「音效 › 均衡器」/ e 键打开，Esc 关闭）。
    pub eq_visible: bool,
    /// 滤波器面板可见性（「音效 › 滤波器」/ f 键切换）。
    pub filter_visible: bool,
    /// 滤波器参数选中索引（0=截止，1=谐振）。
    pub filter_sel: usize,
    /// 滤波器面板记账的引擎槽位：未记账才 alloc，此后调节/渲染
    /// 恒用同一槽位——每键/每帧重查 alloc 会让调节漂移到下一个空闲槽；
    /// None = 尚未记账或引擎缺失/槽位占满。面板开合不释放槽位，
    /// 设置与启用态跨开关保留（与均衡器同口径）。
    pub filter_slot: Option<u32>,
    /// 均衡器当前选中的段（0-9，↑/↓ 调增益、←/→ 切段）。
    pub eq_band_sel: usize,
    /// 已加载的第一方均衡器插件（持有其 WASM 实例与槽位共享）。
    pub eq_plugin: Option<tuneux_pinx::LoadedPlugin>,
    /// 第一方均衡器占用的槽位号（v2 动态多槽位）。
    pub eq_slot: u32,
    /// 压缩器面板是否可见（「工具 › 压缩器」打开，Esc 关闭）。
    pub comp_visible: bool,
    /// 压缩器当前选中参数（0=阈值 1=压缩比 2=启动 3=释放 4=补偿）。
    pub comp_param_sel: usize,
    /// 已加载的第一方压缩器插件。
    pub comp_plugin: Option<tuneux_pinx::LoadedPlugin>,
    /// 第一方压缩器占用的槽位号。
    pub comp_slot: u32,
    /// 清空播放列表的确认状态：true 时再按 x 才真正清空（防误触）。
    pub pending_clear: bool,
    /// 清空确认的发起时刻：与提示同寿命（5 秒过期），防止"提示已消失、
    /// 几分钟后随手按 x 仍无提示清空"。
    pub pending_clear_at: Option<Instant>,
    /// 删除播放列表的两次确认布防时刻（第一次执行「删除播放列表」时记下，
    /// 5 秒内再次执行才真删；切换 / 新建 / 复制 / 重命名列表时取消）。
    pub pending_delete_playlist_at: Option<Instant>,
    /// 书签跳转 CUE 分轨的瞬时偏移（秒，相对分轨头）：`jump_bookmark` 设置，
    /// `play_and_update_current` 的 CUE 分支消费（用后即清）；平时为 `None`。
    pub pending_cue_offset: Option<f64>,
    /// 替换打开尚未产出有效条目时保留的原队列快照。
    open_rollback: Option<OpenRollback>,
}

struct OpenRollback {
    playlist: crate::playlist::Playlist,
    sources: Vec<PathBuf>,
    current_path: Option<PathBuf>,
    current_metadata: Option<tuneux_mediax::metadata::TrackMetadata>,
}

/// 官方（第一方）插件签名公钥（Ed25519，32 字节）：宿主内置的信任根。
///
/// 随二进制分发、运行时不可替换；用它验证随包分发的全部 9 组 .sig
///（均衡器 / 压缩器 / 皮肤 7）——v3 验签命中 → Trusted，无 .sig /
/// 验签失败 → Unsigned（降级）。
/// 对应私钥只存仓库外本地文件，绝不入库、绝不写进二进制。
const OFFICIAL_PUBKEY: [u8; 32] = [
    0x9a, 0xc3, 0x5b, 0x76, 0xa9, 0xaf, 0xbe, 0x5f, 0xfc, 0xab, 0x74, 0x35, 0xeb, 0xaf, 0xb2, 0x83,
    0x46, 0x56, 0x55, 0xda, 0x84, 0x58, 0xd9, 0xec, 0x3f, 0x4d, 0xa3, 0xb8, 0x4e, 0xb8, 0xcb, 0x29,
];

/// 把 KeyEvent 翻译为规范化键描述（与基础版 keys.rs 同源）。
///
/// 空值 = 不可自定义的键（F 键 / 方向外的功能键 / 修饰键本体）。
/// 两侧（事件侧与配置侧）都经同一规范化再比较，容忍大小写、别名、
/// 修饰符顺序等写法差异。
fn key_to_desc(key: &KeyEvent) -> Option<String> {
    // 先解出基础键名；空值 = 不可自定义的键
    let base = match key.code {
        KeyCode::Char(' ') => "space".to_string(),
        KeyCode::Char(c) => {
            // 字母恒转小写：无修饰大写只来自 CapsLock，归一后配置 "n" 恒命中；
            // SHIFT 在下方单独计 shift+ 前缀（屏蔽终端大小写差异）。
            if c.is_ascii_alphabetic() {
                c.to_ascii_lowercase().to_string()
            } else {
                c.to_string()
            }
        }
        KeyCode::Tab => "tab".to_string(),
        KeyCode::Enter => "enter".to_string(),
        KeyCode::Esc => "esc".to_string(),
        KeyCode::Backspace => "backspace".to_string(),
        KeyCode::Up => "up".to_string(),
        KeyCode::Down => "down".to_string(),
        KeyCode::Left => "left".to_string(),
        KeyCode::Right => "right".to_string(),
        KeyCode::Home => "home".to_string(),
        KeyCode::End => "end".to_string(),
        _ => return None,
    };

    // 前缀修饰符；符号键的 SHIFT 是"打出符号"本身，不计入前缀
    let is_alpha = matches!(key.code, KeyCode::Char(c) if c.is_ascii_alphabetic());
    let mut desc = String::new();
    if is_alpha && key.modifiers.contains(KeyModifiers::SHIFT) {
        desc.push_str("shift+");
    }
    if key.modifiers.contains(KeyModifiers::CONTROL) {
        desc.push_str("ctrl+");
    }
    if key.modifiers.contains(KeyModifiers::ALT) {
        desc.push_str("alt+");
    }
    desc.push_str(&base);
    Some(desc)
}
/// 把按键事件翻译成自定义动作名：`KeyEvent → 键描述 → 反查 keymap`。
///
/// 两侧（事件侧与配置侧）都经 `parse_key_desc` 规范化后再比较，
/// 容忍大小写、别名、修饰符顺序等写法差异。找不到返回 None。
fn keycode_to_action<'a>(
    key: &KeyEvent,
    keymap: &'a std::collections::HashMap<String, String>,
) -> Option<&'a str> {
    let desc = key_to_desc(key)?;
    keymap.iter().find_map(|(action, configured)| {
        if tuneux_commonx::parse_key_desc(configured).as_deref() == Some(desc.as_str()) {
            Some(action.as_str())
        } else {
            None
        }
    })
}

/// 追加一条插件加载核查记录（首见判定：日志里是否已出现过该 **log_id**）。
/// 日志失败不阻断插件加载（核查日志是卫生措施，非功能门槛）。
///
/// `log_id` 必须**逐插件唯一**，且与插件的**签名 id 无关**：
/// - 签名 id 参与 v3 域分离与长度前缀消息，改动会让既有 `.sig` 全部失配，
///   所以皮肤 / 可视化这类"一个 id 带多个插件"的族不能靠改签名 id 来区分；
/// - 而核查日志是按 id 做子串匹配判首见的（`plugin={id} `），同一 id 下的
///   第 2 个及以后的插件恒被判"已见过"，first_seen 语义失真。
///   故此处传日志键（如 `tuneux-vis:可视化-自定义`），签名侧仍用族 id。
fn record_plugin_load(
    log_id: &str,
    tristate: tuneux_pinx::Tristate,
    granted: Vec<tuneux_pinx::Capability>,
) {
    let journal = tuneux_pinx::journal::Journal::new(config::plugin_log_path());
    let seen = std::fs::read_to_string(journal.path())
        .map(|content| {
            content
                .lines()
                .any(|line| line.contains(&format!("plugin={log_id} ")))
        })
        .unwrap_or(false);
    let record =
        tuneux_pinx::journal::LoadRecord::now(log_id.to_string(), tristate, granted, !seen);
    let _ = journal.append(&record);
}

/// 装载一个第一方插件的前置（从插件目录读 .wasm/.manifest/.sig）：
/// 解析清单 → 官方验签 → 宿主装载 → Trusted 校验，任一步失败返回 None。
///
/// `allowed` 为宿主侧允许集（求交授予）：`None` 取申请集自身（效果器插件，
/// 清单声明即授予）；皮肤插件传固定窄集（纵深防御——清单被篡改多声明
/// 能力也拿不到）。返回 (已装载插件, 实际授予的能力集)，授予集供调用方
/// 写核查日志。init 由调用方按各自语义触发（效果器携槽位号，皮肤固定 0）。
fn load_first_party_core(
    engine: Option<&audio::Engine>,
    name: &str,
    id: &str,
    allowed: Option<&[tuneux_pinx::Capability]>,
) -> Option<(tuneux_pinx::LoadedPlugin, Vec<tuneux_pinx::Capability>)> {
    let dir = config::plugins_dir();
    let wasm = std::fs::read(dir.join(format!("{name}.wasm"))).ok()?;
    let manifest = std::fs::read_to_string(dir.join(format!("{name}.manifest"))).ok()?;
    if tuneux_pinx::manifest_plugin_id(&manifest)
        .ok()?
        .is_some_and(|manifest_id| manifest_id != id)
    {
        return None;
    }
    // 官方签名 .sig（64 字节，随包分发）：验签证明「第一方 + 未被篡改」。
    let sig: [u8; 64] = std::fs::read(dir.join(format!("{name}.sig")))
        .ok()?
        .try_into()
        .ok()?;
    // MV3 式能力清单：manifest 文件声明能力（音频效果器参数写入 / 皮肤供色）。
    let requested = tuneux_pinx::parse_manifest(&manifest).ok()?;
    // 允许集缺省取申请集；授予 = 申请 ∩ 允许（保序，与 pinx 仲裁同口径）。
    let allowed = allowed.unwrap_or(&requested);
    let granted: Vec<tuneux_pinx::Capability> = requested
        .iter()
        .filter(|c| allowed.contains(c))
        .copied()
        .collect();
    let eq_slots = engine.map(|e| e.eq_slots()).unwrap_or_else(|| {
        std::array::from_fn(|_| std::sync::Arc::new(tuneux_corex::EqParams::new()))
    });
    let comp_slots = engine.map(|e| e.compressor_slots()).unwrap_or_else(|| {
        std::array::from_fn(|_| std::sync::Arc::new(tuneux_corex::CompressorParams::new()))
    });
    let host = tuneux_pinx::WasmHost::new(100_000, 4, eq_slots, comp_slots);
    // 第一方插件：官方公钥验签（Trusted 才加载），申请集 = manifest 声明。
    let trust = tuneux_pinx::TrustList::from_parts(vec![OFFICIAL_PUBKEY]);
    // 第一方插件必须验签为 Trusted：用 load_enforced 把「不静默降级」变成
    // 运行时事实——未达 Trusted 直接 PolicyDenied，不靠手工查 tristate。
    let plugin = host
        .load_enforced(
            &wasm,
            id,
            manifest.as_bytes(),
            Some((&OFFICIAL_PUBKEY, &sig)),
            &trust,
            &requested,
            allowed,
            tuneux_pinx::LoadPolicy::Silent,
        )
        .ok()?;
    Some((plugin, granted))
}

/// 加载一个第一方插件（效果器形态）：装载验签通过后分配槽位并 init。
/// alloc 从对应槽位池分配一个槽位（返回槽位号）。任一文件缺失 / 编译 /
/// 实例化 / init 失败返回 None（面板据此提示）。
/// 返回 (槽位号, 已装载插件, 授予的能力集)——能力集供调用方写核查日志。
/// 槽位在装载验签通过后才分配：文件缺失 / 验签失败不再占用槽位
///（旧实现在读文件后即分配，失败路径会漏占一个槽）。
fn load_first_party_plugin(
    engine: &audio::Engine,
    name: &str,
    id: &str,
    alloc: impl FnOnce(&audio::Engine) -> Option<u32>,
) -> Option<(u32, tuneux_pinx::LoadedPlugin, Vec<tuneux_pinx::Capability>)> {
    let (mut plugin, granted) = load_first_party_core(Some(engine), name, id, None)?;
    // 分配槽位（v2 动态多槽位）；插件 init 携带 slot id 写参数。
    let slot = alloc(engine)?;
    if plugin.call_init(slot).is_err() {
        if id == tuneux_pinx::EQ_ID {
            engine.free_eq_slot(slot);
        } else if id == tuneux_pinx::COMP_ID {
            engine.free_compressor_slot(slot);
        }
        return None;
    }
    Some((slot, plugin, granted))
}

/// 加载第一方均衡器插件（共享引擎的均衡器槽位）。
fn load_eq_plugin(
    engine: &audio::Engine,
) -> Option<(u32, tuneux_pinx::LoadedPlugin, Vec<tuneux_pinx::Capability>)> {
    load_first_party_plugin(engine, "equalizer", tuneux_pinx::EQ_ID, |e| {
        e.alloc_eq_slot().map(|(s, _)| s)
    })
}

/// 加载第一方压缩器插件（共享引擎的压缩器槽位）。
fn load_comp_plugin(
    engine: &audio::Engine,
) -> Option<(u32, tuneux_pinx::LoadedPlugin, Vec<tuneux_pinx::Capability>)> {
    load_first_party_plugin(engine, "compressor", tuneux_pinx::COMP_ID, |e| {
        e.alloc_compressor_slot().map(|(s, _)| s)
    })
}

/// 一份已加载的皮肤（名称 + 调色板）。
pub struct LoadedSkin {
    /// 皮肤名（皮肤文本 `name=` 键；缺省用文件名去前缀）。
    pub name: String,
    /// 插件文件主名（不含扩展名）：插件管理页据此核对加载状态。
    pub stem: String,
    /// 解析出的调色板。
    pub palette: Palette,
}

/// 一份已加载的可视化面板插件（名称 + 实例）。
pub struct LoadedVisual {
    /// 插件文件主名（「可视化-*」前缀 stem）。
    pub name: String,
    /// 已装载的 WASM 实例。
    pub plugin: tuneux_pinx::LoadedPlugin,
}

/// 插件管理页的一行（plugins/ 目录扫描结果 + 加载状态）。
pub struct PluginRow {
    /// 插件文件主名。
    pub name: String,
    /// 类型列的 i18n key（效果器 / 皮肤 / 可视化 / 未知）。
    pub kind_key: &'static str,
    /// 当前是否已加载。
    pub loaded: bool,
}

/// 加载全部第一方可视化面板插件（能力 `meter_read`）：扫描 plugins/ 下
///「可视化-*」前缀的全部 .wasm，逐份验签（仅 Trusted 入清单）、init。
/// 与皮肤同口径：文件缺失 / 验签非 Trusted / 解析失败 → 跳过；成功装载并 init 后记录。
/// 可视化插件不占效果器槽位（init 传 0）；tick 为可选导出。
fn load_visual_plugins(engine: &audio::Engine) -> Vec<LoadedVisual> {
    let allowed = [tuneux_pinx::Capability::MeterRead];
    let dir = config::plugins_dir();
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| {
                    let p = e.path();
                    let stem = p.file_stem()?.to_str()?.to_owned();
                    (p.extension()?.to_str()? == "wasm" && stem.starts_with("可视化-"))
                        .then_some(stem)
                })
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    let mut out = Vec::new();
    for file_stem in names {
        let Some((mut plugin, granted)) = load_first_party_core(
            Some(engine),
            &file_stem,
            tuneux_pinx::VIS_ID,
            Some(&allowed),
        ) else {
            continue;
        };
        if plugin.call_init(0).is_err() {
            continue;
        }
        // 日志键带文件名（签名 id 仍是 tuneux_pinx::VIS_ID，见 record_plugin_load 说明）。
        record_plugin_load(&format!("tuneux-vis:{file_stem}"), plugin.tristate, granted);
        out.push(LoadedVisual {
            name: file_stem,
            plugin,
        });
    }
    out
}

/// 加载全部第一方皮肤插件（能力 `theme`）：扫描 plugins/ 下「皮肤-*」
/// 前缀的全部 .wasm，逐份验签（仅 Trusted 入清单）、init 后经
/// theme_register 取皮肤文本解析为调色板（插件只供色）。
///
/// 能力面固定收紧为 `[theme]`——manifest 多声明的能力一律不授予（纵深
/// 防御，与效果器插件的「清单声明即授予」口径不同）。任一文件缺失 /
/// 验签非 Trusted / 解析失败 → 跳过该份；成功装载并 init 后记录，不阻断启动。
/// 清单按双端共享主题顺序排序；无皮肤文件时选择器只剩内置藏青。
fn load_skin_palettes(engine: Option<&audio::Engine>) -> Vec<LoadedSkin> {
    let allowed = [tuneux_pinx::Capability::Theme];
    let dir = config::plugins_dir();
    // 收集「皮肤-*.wasm」文件名（排序保证清单顺序稳定）。
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| {
                    let p = e.path();
                    let stem = p.file_stem()?.to_str()?.to_owned();
                    (p.extension()?.to_str()? == "wasm" && stem.starts_with("皮肤-"))
                        .then_some(stem)
                })
                .collect()
        })
        .unwrap_or_default();
    names.sort();

    let mut out: Vec<LoadedSkin> = Vec::new();
    for file_stem in names {
        let id = tuneux_pinx::ids::skin_id_for_stem(&file_stem);
        let Some((mut plugin, granted)) =
            load_first_party_core(engine, &file_stem, &id, Some(&allowed))
        else {
            continue;
        };
        if plugin.call_init(0).is_err() {
            continue;
        }
        record_plugin_load(&id, plugin.tristate, granted);
        let Some(text) = plugin.theme().and_then(|b| std::str::from_utf8(b).ok()) else {
            continue;
        };
        let Some(palette) = Palette::from_skin(text) else {
            continue;
        };
        // 皮肤名：文本 name= 键优先，文件名去「皮肤-」前缀兜底。
        let fallback = file_stem.trim_start_matches("皮肤-").to_string();
        let name = crate::tui::theme::skin_name(text).unwrap_or(fallback);
        out.push(LoadedSkin {
            name,
            stem: file_stem,
            palette,
        });
    }
    sort_skins(&mut out);
    out
}

fn sort_skins(skins: &mut [LoadedSkin]) {
    let rank = |name: &str| {
        tuneux_displayx::THEME_ORDER
            .iter()
            .position(|theme| theme.name == name)
            .unwrap_or(usize::MAX)
    };
    skins.sort_by(|a, b| {
        rank(&a.name)
            .cmp(&rank(&b.name))
            .then_with(|| a.name.cmp(&b.name))
    });
}

const BUILTIN_SKIN_INDEX: usize = 4;
const DEFAULT_SKIN_NAME: &str = "终端原生";

/// 内置藏青位于深蓝之后；皮肤缺件时前移到实际插入位，不从清单中消失。
pub(crate) fn builtin_skin_index(skins: &[LoadedSkin]) -> usize {
    skins.len().min(BUILTIN_SKIN_INDEX)
}

pub(crate) fn skin_by_index(skins: &[LoadedSkin], index: usize) -> Option<&LoadedSkin> {
    let builtin = builtin_skin_index(skins);
    if index == builtin {
        return None;
    }
    let skin_index = if index < builtin {
        index
    } else {
        index.checked_sub(1)?
    };
    skins.get(skin_index)
}

fn skin_index_by_name(skins: &[LoadedSkin], name: &str) -> usize {
    let wanted = if name.is_empty() {
        DEFAULT_SKIN_NAME
    } else {
        name
    };
    let builtin = builtin_skin_index(skins);
    skins
        .iter()
        .position(|skin| skin.name == wanted)
        .map(|index| if index < builtin { index } else { index + 1 })
        .unwrap_or(builtin)
}

fn skin_name_by_index(skins: &[LoadedSkin], index: usize) -> String {
    if index == builtin_skin_index(skins) {
        return "藏青".to_string();
    }
    skin_by_index(skins, index)
        .map(|skin| skin.name.clone())
        .unwrap_or_default()
}

impl App {
    /// 新建应用状态：启动引擎、打开浏览器（上次目录）、恢复播放列表。
    pub fn new(config: &Config) -> Self {
        Self::new_with_audio(config, true)
    }

    #[cfg(test)]
    pub(crate) fn new_without_audio(config: &Config) -> Self {
        Self::new_with_audio(config, false)
    }

    fn new_with_audio(config: &Config, enable_audio: bool) -> Self {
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
        let (engine, engine_init_error) = if enable_audio {
            match audio::Engine::new(config.volume) {
                Ok(e) => (Some(e), None),
                Err(e) => (
                    None,
                    Some(i18n.t("msg.engine_fail").replace("{}", &e.to_string())),
                ),
            }
        } else {
            (None, None)
        };
        // 启动即下发介质风格，避免配置与声音不一致（介质纯声音修饰、无画面）。
        // 一并下发 ReplayGain 开关（默认关）。
        if let Some(e) = &engine {
            let log_path = tuneux_commonx::portable_path("tuneux-fx.log", "tuneux-fx");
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
        // 加载第一方均衡器插件（WASM 控制面，共享引擎的均衡器槽位）。
        // 失败仅静默——均衡器面板会显示"插件未加载"。
        let (eq_slot, eq_plugin) = engine
            .as_ref()
            .and_then(load_eq_plugin)
            .map(|(s, p, caps)| {
                record_plugin_load(tuneux_pinx::EQ_ID, p.tristate, caps);
                (Some(s), Some(p))
            })
            .unwrap_or((None, None));
        let (comp_slot, comp_plugin) = engine
            .as_ref()
            .and_then(load_comp_plugin)
            .map(|(s, p, caps)| {
                record_plugin_load(tuneux_pinx::COMP_ID, p.tristate, caps);
                (Some(s), Some(p))
            })
            .unwrap_or((None, None));
        // 加载全部第一方皮肤插件（能力 theme）：plugins/ 下「皮肤-*」前缀扫描。
        // 加载全部第一方可视化面板插件（能力 meter_read）：「可视化-*」前缀扫描。
        let visual_plugins = engine.as_ref().map(load_visual_plugins).unwrap_or_default();
        // 皮肤只供色，不依赖音频设备；无引擎时仍按相同官方验签链装载。
        let skins = load_skin_palettes(engine.as_ref());
        // 内置藏青位于共享顺序第 5 项，其余皮肤按同一顺序排列。
        // 旧配置里的 Norton 蓝 / 午夜蓝 已在 config 加载时迁移为「深蓝」。
        let skin_sel = skin_index_by_name(&skins, &config.skin);
        let skin = skin_by_index(&skins, skin_sel).map(|skin| skin.palette);
        // 恢复播放列表持久化状态（独立文件）。
        let (mut playlist_state, playlist_status) = config::load_playlist_state_with_status();
        let legacy_shuffle_mode = match config.shuffle_mode.as_str() {
            "off" | "" if config.shuffle => tuneux_mediax::ShuffleMode::Tracks,
            name => tuneux_mediax::ShuffleMode::parse(name),
        };
        if playlist_state.lists.is_empty() {
            playlist_state.lists.push(tuneux_mediax::SavedList {
                name: "默认".to_string(),
                items: std::mem::take(&mut playlist_state.items),
                current: playlist_state.current.take(),
                current_cue: playlist_state.current_cue.take(),
                shuffle: legacy_shuffle_mode.is_on(),
                shuffle_mode: legacy_shuffle_mode.as_str().to_string(),
                scoped_random: String::new(),
                source_dirs: Vec::new(),
            });
            playlist_state.active = 0;
        }
        playlist_state.active = playlist_state
            .active
            .min(playlist_state.lists.len().saturating_sub(1));
        for list in &mut playlist_state.lists {
            list.items
                .retain(|item| tuneux_mediax::m3u::is_playlist_item_path(&item.path));
        }
        let active_list = playlist_state
            .lists
            .get(playlist_state.active)
            .cloned()
            .unwrap_or_default();
        let playlist_sources = active_list.source_dirs.clone();
        // 文件损坏：走 UI 通道提示（此处已在 raw 模式，eprintln 会弄脏备用屏）；
        // 备份与停写锁已在加载函数内完成，本次会话不会覆写原文件。
        // 文案构造用 commonx 统一口径（备份成败两分支，含单元测试）。
        let playlist_corrupt_msg = tuneux_commonx::config_status::corrupt_flash_msg(
            &playlist_status,
            &i18n.t("msg.state_corrupt"),
            &i18n.t("msg.state_corrupt_nobackup"),
        );

        let mut playlist = Playlist::new();
        playlist.set_shuffle_mode(active_list.shuffle_mode());
        playlist.set_view(config.playlist_view);

        // 恢复条目立即显示；标签由后台池流式回填，启动不逐曲同步读盘。
        // 同一文件的 CUE 分轨只提交一次；失效路径自动跳过。
        let metadata_cache = HashMap::new();
        let metadata_pool = tuneux_mediax::metadata_pool::MetadataPool::new();
        let mut metadata_pending = std::collections::HashSet::new();
        for item in &active_list.items {
            if !item.path.exists() {
                continue;
            }
            playlist.add(item.clone());
            if metadata_pending.insert(item.path.clone()) {
                metadata_pool.submit(item.path.clone());
            }
        }

        // 自动选中上次播放的歌曲（高亮落在它上，用户按 Enter 才播放）。
        // CUE 优先按 path+分轨号定位，找不到再退回仅 path。
        if let Some(current_path) = &active_list.current {
            let cue_want = active_list.current_cue;
            let exact = playlist.items().iter().position(|it| {
                &it.path == current_path && it.cue.as_ref().map(|c| c.index) == cue_want
            });
            let fallback = playlist
                .items()
                .iter()
                .position(|it| &it.path == current_path);
            if let Some(index) = exact.or(fallback) {
                playlist.set_current(index);
                playlist.set_selected(index);
            }
        }

        // ReplayGain 缓存：从持久化状态载入上次会话的测量结果。
        let replay_gain_cache = playlist_state.replay_gain.clone();

        // 目录异步载入通道。
        let (dir_load_tx, dir_load_rx) = crossbeam_channel::unbounded();
        // 浏览器搜索收集与目录加入的后台通道（同机制，见对应字段说明）。
        let (search_load_tx, search_load_rx) = crossbeam_channel::unbounded();

        // 启动期错误合并展示：引擎失败与播放列表损坏共用 last_error 通道。
        let startup_error = match (engine_init_error, playlist_corrupt_msg) {
            (Some(a), Some(b)) => Some(format!("{a}；{b}")),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        let startup_error_at = startup_error.as_ref().map(|_| Instant::now());

        Self {
            skin,
            skins,
            skin_sel,
            skin_picker: false,
            lang_picker: false,
            lang_picker_sel: 0,
            lang_list: crate::config::scan_langs(),
            skin_picker_sel: 0,
            skin_prev: None,
            visual_plugins,
            visual_text: String::new(),
            engine,
            browser: FsBrowser::open(&initial, fs_browser::browser_config()),
            file_picker: None,
            file_picker_replace: false,
            menu_dialog: None,
            menu_dialog_list_rect: std::cell::Cell::new(ratatui::layout::Rect::default()),
            file_picker_path_edit: false,
            file_picker_list_rect: std::cell::Cell::new(ratatui::layout::Rect::default()),
            dir_load_tx,
            dir_load_rx,
            dir_load_gen: 0,
            search_load_tx,
            search_load_rx,
            search_load_gen: 0,
            playlist,
            playlist_state,
            playlist_sources,
            i18n,
            replay_gain_cache,
            // 浏览器可见时启动焦点落在浏览器（与 toggle_browser_panel 打开时
            // 置焦点的口径一致）；隐藏/封面时焦点在播放列表。
            focus: if config.left_panel == LeftPanel::Browser {
                playlist::Panel::Browser
            } else {
                playlist::Panel::Playlist
            },
            left_panel: config.left_panel,
            spectrum_mode: config.spectrum_mode,
            playback_medium: medium,
            replay_gain: config.replay_gain,
            lyrics_mode: config.lyrics_mode,
            current_lyrics: None,
            cover_cache: None,
            cover_thumb: None,
            cover_failed_path: None,
            coverless_files: std::collections::HashSet::new(),
            cover_browser_sel: 0,
            cover_browser_scroll: 0,
            browser_list_rect: std::cell::Cell::new(ratatui::layout::Rect::default()),
            menu_dropdown_rect: std::cell::Cell::new(ratatui::layout::Rect::default()),
            menu_sub_rect: std::cell::Cell::new(ratatui::layout::Rect::default()),
            playlist_list_rect: std::cell::Cell::new(ratatui::layout::Rect::default()),
            last_click: None,
            cover_browser_visible: 0,
            cover_browser_cols: 1,
            cover_thumbs: tuneux_mediax::CoverThumbStore::new(),
            consecutive_failures: 0,
            current_path: None,
            current_metadata: None,
            metadata_cache,
            metadata_pool,
            metadata_pending,
            metadata_order: std::collections::VecDeque::new(),
            search_mode: false,
            search_query: String::new(),
            search_target: SearchTarget::Playlist,
            command_mode: false,
            command_query: String::new(),
            scan_pool: tuneux_mediax::scan_pool::ScanPool::new(),
            track_envelope: vec![0.0; 256],
            menu_active: false,
            menu_top: 0,
            menu_dropdown: false,
            menu_item: 0,
            menu_sub: None,
            menu_sub_item: 0,
            last_error: startup_error,
            last_error_at: startup_error_at,
            spectrum_tick: 0,
            spectrum_peaks: std::cell::RefCell::new(audio::spectrum::SpectrumPeakHold::default()),
            gauge_needles: std::cell::RefCell::new([
                tuneux_commonx::gauge::NeedlePhys::default(),
                tuneux_commonx::gauge::NeedlePhys::default(),
            ]),
            keep_scroll_after_click: false,
            about_visible: false,
            shortcuts_visible: false,
            bookmark_popup: false,
            bookmark_sel: 0,
            plugins_visible: false,
            plugin_rows: Vec::new(),
            plugin_dir_text: String::new(),
            quit_requested: false,
            properties_visible: false,
            eq_visible: false,
            filter_visible: false,
            filter_sel: 0,
            filter_slot: None,
            eq_band_sel: 0,
            eq_plugin,
            eq_slot: eq_slot.unwrap_or(0),
            comp_visible: false,
            comp_param_sel: 0,
            comp_plugin,
            comp_slot: comp_slot.unwrap_or(0),
            pending_clear: false,
            pending_clear_at: None,
            pending_delete_playlist_at: None,
            pending_cue_offset: None,
            open_rollback: None,
        }
    }

    /// 当前是否处于文本输入态（搜索 / 命令 / 路径编辑 / 重命名弹窗）：
    /// 文本输入态下字母 `j`/`k` 不应作为长按导航重复键放行。
    pub fn is_text_input_active(&self) -> bool {
        self.search_mode
            || self.command_mode
            || self.file_picker_path_edit
            || self
                .menu_dialog
                .as_ref()
                .is_some_and(|d| d.kind == self::menu_dialog::MenuDialogKind::RenamePlaylist)
    }

    /// 把当前播放列表与当前曲目写回持久化状态（退出/定时调用）。
    pub fn save_playlist_to_state(&mut self) {
        self.playlist_state.items = self.playlist.items().to_vec();
        self.playlist_state.current = self.current_path.clone();
        // 当前曲的 CUE 分轨号：恢复时定位上次播放的分轨。
        self.playlist_state.current_cue = self
            .playlist
            .current_index()
            .and_then(|i| self.playlist.items().get(i))
            .and_then(|it| it.cue.as_ref())
            .map(|c| c.index);
        let active = self
            .playlist_state
            .active
            .min(self.playlist_state.lists.len().saturating_sub(1));
        let name = self
            .playlist_state
            .lists
            .get(active)
            .map(|list| list.name.clone())
            .unwrap_or_else(|| "默认".to_string());
        let saved = tuneux_mediax::SavedList {
            name,
            items: self.playlist.items().to_vec(),
            current: self.current_path.clone(),
            current_cue: self.playlist_state.current_cue,
            shuffle: self.playlist.is_shuffle(),
            shuffle_mode: self.playlist.shuffle_mode().as_str().to_string(),
            scoped_random: String::new(),
            source_dirs: self.playlist_sources.clone(),
        };
        if let Some(slot) = self.playlist_state.lists.get_mut(active) {
            *slot = saved;
        } else {
            self.playlist_state.lists.push(saved);
        }
        self.playlist_state.active = active;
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

    fn action_cycle_cover(&mut self, config: &mut Config) {
        self.toggle_cover_panel(config);
    }

    fn action_cycle_medium(&mut self, config: &mut Config) {
        // m：循环播放介质风格（无 → 4 磁带 → 4 黑胶 → 无），只改声音，
        // 用 corex 的 ALL 单一真源，新增介质无需改此处。
        let all = audio::PlaybackMedium::ALL;
        let idx = all
            .iter()
            .position(|&m| m == self.playback_medium)
            .unwrap_or(0);
        self.apply_medium(all[(idx + 1) % all.len()], config);
    }

    fn action_cycle_repeat(&mut self, config: &mut Config) {
        config.repeat = config.repeat.next();
        self.refresh_preload(config);
    }

    fn action_cycle_visual(&mut self, config: &mut Config) {
        self.toggle_spectrum_panel(config);
    }

    fn action_toggle_browser(&mut self, config: &mut Config) {
        self.toggle_browser_panel(config);
    }

    fn action_toggle_group_view(&mut self, config: &mut Config) {
        self.playlist.toggle_view();
        config.playlist_view = self.playlist.view();
    }

    fn action_toggle_lyrics(&mut self, config: &mut Config) {
        self.toggle_lyrics_panel(config);
    }

    fn action_toggle_shuffle(&mut self, config: &mut Config) {
        let mode = self.playlist.shuffle_mode().next();
        self.playlist.set_shuffle_mode(mode);
        config.shuffle = mode.is_on();
        config.shuffle_mode = mode.as_str().to_string();
        let name = match mode {
            tuneux_mediax::ShuffleMode::Off => "shuffle.off",
            tuneux_mediax::ShuffleMode::Tracks => "shuffle.tracks",
            tuneux_mediax::ShuffleMode::TrueRandom => "shuffle.true_random",
            tuneux_mediax::ShuffleMode::Albums => "shuffle.albums",
        };
        let msg = self.i18n.t(name).into_owned();
        self.flash_message(&msg);
        self.refresh_preload(config);
    }

    /// 执行一个自定义动作，返回 true 表示按键已被消费。
    ///
    /// 未知动作名返回 false，调用方据此回退到硬编码默认键。
    pub(crate) fn execute_action(&mut self, action: &str, config: &mut Config) -> bool {
        match action {
            // toggle_play：与硬编码空格键分支等价
            "toggle_play" => {
                self.toggle_play();
                true
            }
            // next / prev：复用既有切曲函数（与硬编码 n / p 同路径）
            "next" => {
                self.advance_to_next_track(config);
                true
            }
            "prev" => {
                self.advance_to_prev_track(config);
                true
            }
            // volume_up / volume_down：与硬编码 + / - 分支等价
            "volume_up" => {
                self.volume_up();
                true
            }
            "volume_down" => {
                self.volume_down();
                true
            }
            "cycle_repeat" => {
                self.action_cycle_repeat(config);
                true
            }
            "toggle_shuffle" => {
                self.action_toggle_shuffle(config);
                true
            }
            "cycle_medium" => {
                self.action_cycle_medium(config);
                true
            }
            "cycle_visual" => {
                self.action_cycle_visual(config);
                true
            }
            "toggle_group_view" => {
                self.action_toggle_group_view(config);
                true
            }
            "toggle_lyrics" => {
                self.action_toggle_lyrics(config);
                true
            }
            "cycle_cover" => {
                self.action_cycle_cover(config);
                true
            }
            "toggle_browser" => {
                self.action_toggle_browser(config);
                true
            }
            // 未知动作名：忽略，回退默认键
            _ => false,
        }
    }

    /// 处理一个按键事件；返回 false 表示请求退出。
    ///
    /// 基础层键位与 tuneux 一致；面板开合（b/c/v/l）、搜索（/）、
    /// 关于（?）、清空二次确认（x x）承 tuneux。扩展层为菜单栏与命令模式。
    pub fn handle_key(&mut self, key: KeyEvent, config: &mut Config) -> bool {
        // Ctrl+C 退出（最优先；退出与 M3U 保留组合键均先于弹窗和自定义映射）。
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return false;
        }
        if key.code == KeyCode::Char('s') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.save_playlist_m3u();
            return true;
        }
        if key.code == KeyCode::Char('o') && key.modifiers.contains(KeyModifiers::CONTROL) {
            let path = self.browser.cwd().join("playlist.m3u");
            self.load_playlist_m3u(&path, config);
            return true;
        }
        // Ctrl+Y：检查并移除失效路径（Y = 移除；与基础版同键，菜单项另在「文件」）。
        if key.code == KeyCode::Char('y') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.remove_missing_paths(config);
            return true;
        }
        if self.file_picker.is_some() {
            return self.handle_file_picker_key(key, config);
        }
        if self.menu_dialog.is_some() {
            return self.handle_menu_dialog_key(key, config);
        }

        // —— 关于弹窗（最优先：任意键关闭并吃掉，避免误触发其它操作）——
        if self.about_visible {
            self.about_visible = false;
            return true;
        }
        if self.properties_visible {
            self.properties_visible = false;
            return true;
        }
        // 快捷键一览：同款任意键关闭（内容为菜单表生成的只读清单）。
        if self.shortcuts_visible {
            self.shortcuts_visible = false;
            return true;
        }

        // —— 书签列表弹窗（↑/↓ 选中、Enter 跳转、d 删除、Esc 关闭）——
        if self.bookmark_popup {
            let count = self.playlist_state.bookmarks.items.len();
            match key.code {
                KeyCode::Esc => self.bookmark_popup = false,
                KeyCode::Up | KeyCode::Char('k') => {
                    self.bookmark_sel = self.bookmark_sel.saturating_sub(1);
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if self.bookmark_sel + 1 < count {
                        self.bookmark_sel += 1;
                    }
                }
                KeyCode::Enter => {
                    self.bookmark_popup = false;
                    if count > 0 {
                        let sel = self.bookmark_sel.min(count - 1);
                        self.jump_bookmark(sel, config);
                    }
                }
                KeyCode::Char('d') if count > 0 => {
                    let sel = self.bookmark_sel.min(count - 1);
                    self.remove_bookmark(sel);
                    // 删除后选中项保持合法（删尾项时回退一格）。
                    let n = self.playlist_state.bookmarks.items.len();
                    if self.bookmark_sel >= n {
                        self.bookmark_sel = n.saturating_sub(1);
                    }
                }
                _ => {}
            }
            return true;
        }

        // —— 插件管理页（只读列表；u 重载已装插件、Esc 关闭）——
        if self.plugins_visible {
            match key.code {
                KeyCode::Esc => self.plugins_visible = false,
                KeyCode::Char('u') => self.reload_loaded_plugins(),
                _ => {}
            }
            return true;
        }

        // —— 语言选择器（↑/↓ 选语言、Enter 确认立即生效、Esc 取消）——
        if self.lang_picker {
            let count = self.lang_list.len();
            match key.code {
                KeyCode::Up | KeyCode::Char('k') => {
                    self.lang_picker_sel = self.lang_picker_sel.saturating_sub(1);
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if self.lang_picker_sel + 1 < count {
                        self.lang_picker_sel += 1;
                    }
                }
                KeyCode::Enter => {
                    let picked = self.lang_list.get(self.lang_picker_sel).cloned();
                    if let Some((lang, name)) = picked {
                        config.lang = lang;
                        config::save(config);
                        // 就地重建 i18n：界面文案每帧经 t() 现查，换表即全局
                        // 生效、无需重启（已弹出的旧提示保持旧语言至下次刷新）。
                        self.i18n = crate::config::build_i18n(&config.lang);
                        let msg = self.i18n.t("msg.lang_switched").replace("{}", &name);
                        self.flash_message(&msg);
                    }
                    self.lang_picker = false;
                }
                KeyCode::Esc => {
                    self.lang_picker = false;
                }
                _ => {}
            }
            return true;
        }

        // —— 皮肤选择器（↑/↓ 即时预览、Enter 确认并持久化、Esc 取消恢复）——
        if self.skin_picker {
            let count = self.skins.len() + 1; // +1 = 内置藏青
            match key.code {
                KeyCode::Up | KeyCode::Char('k') => {
                    self.skin_picker_sel = self.skin_picker_sel.saturating_sub(1);
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if self.skin_picker_sel + 1 < count {
                        self.skin_picker_sel += 1;
                    }
                }
                KeyCode::Enter => {
                    self.skin_sel = self.skin_picker_sel;
                    config.skin = skin_name_by_index(&self.skins, self.skin_sel);
                    config::save(config);
                    self.skin_prev = None;
                    self.skin_picker = false;
                }
                KeyCode::Esc => {
                    self.skin = self.skin_prev.take();
                    self.skin_picker = false;
                }
                _ => {}
            }
            // 即时预览：弹窗仍开时，高亮项即为生效调色板。
            if self.skin_picker {
                self.skin =
                    skin_by_index(&self.skins, self.skin_picker_sel).map(|skin| skin.palette);
            }
            return true;
        }

        // —— 均衡器面板（↑/↓ 调增益、←/→ 切段、e 旁路、Esc 关闭）——
        if self.filter_visible {
            return self.handle_filter_key(key);
        }
        if self.eq_visible {
            return self.handle_eq_key(key);
        }

        // —— 压缩器面板（↑/↓ 调参数、←/→ 切参数、e 旁路、Esc 关闭）——
        if self.comp_visible {
            return self.handle_comp_key(key);
        }

        // 清空确认：5 秒过期（与提示同寿命），或按非 x 键取消。
        if self.pending_clear {
            let expired = self
                .pending_clear_at
                .is_some_and(|t| t.elapsed() >= Duration::from_secs(5));
            if expired || !matches!(key.code, KeyCode::Char('x')) {
                self.pending_clear = false;
                self.pending_clear_at = None;
            }
        }

        // —— 搜索模式（吃掉所有按键，按目标面板分派）——
        if self.search_mode {
            return self.handle_search_key(key, config);
        }

        // —— 命令模式（吃掉所有按键，输入命令）——
        if self.command_mode {
            return self.handle_command_key(key, config);
        }

        // —— 菜单栏激活态：方向键/Enter/Esc 导航，吃掉所有按键 ——
        if self.menu_active {
            return self.handle_menu_key(key, config);
        }

        // —— 封面浏览模式：方向键/Enter/n/p 导航，其余键（含 c 切换）走全局 ——
        if self.left_panel == LeftPanel::CoverBrowser && self.handle_cover_browser_key(key, config)
        {
            return true;
        }

        // —— 自定义键映射层（配置驱动，优先于下方硬编码默认键与数字菜单）——
        // KeyEvent → 键描述 → 反查 keymap：命中且为已知动作则执行并返回；
        // 未命中或动作未知则回退到下方默认键逻辑。
        // 置于数字菜单唤起之前：用户把数字键映射为动作时，配置必须生效
        //（修复：此前数字 1-8 被菜单拦截先于本层，数字键映射永不生效且无警告）。
        if let Some(action) = keycode_to_action(&key, &config.keymap) {
            // 先复制出动作名，断开对 config 的不可变借用，便于下方可变借用
            let action = action.to_string();
            if self.execute_action(&action, config) {
                return true;
            }
            // 未知动作名：忽略该映射，继续走默认键
        }

        // —— 菜单唤起：数字 1-8 直接打开对应栏下拉 ——
        // （菜单唤起只有数字键一条路径：F 键不做任何功能的绑定）
        // 与其他字符键同规则：带 CTRL/ALT 修饰不响应（Alt+数字在部分终端
        // 是 ESC 序列；Ctrl+数字不应触发界面动作）。
        if let KeyCode::Char(c) = key.code {
            if c.is_ascii_digit()
                && c != '0'
                && !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            {
                let idx = (c as u8 - b'1') as usize;
                if idx < menus().len() {
                    self.menu_active = true;
                    self.menu_top = idx;
                    self.menu_dropdown = true;
                    self.menu_item = 0;
                    self.menu_sub = None;
                    return true;
                }
            }
        }

        // 其余字符键要求无 CTRL/ALT 修饰：避免 Ctrl+Q / Alt+N 等误触
        //（显式配置的映射已在上方反查层放行）。
        if matches!(key.code, KeyCode::Char(_))
            && key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return true;
        }

        // —— 全局键（不受焦点影响）——
        match key.code {
            KeyCode::Char('q') | KeyCode::Char('Q') => return false,
            KeyCode::Tab => {
                // Tab 在已开启的可导航面板间切换：浏览器仅在左侧面板为
                // Browser 时可聚焦；歌词/频谱/封面为展示面板不可聚焦。
                self.focus = match self.focus {
                    playlist::Panel::Browser => playlist::Panel::Playlist,
                    playlist::Panel::Playlist => {
                        if self.left_panel == LeftPanel::Browser {
                            playlist::Panel::Browser
                        } else {
                            playlist::Panel::Playlist
                        }
                    }
                };
                return true;
            }
            KeyCode::Char('r') => {
                self.action_cycle_repeat(config);
                return true;
            }
            KeyCode::Char('s') => {
                self.action_toggle_shuffle(config);
                return true;
            }
            KeyCode::Char('n') => {
                self.advance_to_next_track(config);
                return true;
            }
            KeyCode::Char('p') => {
                self.advance_to_prev_track(config);
                return true;
            }
            KeyCode::Char(' ') => {
                self.toggle_play();
                return true;
            }
            // ←/→：快退/快进 5 秒（全局）
            KeyCode::Left => {
                self.seek_by(-5.0);
                return true;
            }
            KeyCode::Right => {
                self.seek_by(5.0);
                return true;
            }
            // +/-：音量增减（全局）
            KeyCode::Char('+') | KeyCode::Char('=') => {
                self.volume_up();
                return true;
            }
            // 歌词偏移：`[` 提前、`]` 延后（每次 0.5 秒）。
            KeyCode::Char('[') => {
                config.lyrics_offset -= 0.5;
                self.flash_message(&format!(
                    "{} {:.1}s",
                    self.i18n.t("msg.lyrics_offset"),
                    config.lyrics_offset
                ));
                return true;
            }
            KeyCode::Char(']') => {
                config.lyrics_offset += 0.5;
                self.flash_message(&format!(
                    "{} {:.1}s",
                    self.i18n.t("msg.lyrics_offset"),
                    config.lyrics_offset
                ));
                return true;
            }
            KeyCode::Char('-') => {
                self.volume_down();
                return true;
            }
            KeyCode::Char('a') if self.left_panel == LeftPanel::Browser => {
                self.add_current_browser_to_playlist(config);
                return true;
            }
            KeyCode::Char('b') => {
                self.action_toggle_browser(config);
                return true;
            }
            KeyCode::Char('v') => {
                self.action_cycle_visual(config);
                return true;
            }
            KeyCode::Char('l') => {
                self.action_toggle_lyrics(config);
                return true;
            }
            KeyCode::Char('m') => {
                self.action_cycle_medium(config);
                return true;
            }
            KeyCode::Char('x') => {
                // x：清空播放列表（两次确认，防误触）。
                self.request_clear_playlist();
                return true;
            }
            KeyCode::Char('d') => {
                self.remove_selected_track(config);
                return true;
            }
            KeyCode::Char('g') => {
                self.action_toggle_group_view(config);
                return true;
            }
            KeyCode::Char('c') => {
                self.action_cycle_cover(config);
                return true;
            }
            KeyCode::Char('?') => {
                self.about_visible = !self.about_visible;
                return true;
            }
            KeyCode::Char('i') => {
                // 当前曲目属性弹窗（i 主键；Alt+Enter 为辅助别名，三平台考量同基础版）
                self.properties_visible = !self.properties_visible;
                return true;
            }
            KeyCode::Enter if key.modifiers.contains(KeyModifiers::ALT) => {
                self.properties_visible = !self.properties_visible;
                return true;
            }
            // —— fx 扩展层：命令模式与效果器面板（只加法，不占基础层）——
            KeyCode::Char(':') => {
                self.command_mode = true;
                self.command_query.clear();
                return true;
            }
            // e：均衡器面板（双重身份——面板未开时全局 e 开面板；面板已开时
            // e 归面板模态键（切换启用），见 handle_eq_key；关面板用 Esc）。
            KeyCode::Char('e') => {
                self.eq_visible = !self.eq_visible;
                return true;
            }
            // f：滤波器面板（菜单标注的全局绑定，与 e 同规则）。
            KeyCode::Char('f') => {
                self.filter_visible = !self.filter_visible;
                return true;
            }
            _ => {}
        }

        // —— 焦点相关键 ——
        match self.focus {
            playlist::Panel::Browser => match key.code {
                KeyCode::Up | KeyCode::Char('k') => self.browser.move_up(),
                KeyCode::Down | KeyCode::Char('j') => self.browser.move_down(),
                KeyCode::Home => self.browser.move_to_top(),
                KeyCode::End => self.browser.move_to_bottom(),
                // 浏览器不可见时（封面浏览态）`/` 不响应——搜索框画在
                // 浏览器面板内，进去只会是看不见的搜索。
                KeyCode::Char('/') if self.left_panel == LeftPanel::Browser => {
                    self.search_mode = true;
                    self.search_target = SearchTarget::Browser;
                    self.search_query.clear();
                    // 进入搜索态后异步收集目录树（大目录按 `/` 不卡 UI），
                    // 收集期间维持一级列表，结果到达后关键字立即生效。
                    self.browser.begin_search();
                    self.search_async();
                }
                KeyCode::Enter => self.handle_browser_enter(config),
                KeyCode::Backspace => {
                    // 异步返回上级目录。
                    if let Some(parent) = self.browser.cwd().parent() {
                        let parent = parent.to_path_buf();
                        self.navigate_async(&parent);
                    }
                }
                _ => {}
            },
            playlist::Panel::Playlist => match key.code {
                KeyCode::Up | KeyCode::Char('k') => self.playlist.move_selection_up(),
                KeyCode::Down | KeyCode::Char('j') => self.playlist.move_selection_down(),
                KeyCode::Home => self.playlist.move_selection_to_top(),
                KeyCode::End => self.playlist.move_selection_to_bottom(),
                // 封面浏览态工作区无播放列表，`/` 不响应（同浏览器臂守卫）。
                KeyCode::Char('/') if self.left_panel != LeftPanel::CoverBrowser => {
                    self.search_mode = true;
                    self.search_target = SearchTarget::Playlist;
                    self.search_query.clear();
                    self.jump_selected_to_filter_first();
                }
                // 返回浏览器——仅浏览器可见时（与 Tab / 基础版同款守卫）：
                // 左面板隐藏/封面时不响应，避免焦点落进不可见面板。
                KeyCode::Backspace if self.left_panel == LeftPanel::Browser => {
                    self.focus = playlist::Panel::Browser;
                }
                KeyCode::Enter => match self.playlist.selected().cloned() {
                    // 选中专辑组头：折叠/展开该专辑（ByAlbum 视图）。
                    Some(playlist::Selection::Album(album)) => {
                        self.playlist.toggle_album(&album);
                    }
                    Some(playlist::Selection::Track(sel)) => {
                        self.playlist.jump_to(sel);
                        self.play_manually_and_update_current(sel, config);
                    }
                    None => {
                        // 无选中但列表非空：播第一首（与基础版同口径——
                        // 无选中按 Enter 的用户意图就是开始播，不留死键）。
                        if !self.playlist.is_empty() {
                            self.playlist.jump_to(0);
                            self.play_manually_and_update_current(0, config);
                        }
                    }
                },
                _ => {}
            },
        }
        true
    }

    /// 搜索模式按键分派（吃字符、上下导航、Esc 退出、Enter 确认）。
    fn handle_search_key(&mut self, key: KeyEvent, config: &mut Config) -> bool {
        match key.code {
            KeyCode::Esc => {
                self.search_mode = false;
                self.search_query.clear();
                // 退出浏览器搜索时恢复一级条目。
                if self.search_target == SearchTarget::Browser {
                    self.browser.end_search();
                }
            }
            KeyCode::Backspace => {
                self.search_query.pop();
                self.apply_search_query();
            }
            // 搜索态导航只用 ↑/↓：j/k 让位给输入（否则含 j/k 的歌名——
            // 周杰伦、JJ、K 开头英文歌——永远敲不出来）。
            KeyCode::Up => self.search_nav(-1),
            KeyCode::Down => self.search_nav(1),
            KeyCode::Char(c) => {
                self.search_query.push(c);
                self.apply_search_query();
            }
            KeyCode::Enter => match self.search_target {
                SearchTarget::Playlist => {
                    if let Some(sel) = self.playlist.selected_track() {
                        if self.filter_playlist().contains(&sel) {
                            self.playlist.jump_to(sel);
                            self.play_manually_and_update_current(sel, config);
                        }
                    }
                }
                SearchTarget::Browser => {
                    self.handle_browser_enter(config);
                }
            },
            _ => {}
        }
        true
    }

    /// 短暂提示（走 last_error 通道，5 秒后自动清除）。
    pub(crate) fn flash_message(&mut self, msg: &str) {
        self.last_error = Some(msg.to_string());
        self.last_error_at = Some(Instant::now());
    }

    /// b：Hidden ↔ Browser（互斥：开浏览器会关掉封面）。
    fn toggle_browser_panel(&mut self, config: &mut Config) {
        if self.left_panel == LeftPanel::Browser {
            self.left_panel = LeftPanel::Hidden;
            self.focus = playlist::Panel::Playlist;
        } else {
            self.left_panel = LeftPanel::Browser;
            self.focus = playlist::Panel::Browser;
        }
        config.left_panel = self.left_panel;
    }

    /// c：Hidden → Cover → CoverBrowser → Hidden（互斥：开封面会关掉浏览器）。
    /// 封面/封面浏览不可聚焦（焦点始终在播放列表）。
    fn toggle_cover_panel(&mut self, config: &mut Config) {
        self.left_panel = match self.left_panel {
            LeftPanel::Cover => LeftPanel::CoverBrowser,
            LeftPanel::CoverBrowser => LeftPanel::Hidden,
            // Hidden 或 Browser → Cover
            _ => LeftPanel::Cover,
        };
        if self.left_panel != LeftPanel::Hidden {
            self.focus = playlist::Panel::Playlist;
        }
        config.left_panel = self.left_panel;
    }

    /// 封面浏览模式按键：方向键 / j k 在网格内移动、Enter 播放、
    /// PageUp/PageDown 按行翻页；其余键（含 c 切换、n/p 切曲、h/l、g 等）
    /// 返回 false 走全局。
    ///
    /// 左右**方向键**在网格内移动光标——封面墙是二维网格，没有左右键
    /// 就只能逐行上下、无法选中同一行里的其他专辑（封面只有 3 行高时
    /// 每行仅一两张，问题不明显；放大到 30 列后每行 3 张，必须能左右）。
    /// 代价是封面浏览态下 ←/→ 不再是 seek；`h` / `l` 不占用（`l` 是歌词）。
    fn handle_cover_browser_key(&mut self, key: KeyEvent, config: &mut Config) -> bool {
        let albums = self.cover_browser_albums();
        let count = albums.len();
        if count == 0 {
            // 空列表无可导航：不吞键，让 c 仍能关闭封面面板。
            return false;
        }
        // 网格导航口径统一在 tuneux_mediax::CoverGrid（三产品共用）：
        // 左右**方向键**在本行内移动（`h`/`l` 不占用，`l` 是歌词开关）、
        // 上下按行；翻页按行；scroll 是起始行而不是起始格。
        let grid = tuneux_mediax::CoverGrid::new(
            self.cover_browser_cols,
            self.cover_browser_visible,
            count,
        );
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.cover_browser_sel = grid.up(self.cover_browser_sel)
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.cover_browser_sel = grid.down(self.cover_browser_sel);
            }
            KeyCode::Left => self.cover_browser_sel = grid.left(self.cover_browser_sel),
            KeyCode::Right => self.cover_browser_sel = grid.right(self.cover_browser_sel),
            KeyCode::Enter => {
                if let Some((_, path)) = albums.get(self.cover_browser_sel) {
                    let path = path.clone();
                    if let Some(idx) = self.playlist.items().iter().position(|it| it.path == path) {
                        self.playlist.jump_to(idx);
                        self.play_manually_and_update_current(idx, config);
                    }
                }
            }
            KeyCode::PageDown => {
                let (scroll, sel) = grid.page_down(self.cover_browser_scroll);
                self.cover_browser_scroll = scroll;
                self.cover_browser_sel = sel;
            }
            KeyCode::PageUp => {
                let (scroll, sel) = grid.page_up(self.cover_browser_scroll);
                self.cover_browser_scroll = scroll;
                self.cover_browser_sel = sel;
            }
            _ => return false,
        }
        // 选中项滚入可视窗（按行）。
        self.cover_browser_scroll =
            grid.scroll_into_view(self.cover_browser_sel, self.cover_browser_scroll);
        true
    }

    /// l：切换歌词（显示/隐藏），可与频谱共存。
    fn toggle_lyrics_panel(&mut self, config: &mut Config) {
        self.lyrics_mode = self.lyrics_mode.next();
        config.lyrics_mode = self.lyrics_mode;
    }

    /// v：循环频谱模式（关 → 半屏 → 全屏 → 示波器 → 插件面板 → 指针表 → 关）。
    fn toggle_spectrum_panel(&mut self, config: &mut Config) {
        self.spectrum_mode = self.spectrum_mode.next();
        config.spectrum_mode = self.spectrum_mode;
    }

    /// 命令模式按键分派（吃字符、Backspace 删、Esc 取消、Enter 执行）。
    fn handle_command_key(&mut self, key: KeyEvent, config: &mut Config) -> bool {
        match key.code {
            KeyCode::Esc => {
                self.command_mode = false;
                self.command_query.clear();
            }
            KeyCode::Backspace => {
                self.command_query.pop();
            }
            KeyCode::Char(c) => {
                self.command_query.push(c);
            }
            KeyCode::Enter => {
                let cmd = std::mem::take(&mut self.command_query);
                self.command_mode = false;
                self.execute_command(&cmd, config);
            }
            _ => {}
        }
        true
    }

    /// 执行一条命令（首版内置少量命令，框架供后续插件注册扩展）。
    ///
    /// 支持：`quit` 退出；`volume <0-100>` 设音量；
    /// `repeat <off|list|single>` 循环模式；`save-m3u`/`load-m3u [path]` 保存/载入
    /// m3u 播放列表；`help` 打开关于/帮助。
    /// 未知命令走 last_error 提示。
    fn execute_command(&mut self, raw: &str, config: &mut Config) {
        let line = raw.trim();
        if line.is_empty() {
            return;
        }
        let mut parts = line.split_whitespace();
        let cmd = parts.next().unwrap_or("").to_lowercase();
        match cmd.as_str() {
            "quit" | "q" | "exit" => {
                // 命令与菜单共用退出标志，主循环在事件处理后统一收尾。
                self.quit_requested = true;
            }
            "volume" | "vol" => {
                // is_finite 校验："nan"/"inf" 能 parse 成功但 clamp 对 NaN 失效，
                // 会把音量归零并每帧落盘。
                if let Some(v) = parts
                    .next()
                    .and_then(|s| s.parse::<f32>().ok())
                    .filter(|v| v.is_finite())
                {
                    let v = v.clamp(0.0, 100.0) / 100.0;
                    if let Some(engine) = &self.engine {
                        engine.send(audio::AudioCmd::SetVolume(v));
                    }
                    let msg = self
                        .i18n
                        .t("msg.vol_set")
                        .replace("{}", &format!("{}", (v * 100.0).round() as u32));
                    self.flash_message(&msg);
                } else {
                    let m = self.i18n.t("msg.usage_vol").into_owned();
                    self.flash_message(&m);
                }
            }
            "repeat" => match parts.next().map(|s| s.to_lowercase()).as_deref() {
                Some("off") => {
                    config.repeat = crate::config::RepeatMode::Off;
                    self.refresh_preload(config);
                    let m = self.i18n.t("msg.repeat_off").into_owned();
                    self.flash_message(&m);
                }
                Some("list") | Some("all") => {
                    config.repeat = crate::config::RepeatMode::List;
                    self.refresh_preload(config);
                    let m = self.i18n.t("msg.repeat_list").into_owned();
                    self.flash_message(&m);
                }
                Some("single") | Some("one") => {
                    config.repeat = crate::config::RepeatMode::Single;
                    self.refresh_preload(config);
                    let m = self.i18n.t("msg.repeat_single").into_owned();
                    self.flash_message(&m);
                }
                _ => {
                    let msg = self.i18n.t("msg.usage_repeat").into_owned();
                    self.flash_message(&msg)
                }
            },
            "save-m3u" | "m3u-save" => {
                self.save_playlist_m3u();
            }
            "load-m3u" | "m3u-load" => {
                // 可选路径参数；缺省用浏览器当前目录下的 playlist.m3u。
                let path = match parts.next() {
                    Some(p) => PathBuf::from(p),
                    None => self.browser.cwd().join("playlist.m3u"),
                };
                self.load_playlist_m3u(&path, config);
            }
            "bookmark" | "bm" => self.add_bookmark(),
            "bookmarks" | "bm-list" => self.list_bookmarks(),
            "bookmark-jump" | "bm-jump" => {
                if let Some(n) = parts.next().and_then(|s| s.parse::<usize>().ok()) {
                    self.jump_bookmark(n, config);
                } else {
                    let m = self.i18n.t("msg.usage_bm_jump").into_owned();
                    self.flash_message(&m);
                }
            }
            "bookmark-del" | "bm-del" => {
                if let Some(n) = parts.next().and_then(|s| s.parse::<usize>().ok()) {
                    self.remove_bookmark(n);
                } else {
                    let msg = self.i18n.t("msg.usage_bm_del").into_owned();
                    self.flash_message(&msg);
                }
            }
            "help" | "about" => {
                self.about_visible = true;
            }
            _ => self.flash_message(&self.i18n.t("msg.unknown_cmd").replace("{}", &cmd)),
        }
    }

    /// 落地介质选择（菜单 SetMedium 与 m 键循环共用）：
    /// 设置字段、引擎下发、配置持久化（介质只改声音，不占界面）。
    fn apply_medium(&mut self, medium: audio::PlaybackMedium, config: &mut Config) {
        self.playback_medium = medium;
        if let Some(engine) = &self.engine {
            engine.set_medium(medium);
        }
        config.playback_medium = medium.as_str().to_string();
        // 界面不再显示介质，切换后提示当前档位（声音变化本身不易一眼看出）。
        let m = format!(
            "{}：{}",
            self.i18n.t("msg.medium"),
            self.i18n.t(menu::medium_menu_label(medium))
        );
        self.flash_message(&m);
    }

    /// 菜单栏激活态按键分派：←/→ 切菜单或进出子菜单、↑/↓ 选项、Enter 执行
    /// 或展开子菜单、Esc 逐级收起（子菜单 → 下拉 → 菜单栏）。
    /// 返回 false 表示请求退出（选中"文件→退出"）。
    fn handle_menu_key(&mut self, key: KeyEvent, config: &mut Config) -> bool {
        let ms = menus();
        // 当前展开的子菜单项列表（父项下标 + 子项切片）。
        let submenu = self
            .menu_sub
            .and_then(|i| ms[self.menu_top].items.get(i))
            .and_then(|it| it.children.as_deref());
        match key.code {
            KeyCode::Esc => {
                if self.menu_sub.is_some() {
                    self.menu_sub = None; // 收起子菜单
                } else if self.menu_dropdown {
                    self.menu_dropdown = false; // 收起下拉，仍停在菜单栏
                } else {
                    self.menu_active = false; // 退出菜单栏
                }
            }
            // 数字 1-N 直接跳到对应栏并展开下拉（与菜单栏数字一一对应）；
            // 与主分派同规则：带 CTRL/ALT 修饰不响应。
            KeyCode::Char(c)
                if c.is_ascii_digit()
                    && c != '0'
                    && !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                let idx = (c as u8 - b'1') as usize;
                if idx < ms.len() {
                    self.menu_top = idx;
                    self.menu_dropdown = true;
                    self.menu_item = 0;
                    self.menu_sub = None;
                }
            }
            KeyCode::Left => {
                if self.menu_sub.is_some() {
                    self.menu_sub = None; // 子菜单展开时：← 先收回子菜单
                } else {
                    self.menu_top = (self.menu_top + ms.len() - 1) % ms.len();
                    if self.menu_dropdown {
                        self.menu_item = 0;
                    }
                }
            }
            KeyCode::Right => {
                if submenu.is_some() {
                    // 子菜单已展开：→ 不再切栏（子菜单内 ← 收回）。
                } else if self.menu_dropdown
                    && ms[self.menu_top]
                        .items
                        .get(self.menu_item)
                        .is_some_and(|it| it.children.is_some())
                {
                    // 当前项有子菜单：→ 展开。
                    self.menu_sub = Some(self.menu_item);
                    self.menu_sub_item = 0;
                } else {
                    self.menu_top = (self.menu_top + 1) % ms.len();
                    self.menu_sub = None;
                    if self.menu_dropdown {
                        self.menu_item = 0;
                    }
                }
            }
            KeyCode::Down => {
                if let Some(children) = submenu {
                    let n = children.len();
                    if n > 0 {
                        self.menu_sub_item = (self.menu_sub_item + 1) % n;
                    }
                } else if !self.menu_dropdown {
                    self.menu_dropdown = true;
                    self.menu_item = 0;
                } else {
                    let n = ms[self.menu_top].items.len();
                    if n > 0 {
                        self.menu_item = (self.menu_item + 1) % n;
                    }
                }
            }
            KeyCode::Up => {
                if let Some(children) = submenu {
                    let n = children.len();
                    if n > 0 {
                        self.menu_sub_item = (self.menu_sub_item + n - 1) % n;
                    }
                } else if self.menu_dropdown {
                    let n = ms[self.menu_top].items.len();
                    if n > 0 {
                        self.menu_item = (self.menu_item + n - 1) % n;
                    }
                }
            }
            KeyCode::Enter => {
                // 菜单栏激活但未展开下拉时，Enter 只展开不执行
                //（menu_item 初始为 0 且 ←→ 不复位——旧缺陷：激活后直接 Enter
                // 盲执行第 0 项，而文件菜单的末项是「退出」）。
                if !self.menu_dropdown {
                    self.menu_dropdown = true;
                    self.menu_item = 0;
                    return true;
                }
                // 子菜单已展开：Enter 执行子项。
                if let Some(children) = submenu {
                    let item = children.get(self.menu_sub_item).cloned();
                    self.menu_active = false;
                    self.menu_dropdown = false;
                    self.menu_sub = None;
                    match item {
                        Some(mi) if mi.enabled => self.execute_menu_action(mi.action, config),
                        Some(_) => {
                            let m = self.i18n.t("msg.feature_na").into_owned();
                            self.flash_message(&m)
                        }
                        None => {}
                    }
                    return true;
                }
                let item = ms[self.menu_top].items.get(self.menu_item).cloned();
                // 子菜单父项：Enter 展开（与 → 等价），不关闭菜单。
                if let Some(mi) = &item {
                    if mi.children.is_some() {
                        self.menu_sub = Some(self.menu_item);
                        self.menu_sub_item = 0;
                        return true;
                    }
                }
                self.menu_active = false;
                self.menu_dropdown = false;
                match item {
                    Some(mi) if mi.enabled => {
                        if matches!(mi.action, MenuAction::Quit) {
                            return false; // 文件→退出：请求退出
                        }
                        self.execute_menu_action(mi.action, config);
                    }
                    Some(_) => {
                        let m = self.i18n.t("msg.feature_na").into_owned();
                        self.flash_message(&m)
                    }
                    None => {}
                }
            }
            _ => {}
        }
        true
    }

    /// 执行菜单动作。match 无通配臂：新增动作变体时编译器强制在此落地分支，
    /// 保证"菜单表里的动作都有执行路径"（menu.rs 测试覆盖反向：执行器有的
    /// 动作菜单里都能点到）。「文件 › 退出」的键盘路径在 handle_menu_key 内
    /// 直接返回退出；鼠标路径经 quit_requested 标志（见 Quit 臂）。
    fn execute_menu_action(&mut self, action: MenuAction, config: &mut Config) {
        match action {
            // 子菜单父项不直接执行（键盘 Enter/→ 在 handle_menu_key 展开；
            // 鼠标点击父项同样只展开，见 mouse.rs）。
            MenuAction::Submenu => {}
            // 退出：键盘路径已被 handle_menu_key 拦截；此处服务鼠标路径。
            MenuAction::Quit => self.quit_requested = true,
            // —— 文件 ——
            MenuAction::AddFiles => {
                self.open_file_picker(tuneux_commonx::file_picker::FilePickerMode::Files, false)
            }
            MenuAction::AddFolder => {
                self.open_file_picker(tuneux_commonx::file_picker::FilePickerMode::Folder, false)
            }
            MenuAction::OpenFiles => {
                self.open_file_picker(tuneux_commonx::file_picker::FilePickerMode::Files, true)
            }
            MenuAction::OpenFolder => {
                self.open_file_picker(tuneux_commonx::file_picker::FilePickerMode::Folder, true)
            }
            MenuAction::RecentFiles => {
                self.open_menu_dialog(self::menu_dialog::MenuDialogKind::RecentFiles, "")
            }
            MenuAction::RecentFolders => {
                self.open_menu_dialog(self::menu_dialog::MenuDialogKind::RecentFolders, "")
            }
            MenuAction::RecentPlaylists => {
                self.open_menu_dialog(self::menu_dialog::MenuDialogKind::RecentPlaylists, "")
            }
            MenuAction::NewPlaylist => self.new_playlist(config),
            MenuAction::RenamePlaylist => {
                let name = self
                    .playlist_state
                    .lists
                    .get(self.playlist_state.active)
                    .map(|list| list.name.clone())
                    .unwrap_or_else(|| "默认".to_string());
                self.open_menu_dialog(self::menu_dialog::MenuDialogKind::RenamePlaylist, name);
            }
            MenuAction::DuplicatePlaylist => self.duplicate_playlist(),
            MenuAction::DeletePlaylist => self.delete_playlist(config),
            MenuAction::RescanPlaylist => self.rescan_playlist_sources(),
            MenuAction::RemoveMissing => self.remove_missing_paths(config),
            MenuAction::AddBrowserDir => {
                let dir = self.browser.cwd().to_path_buf();
                self.add_dir_async(dir, config);
            }
            MenuAction::AddBrowserSelection => self.add_current_browser_to_playlist(config),
            MenuAction::SavePlaylist => self.save_playlist_m3u(),
            MenuAction::LoadPlaylist => {
                let path = self.browser.cwd().join("playlist.m3u");
                self.load_playlist_m3u(&path, config);
            }
            // —— 编辑 ——
            MenuAction::RemoveSelected => self.remove_selected_track(config),
            MenuAction::ClearPlaylist => self.request_clear_playlist(),
            MenuAction::Search => self.open_search_for_focus(),
            MenuAction::Properties => self.properties_visible = true,
            // —— 播放 ——
            MenuAction::TogglePlay => self.toggle_play(),
            MenuAction::PrevTrack => self.advance_to_prev_track(config),
            MenuAction::NextTrack => self.advance_to_next_track(config),
            MenuAction::SeekBack => self.seek_by(-5.0),
            MenuAction::SeekForward => self.seek_by(5.0),
            // 播放顺序：写入定值 (repeat, shuffle) 组合（r/s 键循环不受影响）。
            MenuAction::SetPlayOrder(ord) => {
                let (repeat, shuffle) = ord.write_combo();
                config.repeat = repeat;
                self.playlist.set_shuffle_mode(shuffle);
                config.shuffle = shuffle.is_on();
                config.shuffle_mode = shuffle.as_str().to_string();
                self.refresh_preload(config);
                let m = format!(
                    "{}：{}",
                    self.i18n.t("menu.play_order"),
                    self.i18n.t(ord.label_key())
                );
                self.flash_message(&m);
            }
            MenuAction::VolumeUp => self.volume_up(),
            MenuAction::VolumeDown => self.volume_down(),
            MenuAction::BookmarkAdd => self.add_bookmark(),
            // 列表…与删除…都打开书签弹窗（弹窗内 Enter 跳转、d 删除）。
            MenuAction::BookmarkList | MenuAction::BookmarkDelete => {
                self.bookmark_sel = 0;
                self.bookmark_popup = true;
            }
            // —— 音效 ——
            // 介质：菜单显式选择（与 m 键循环同一落地函数）。
            MenuAction::SetMedium(m) => self.apply_medium(m, config),
            // 均衡器：切换面板（Esc 关闭）。插件加载失败时面板内提示。
            MenuAction::Equalizer => self.eq_visible = !self.eq_visible,
            MenuAction::Filter => self.filter_visible = !self.filter_visible,
            // 压缩器：切换面板（Esc 关闭）。
            MenuAction::Compressor => self.comp_visible = !self.comp_visible,
            // ReplayGain：响度归一开关（默认关），切换后立即下发引擎。
            MenuAction::ReplayGain => {
                config.replay_gain = !config.replay_gain;
                self.replay_gain = config.replay_gain;
                if let Some(e) = &self.engine {
                    e.set_replay_gain_enabled(config.replay_gain);
                }
                let state = if config.replay_gain {
                    self.i18n.t("msg.rg_on")
                } else {
                    self.i18n.t("msg.rg_off")
                };
                self.flash_message(&format!("{}：{state}", self.i18n.t("msg.rg_state")));
            }
            // 输出设备：corex 已自动跟随系统默认输出（无需手动），这里给出说明。
            MenuAction::OutputDevice => {
                let m = self.i18n.t("msg.output_device_info").into_owned();
                self.flash_message(&m);
            }
            // —— 视图 ——
            MenuAction::ToggleBrowser => self.toggle_browser_panel(config),
            MenuAction::ToggleLyrics => self.toggle_lyrics_panel(config),
            MenuAction::ToggleCover => self.toggle_cover_panel(config),
            MenuAction::TogglePlaylistView => {
                self.playlist.toggle_view();
                config.playlist_view = self.playlist.view();
            }
            // 内置频谱：在插件面板档时切回内置半屏，其余沿用 v 键循环。
            MenuAction::SpectrumBuiltin => {
                if self.spectrum_mode == SpectrumMode::Plugin {
                    self.spectrum_mode = SpectrumMode::Half;
                    config.spectrum_mode = self.spectrum_mode;
                } else {
                    self.toggle_spectrum_panel(config);
                }
            }
            // 可视化插件面板：切到频谱 v 循环的「插件」态；无可视化插件时提示。
            MenuAction::SpectrumPlugin => {
                if self.visual_plugins.is_empty() {
                    let m = self.i18n.t("msg.no_visual_pick").into_owned();
                    self.flash_message(&m);
                } else {
                    self.spectrum_mode = SpectrumMode::Plugin;
                    config.spectrum_mode = self.spectrum_mode;
                }
            }
            // —— 工具 ——
            MenuAction::PluginManager => {
                self.refresh_plugin_rows();
                self.plugins_visible = true;
            }
            // 未实现功能的占位项（enabled=false 已在选中时拦截，此为保险）。
            MenuAction::TagEdit | MenuAction::Convert | MenuAction::CoverManage => {
                let m = self.i18n.t("msg.feature_na").into_owned();
                self.flash_message(&m)
            }
            MenuAction::CommandBar => {
                self.command_mode = true;
                self.command_query.clear();
            }
            // —— 设置 ——
            // 皮肤配色：打开选择器（↑/↓ 即时预览、Enter 确认并持久化、Esc 取消恢复）。
            MenuAction::SkinSelect => {
                self.skin_prev = self.skin;
                self.skin_picker_sel = self.skin_sel;
                self.skin_picker = true;
            }
            // 语言选择器：↑/↓ 选语言，Enter 确认写 config.lang 并就地重建语言表（立即生效），Esc 取消。
            MenuAction::LangSelect => {
                // 初始高亮 = 当前语言在列表中的位置。
                self.lang_picker_sel = self
                    .lang_list
                    .iter()
                    .position(|(id, _)| *id == config.lang)
                    .unwrap_or(0);
                self.lang_picker = true;
            }
            // 配置目录：TUI 不唤起系统文件管理器，显示路径供用户自取。
            MenuAction::ConfigDir => {
                let dir = config::config_path()
                    .parent()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                let m = self.i18n.t("msg.config_dir").replace("{}", &dir);
                self.flash_message(&m);
            }
            // —— 帮助 ——
            MenuAction::Shortcuts => self.shortcuts_visible = true,
            // 使用手册：随发行包分发，显示 exe 同目录手册路径（缺失时给提示）。
            MenuAction::Manual => {
                let found = std::env::current_exe()
                    .ok()
                    .and_then(|exe| exe.parent().map(|d| d.join("使用手册-tuneux-fx.txt")))
                    .filter(|p| p.is_file());
                match found {
                    Some(p) => {
                        let m = self
                            .i18n
                            .t("msg.manual_path")
                            .replace("{}", &p.display().to_string());
                        self.flash_message(&m);
                    }
                    None => {
                        let m = self.i18n.t("msg.manual_missing").into_owned();
                        self.flash_message(&m);
                    }
                }
            }
            MenuAction::About => {
                self.about_visible = true;
            }
        }
    }

    /// 菜单项勾选态（下拉行首 √）：开关/单选类按运行时状态计算，其余 None。
    /// 播放顺序的勾选优先级 shuffle > repeat（混合态勾随机侧）。
    pub(crate) fn menu_checked(&self, action: MenuAction, config: &Config) -> Option<bool> {
        match action {
            MenuAction::ToggleBrowser => Some(self.left_panel == LeftPanel::Browser),
            MenuAction::ToggleCover => Some(self.left_panel == LeftPanel::Cover),
            MenuAction::ToggleLyrics => Some(self.lyrics_mode == LyricsMode::Visible),
            MenuAction::TogglePlaylistView => {
                Some(self.playlist.view() == tuneux_mediax::PlaylistView::ByAlbum)
            }
            MenuAction::SetMedium(m) => Some(self.playback_medium == m),
            MenuAction::ReplayGain => Some(self.replay_gain),
            MenuAction::SetPlayOrder(ord) => Some(
                menu::PlayOrder::checked_for(config.repeat, self.playlist.shuffle_mode()) == ord,
            ),
            MenuAction::SpectrumBuiltin => Some(!matches!(
                self.spectrum_mode,
                SpectrumMode::Hidden | SpectrumMode::Plugin
            )),
            MenuAction::SpectrumPlugin => Some(self.spectrum_mode == SpectrumMode::Plugin),
            _ => None,
        }
    }

    /// 保存播放列表到浏览器当前目录的 playlist.m3u（菜单与 save-m3u 命令共用）。
    fn save_playlist_m3u(&mut self) {
        let path = self.browser.cwd().join("playlist.m3u");
        match self.save_m3u(&path) {
            Ok(n) => self.flash_message(&format!(
                "{} {}",
                self.i18n.t("msg.saved_m3u").replace("{}", &n.to_string()),
                path.display()
            )),
            Err(e) => self.flash_message(&format!("{}：{e}", self.i18n.t("msg.save_fail"))),
        }
    }

    /// 从 m3u 载入播放列表（菜单与 load-m3u 命令共用；相对路径按 m3u 所在目录解析）。
    fn load_playlist_m3u(&mut self, path: &std::path::Path, config: &mut Config) {
        match self.load_m3u(path, config) {
            Ok(n) => self.flash_message(&self.i18n.t("msg.loaded").replace("{}", &n.to_string())),
            Err(e) => self.flash_message(&format!("{}：{e}", self.i18n.t("msg.load_fail"))),
        }
    }

    /// 清空播放列表的二次确认流程（x 键与「编辑 › 清空播放列表」共用）。
    fn request_clear_playlist(&mut self) {
        if self.pending_clear {
            self.clear_playlist();
            self.pending_clear = false;
            self.pending_clear_at = None;
            let m = self.i18n.t("msg.cleared").into_owned();
            self.flash_message(&m);
        } else if !self.playlist.is_empty() {
            self.pending_clear = true;
            self.pending_clear_at = Some(Instant::now());
            let msg = self.i18n.t("msg.clear_confirm").into_owned();
            self.flash_message(&msg);
        }
    }

    /// 「编辑 › 搜索」：按当前焦点打开搜索（浏览器可见且聚焦时搜浏览器，
    /// 否则搜播放列表——与 / 键在两个焦点面板上的行为一致）。
    /// 封面浏览态工作区无浏览器也无播放列表：不进入不可见搜索。
    fn open_search_for_focus(&mut self) {
        if self.left_panel == LeftPanel::CoverBrowser {
            return;
        }
        self.search_mode = true;
        self.search_query.clear();
        if self.focus == playlist::Panel::Browser && self.left_panel == LeftPanel::Browser {
            self.search_target = SearchTarget::Browser;
            self.browser.begin_search();
            self.search_async();
        } else {
            self.search_target = SearchTarget::Playlist;
            self.jump_selected_to_filter_first();
        }
    }

    /// 刷新插件管理页的行缓存：扫描 plugins/ 目录的 .wasm，逐文件标注
    /// 类型（按命名约定）与加载状态（对运行时清单核对）。
    fn refresh_plugin_rows(&mut self) {
        let dir = config::plugins_dir();
        self.plugin_dir_text = dir.display().to_string();
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .map(|rd| {
                rd.flatten()
                    .filter_map(|e| {
                        let p = e.path();
                        let stem = p.file_stem()?.to_str()?.to_owned();
                        (p.extension()?.to_str()? == "wasm").then_some(stem)
                    })
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        self.plugin_rows = names
            .into_iter()
            .map(|stem| {
                let (kind_key, loaded) = if stem == "equalizer" {
                    ("msg.pm_kind_dsp", self.eq_plugin.is_some())
                } else if stem == "compressor" {
                    ("msg.pm_kind_dsp", self.comp_plugin.is_some())
                } else if stem.starts_with("皮肤-") {
                    let loaded = self.skins.iter().any(|s| s.stem == stem);
                    ("msg.pm_kind_skin", loaded)
                } else if stem.starts_with("可视化-") {
                    let loaded = self.visual_plugins.iter().any(|v| v.name == stem);
                    ("msg.pm_kind_visual", loaded)
                } else {
                    ("msg.pm_kind_unknown", false)
                };
                PluginRow {
                    name: stem,
                    kind_key,
                    loaded,
                }
            })
            .collect();
    }

    /// 插件管理页 u：重载已装插件（均衡器 / 压缩器 / 可视化重新走
    /// 装载验签流程）。皮肤不在其列——皮肤选择器按下标持有选中态，
    /// 热换清单会让选中错位，皮肤变更重启生效。
    fn reload_loaded_plugins(&mut self) {
        if let Some(e) = &self.engine {
            if self.eq_plugin.is_some() {
                e.free_eq_slot(self.eq_slot);
                self.eq_plugin = None;
            }
            if let Some((slot, plugin, caps)) = load_eq_plugin(e) {
                record_plugin_load(tuneux_pinx::EQ_ID, plugin.tristate, caps);
                self.eq_slot = slot;
                self.eq_plugin = Some(plugin);
            }
            if self.comp_plugin.is_some() {
                e.free_compressor_slot(self.comp_slot);
                self.comp_plugin = None;
            }
            if let Some((slot, plugin, caps)) = load_comp_plugin(e) {
                record_plugin_load(tuneux_pinx::COMP_ID, plugin.tristate, caps);
                self.comp_slot = slot;
                self.comp_plugin = Some(plugin);
            }
            self.visual_plugins = load_visual_plugins(e);
        }
        self.refresh_plugin_rows();
        let m = self.i18n.t("msg.pm_reloaded").into_owned();
        self.flash_message(&m);
    }

    /// 均衡器面板按键：↑/↓ 调当前段 ±1dB，←/→ 切段，e 旁路，r 恢复默认，
    /// u 卸载/加载（插入↔拔出），Esc 关闭；其它键忽略（不关闭面板，避免误触）。
    /// 未加载时只响应 Esc（关闭）与 u（加载），其余写参数键无效（避免写已释放槽位）。
    fn handle_eq_key(&mut self, key: KeyEvent) -> bool {
        if self.eq_plugin.is_none() && !matches!(key.code, KeyCode::Esc | KeyCode::Char('u')) {
            return true;
        }
        match key.code {
            KeyCode::Esc => self.eq_visible = false,
            KeyCode::Up => self.adjust_eq_band(1.0),
            KeyCode::Down => self.adjust_eq_band(-1.0),
            KeyCode::Left => self.eq_band_sel = self.eq_band_sel.saturating_sub(1),
            KeyCode::Right => self.eq_band_sel = (self.eq_band_sel + 1).min(audio::EQ_BANDS - 1),
            KeyCode::Char('e') => self.toggle_eq_enabled(),
            KeyCode::Char('r') => self.reset_eq(),
            KeyCode::Char('u') => self.toggle_eq_loaded(),
            _ => {}
        }
        true
    }

    /// 已记账的滤波器槽位参数：未记账先 alloc 记账，此后恒用
    /// 同一槽位；引擎缺失或槽位全占用返回 None（调用方不得据此吞键——
    /// Esc 必须仍能关面板）。渲染层（render.rs）同用此入口。
    pub(crate) fn filter_params(&mut self) -> Option<std::sync::Arc<audio::FilterParams>> {
        let engine = self.engine.as_ref()?;
        let slot = match self.filter_slot {
            Some(s) => s,
            None => {
                let (s, _) = engine.alloc_filter_slot()?;
                self.filter_slot = Some(s);
                s
            }
        };
        Some(engine.filter_slots()[slot as usize].clone())
    }

    /// 滤波器面板按键：↑/↓ 调值，←/→ 切参数，e 旁路，r 重置，Esc 关闭。
    fn handle_filter_key(&mut self, key: KeyEvent) -> bool {
        // Esc 先于槽位/引擎判定：面板必须能关（alloc 失败曾把
        // 含 Esc 在内的全部按键提前吞掉，面板关不掉）。
        if key.code == KeyCode::Esc {
            self.filter_visible = false;
            return true;
        }
        let Some(params) = self.filter_params() else {
            // 引擎缺失或槽位全占用：调节无效但不吞键（Esc 已处理）。
            return true;
        };
        match key.code {
            KeyCode::Up => {
                if self.filter_sel == 0 {
                    let step = params.cutoff_hz() * 0.05;
                    params.set_cutoff_hz(params.cutoff_hz() + step);
                } else {
                    params.set_resonance_q(params.resonance_q() + 0.1);
                }
            }
            KeyCode::Down => {
                if self.filter_sel == 0 {
                    let step = params.cutoff_hz() * 0.05;
                    params.set_cutoff_hz(params.cutoff_hz() - step);
                } else {
                    params.set_resonance_q(params.resonance_q() - 0.1);
                }
            }
            KeyCode::Left => self.filter_sel = 0,
            KeyCode::Right => self.filter_sel = 1,
            KeyCode::Char('e') => params.set_enabled(!params.enabled()),
            KeyCode::Char('r') => params.reset(),
            _ => {}
        }
        true
    }

    /// 均衡器恢复默认：10 段增益归零（直通）。
    fn reset_eq(&mut self) {
        if let Some(e) = &self.engine {
            for i in 0..audio::EQ_BANDS {
                e.set_eq_band(self.eq_slot, i as u32, 0.0);
            }
        }
    }

    /// 调整当前选中段增益（±1dB 步进，钳制 ±12），写入 corex 槽位。
    fn adjust_eq_band(&mut self, delta: f32) {
        if let Some(e) = &self.engine {
            let current = e.eq_slots()[self.eq_slot as usize].band(self.eq_band_sel);
            let new = (current + delta).clamp(audio::EQ_GAIN_MIN_DB, audio::EQ_GAIN_MAX_DB);
            e.set_eq_band(self.eq_slot, self.eq_band_sel as u32, new);
        }
    }

    /// 切换均衡器旁路（enabled 开关）。
    fn toggle_eq_enabled(&mut self) {
        if let Some(e) = &self.engine {
            let on = !e.eq_slots()[self.eq_slot as usize].enabled();
            e.set_eq_enabled(self.eq_slot, on);
        }
    }

    /// 卸载/加载均衡器插件（u 键，插入↔拔出）：已加载则释放槽位并丢弃实例
    /// （释放会把参数重置为默认）；未加载则重新分配槽位并 init(slot)。
    /// 面板保持打开，就地提示当前状态。
    fn toggle_eq_loaded(&mut self) {
        if self.eq_plugin.is_some() {
            if let Some(e) = &self.engine {
                e.free_eq_slot(self.eq_slot);
            }
            self.eq_plugin = None;
            return;
        }
        let Some((slot, plugin, caps)) = self.engine.as_ref().and_then(load_eq_plugin) else {
            return;
        };
        record_plugin_load(tuneux_pinx::EQ_ID, plugin.tristate, caps);
        self.eq_slot = slot;
        self.eq_plugin = Some(plugin);
    }

    /// 压缩器面板按键：↑/↓ 调当前参数、←/→ 切参数、e 旁路、r 恢复默认，
    /// u 卸载/加载（插入↔拔出）、Esc 关闭。
    /// 未加载时只响应 Esc（关闭）与 u（加载），其余写参数键无效（避免写已释放槽位）。
    fn handle_comp_key(&mut self, key: KeyEvent) -> bool {
        if self.comp_plugin.is_none() && !matches!(key.code, KeyCode::Esc | KeyCode::Char('u')) {
            return true;
        }
        match key.code {
            KeyCode::Esc => self.comp_visible = false,
            KeyCode::Up => self.adjust_comp_param(true),
            KeyCode::Down => self.adjust_comp_param(false),
            KeyCode::Left => self.comp_param_sel = self.comp_param_sel.saturating_sub(1),
            KeyCode::Right => self.comp_param_sel = (self.comp_param_sel + 1).min(4),
            KeyCode::Char('e') => self.toggle_comp_enabled(),
            KeyCode::Char('r') => self.reset_comp(),
            KeyCode::Char('u') => self.toggle_comp_loaded(),
            _ => {}
        }
        true
    }

    /// 压缩器恢复默认：阈值 -20dB、压缩比 4:1、启动 10ms、释放 100ms、补偿 0。
    fn reset_comp(&mut self) {
        if let Some(e) = &self.engine {
            let p = e.compressor_slots()[self.comp_slot as usize].clone();
            p.set_threshold(-20.0);
            p.set_ratio(4.0);
            p.set_attack_ms(10.0);
            p.set_release_ms(100.0);
            p.set_makeup(0.0);
        }
    }

    /// 调整当前选中压缩器参数（true=+，false=-；各参数不同步进）。
    fn adjust_comp_param(&mut self, up: bool) {
        let Some(e) = &self.engine else {
            return;
        };
        let p = e.compressor_slots()[self.comp_slot as usize].clone();
        let step = match self.comp_param_sel {
            0 => 1.0,  // 阈值 dB
            1 => 0.5,  // 压缩比
            2 => 5.0,  // 启动 ms
            3 => 10.0, // 释放 ms
            _ => 1.0,  // 补偿 dB
        };
        let sign = if up { 1.0 } else { -1.0 };
        // setter 返回"是否接受"：只有非有限值（NaN/Inf）会被拒返回 false，
        // 有限值一律接受返回 true（越界只是钳到边界，仍算接受）。此处步进的
        // 基准值取自既有参数（恒有限），加减一个有限步长后仍有限，
        // 故返回值必然为 true，无需检查。
        match self.comp_param_sel {
            0 => p.set_threshold(p.threshold() + sign * step),
            1 => p.set_ratio(p.ratio() + sign * step),
            2 => p.set_attack_ms(p.attack_ms() + sign * step),
            3 => p.set_release_ms(p.release_ms() + sign * step),
            _ => p.set_makeup(p.makeup() + sign * step),
        };
    }

    /// 切换压缩器旁路。
    fn toggle_comp_enabled(&mut self) {
        if let Some(e) = &self.engine {
            let on = !e.compressor_slots()[self.comp_slot as usize].enabled();
            e.compressor_slots()[self.comp_slot as usize].set_enabled(on);
        }
    }

    /// 卸载/加载压缩器插件（u 键，插入↔拔出）：同均衡器，释放槽位即重置默认。
    fn toggle_comp_loaded(&mut self) {
        if self.comp_plugin.is_some() {
            if let Some(e) = &self.engine {
                e.free_compressor_slot(self.comp_slot);
            }
            self.comp_plugin = None;
            return;
        }
        let Some((slot, plugin, caps)) = self.engine.as_ref().and_then(load_comp_plugin) else {
            return;
        };
        record_plugin_load(tuneux_pinx::COMP_ID, plugin.tristate, caps);
        self.comp_slot = slot;
        self.comp_plugin = Some(plugin);
    }

    /// "a" 键：把浏览器当前选中条目（文件或整个目录）加入播放列表。
    ///
    /// 列表原本为空时，加入后自动播放第一首。
    fn add_current_browser_to_playlist(&mut self, config: &mut Config) {
        let Some(entry) = self.browser.current() else {
            return;
        };
        match entry {
            fs_browser::Entry::File { path, .. } => {
                let was_empty = self.playlist.is_empty();
                let path = path.clone();
                if tuneux_commonx::fs_browser::is_m3u_file(&path) {
                    match self.load_m3u(&path, config) {
                        Ok(added) => {
                            let msg = self.i18n.t("msg.added").replace("{}", &added.to_string());
                            self.flash_message(&msg);
                            if was_empty && added > 0 {
                                let first =
                                    self.playlist.display_order().first().copied().unwrap_or(0);
                                self.playlist.set_selected(first);
                                self.play_manually_and_update_current(first, config);
                            }
                        }
                        Err(error) => {
                            self.flash_message(&format!(
                                "{}：{error}",
                                self.i18n.t("msg.load_fail")
                            ));
                        }
                    }
                    return;
                }
                // .cue 文件：按 FILE 引用展开分轨（cue+bin / cue+flac 镜像场景）。
                if fs_browser::is_cue_file(&path) {
                    match cue::cue_items_from_cue_file(&path) {
                        Some((items, skipped, _)) => {
                            if skipped > 0 {
                                let msg = self
                                    .i18n
                                    .t("msg.skipped_data")
                                    .replace("{}", &skipped.to_string());
                                self.flash_message(&msg);
                            }
                            if config.dedup_on_add {
                                self.playlist.add_many_dedup(items);
                            } else {
                                self.playlist.add_many(items);
                            }
                        }
                        None => {
                            let m = self.i18n.t("msg.cue_fail").into_owned();
                            self.flash_message(&m);
                            return;
                        }
                    }
                    if was_empty && !self.playlist.is_empty() {
                        let first = self.playlist.display_order().first().copied().unwrap_or(0);
                        self.playlist.set_selected(first);
                        self.play_manually_and_update_current(first, config);
                    }
                    return;
                }
                // 入口守卫：只接受可播路径（与目录扫描池 / M3U 导入同一判据，
                // 即音频与视频容器，外加 .cue）。此前普通文件分支不过滤——封面图、
                // .nfo 等任意文件都能混入播放列表。
                if !tuneux_mediax::m3u::is_playlist_item_path(&path) {
                    let msg = self.i18n.t("msg.not_audio").into_owned();
                    self.flash_message(&msg);
                    return;
                }
                // 整轨 + 同名 .cue → 展开为多首 CUE 曲目；否则按普通文件加入。
                let (expanded, skipped) = self.cue_items_for(&path);
                if skipped > 0 {
                    let msg = self
                        .i18n
                        .t("msg.skipped_data")
                        .replace("{}", &skipped.to_string());
                    self.flash_message(&msg);
                }
                if !expanded.is_empty() {
                    // CUE 分轨按 (path, cue.index) 判定唯一性。
                    if config.dedup_on_add {
                        self.playlist.add_many_dedup(expanded);
                    } else {
                        self.playlist.add_many(expanded);
                    }
                } else {
                    let md = self.get_or_extract_metadata(&path);
                    let item = playlist::PlaylistItem {
                        path,
                        album: md.album,
                        track_number: md.track_number,
                        cue: None,
                    };
                    if config.dedup_on_add {
                        self.playlist.add_dedup(item);
                    } else {
                        self.playlist.add(item);
                    }
                }
                if was_empty && !self.playlist.is_empty() {
                    // 加入前列表为空：播放/选中"专辑-曲序"排序后的第一首。
                    let first = self.playlist.display_order().first().copied().unwrap_or(0);
                    self.playlist.set_selected(first);
                    self.play_manually_and_update_current(first, config);
                }
            }
            fs_browser::Entry::Dir { path, .. } => {
                // 异步递归加入：目录遍历、CUE 展开、逐文件元数据探测全在
                // 后台线程（重活不卡 UI），结果由主循环合入。
                let path = path.clone();
                self.add_dir_async(path, config);
            }
        }
    }

    /// 异步递归收集目录并构建播放列表条目（`a` 键加目录用）：
    /// 共享扫描池后台完成目录遍历、CUE 展开与逐文件元数据探测
    /// （重活全在后台），结果由主循环逐帧排空合入。大目录加入不卡 UI。
    fn add_dir_async(&mut self, dir: PathBuf, config: &mut Config) {
        self.remember_recent_folder(&dir, config);
        if !self.playlist_sources.contains(&dir) {
            self.playlist_sources.push(dir.clone());
        }
        // 共享扫描池：submit 即返回，结果由主循环逐帧排空
        let msg = format!("{}：{}", self.i18n.t("msg.scan_dir"), dir.display());
        self.scan_pool.submit(dir);
        self.flash_message(&msg);
    }

    /// 异步收集当前目录树（浏览器搜索 `/` 用）：后台线程递归收集，
    /// 结果由主循环轮询后经浏览器的 apply_search_collected 提交；
    /// 收集期间浏览器维持一级列表，已输入的关键字在结果到达后生效。
    fn search_async(&mut self) {
        let cwd = self.browser.cwd().to_path_buf();
        let gen = self.search_load_gen;
        self.search_load_gen = self.search_load_gen.wrapping_add(1);
        let tx = self.search_load_tx.clone();
        // 优雅降级：线程启动失败（极罕见）时提示而非 panic。
        if std::thread::Builder::new()
            .name("fx-search-load".to_string())
            .spawn(move || {
                let (entries, truncated) = crate::fs_browser::collect_recursive_entries(&cwd);
                let _ = tx.send((gen, entries, truncated));
            })
            .is_err()
        {
            let m = self.i18n.t("msg.thread_fail").into_owned();
            self.flash_message(&m);
        }
    }

    /// 把一批文件路径加入播放列表（整轨 + 同名 .cue 展开分轨，其余按普通文件）。
    fn add_files_to_playlist(&mut self, paths: &[std::path::PathBuf], config: &mut Config) {
        for path in paths {
            if tuneux_mediax::m3u::is_playlist_source_path(path) {
                self.remember_recent_file(path, config);
            }
        }
        let mut items: Vec<playlist::PlaylistItem> = Vec::new();
        let mut skipped_total = 0usize;
        for p in paths {
            let (expanded, skipped) = self.cue_items_for(p);
            skipped_total += skipped;
            if !expanded.is_empty() {
                items.extend(expanded);
            } else {
                let md = self.get_or_extract_metadata(p);
                items.push(playlist::PlaylistItem {
                    path: p.clone(),
                    album: md.album,
                    track_number: md.track_number,
                    cue: None,
                });
            }
        }
        if skipped_total > 0 {
            let msg = self
                .i18n
                .t("msg.skipped_data")
                .replace("{}", &skipped_total.to_string());
            self.flash_message(&msg);
        }
        if config.dedup_on_add {
            self.playlist.add_many_dedup(items);
        } else {
            self.playlist.add_many(items);
        }
    }

    /// 封面浏览的专辑列表：去重的 (专辑名, 代表曲目路径)。
    /// 去重口径统一在 `tuneux_mediax::cover_album_list`（三产品共用）。
    pub(crate) fn cover_browser_albums(&self) -> Vec<(String, std::path::PathBuf)> {
        let unknown = self.i18n.t("msg.bm_unknown_album").into_owned().to_string();
        tuneux_mediax::cover_album_list(self.playlist.items(), &unknown)
    }
    /// 保存当前播放列表为 m3u（每个唯一整轨文件路径一行）。返回写入的曲目数。
    fn save_m3u(&self, path: &std::path::Path) -> Result<usize, String> {
        let mut paths: Vec<std::path::PathBuf> = Vec::new();
        for item in self.playlist.items() {
            if !paths.contains(&item.path) {
                paths.push(item.path.clone());
            }
        }
        let content = tuneux_mediax::m3u::serialize(&paths);
        std::fs::write(path, content).map_err(|e| e.to_string())?;
        Ok(paths.len())
    }

    /// 从 m3u 加载路径加入播放列表。返回实际加入的条目数
    ///（去重开启时可能小于路径数——提示按实际加入数显示）。
    fn load_m3u(&mut self, path: &std::path::Path, config: &mut Config) -> Result<usize, String> {
        self.remember_recent_file(path, config);
        let resolved = tuneux_mediax::m3u::read_paths(path)?;
        let before = self.playlist.len();
        self.add_files_to_playlist(&resolved, config);
        let added = self.playlist.len() - before;
        Ok(added)
    }
    /// 给当前曲目加书签（记录路径 + 位置 + 标签）。同曲重复加则更新位置。
    /// 在播 CUE 分轨时记分轨书签（cue 起点 + 分轨内偏移）：跳转才能定位到
    /// 正确分轨并从书签处起播，而不是被 CUE 起点覆盖、永远落在分轨头。
    fn add_bookmark(&mut self) {
        let Some(path) = self.current_path.clone() else {
            let m = self.i18n.t("msg.no_current").into_owned();
            self.flash_message(&m);
            return;
        };
        let cue_start_ms = self
            .playlist
            .current_index()
            .and_then(|i| self.playlist.items().get(i))
            .and_then(|it| it.cue.as_ref().map(|c| c.start_ms));
        let pos = self.engine.as_ref().map(|e| e.position()).unwrap_or(0.0);
        // CUE 分轨书签存分轨内相对偏移（书签契约：position_secs 相对分轨开头）；
        // 引擎 position() 返回整轨绝对位置，须减去分轨起点，否则跳转会双重
        // 计入起点而落到错误位置。
        let pos = match cue_start_ms {
            Some(cs) => (pos - cs as f64 / 1000.0).max(0.0),
            None => pos,
        };
        let label = self
            .current_metadata
            .as_ref()
            .and_then(|m| m.title.clone())
            .or_else(|| path.file_stem().map(|s| s.to_string_lossy().into_owned()))
            .unwrap_or_else(|| path.display().to_string());
        let is_new = self
            .playlist_state
            .bookmarks
            .add(&path, cue_start_ms, pos, &label);
        if is_new {
            self.flash_message(&format!(
                "{} {} @ {:.0}s",
                self.i18n.t("msg.bm_added"),
                label,
                pos
            ));
        } else {
            self.flash_message(&format!(
                "{} {} @ {:.0}s",
                self.i18n.t("msg.bm_updated"),
                label,
                pos
            ));
        }
    }

    /// 列出所有书签（序号 + 标签 + 位置）。
    fn list_bookmarks(&mut self) {
        let bms = &self.playlist_state.bookmarks.items;
        if bms.is_empty() {
            let m = self.i18n.t("msg.bm_empty").into_owned();
            self.flash_message(&m);
            return;
        }
        let mut msg = String::new();
        for (i, b) in bms.iter().enumerate() {
            msg.push_str(&format!("{i}:{}@{:.0}s ", b.label, b.position_secs));
        }
        self.flash_message(&msg);
    }

    /// 跳到第 n 个书签：写回位置并播放该曲（不在列表则先加入）。
    fn jump_bookmark(&mut self, n: usize, config: &mut Config) {
        let Some(b) = self.playlist_state.bookmarks.items.get(n).cloned() else {
            let m = self.i18n.t("msg.bm_not_found").into_owned();
            self.flash_message(&m);
            return;
        };
        // 整轨书签：写回断点位置（绕过 save_position 的 0.5s 阈值），供续播。
        // 分轨书签不写断点表——断点表以文件路径为键，分轨偏移会污染该整轨
        // 作为普通曲目播放时的续播点；分轨内定位由下方 pending_cue_offset 承担。
        if b.cue_start_ms.is_none() {
            self.playlist_state
                .positions
                .insert(b.path.clone(), b.position_secs);
        }
        // 分轨书签：只匹配同一 cue 起点的展开分轨项（整轨书签保持任意同 path 项）。
        let idx = if let Some(i) = self.playlist.items().iter().position(|it| {
            it.path == b.path
                && match b.cue_start_ms {
                    Some(cs) => it.cue.as_ref().is_some_and(|c| c.start_ms == cs),
                    None => true,
                }
        }) {
            i
        } else {
            self.add_files_to_playlist(std::slice::from_ref(&b.path), config);
            // 兼容路径也要按 cue 起点匹配（CUE 文件展开为多条分轨，仅按 path
            // 搜会命中第一条分轨而非书签所在分轨）。
            match self.playlist.items().iter().position(|it| {
                it.path == b.path
                    && match b.cue_start_ms {
                        Some(cs) => it.cue.as_ref().is_some_and(|c| c.start_ms == cs),
                        None => true,
                    }
            }) {
                Some(i) => i,
                None => {
                    let m = self.i18n.t("msg.bm_no_file").into_owned();
                    self.flash_message(&m);
                    return;
                }
            }
        };
        // 压入 history，使 p 键能回到跳转前的曲目（与打开文件/浏览器 Enter 一致）。
        self.playlist.jump_to(idx);
        // 分轨书签：把分轨内偏移暂存，play_and_update_current 的 CUE 分支消费
        //（从 cue 起点 + 偏移处起播，否则会被 cue 起点覆盖成从头播）。
        if b.cue_start_ms.is_some() {
            self.pending_cue_offset = Some(b.position_secs);
        }
        self.play_manually_and_update_current(idx, config);
        let m = self.i18n.t("msg.bm_jump").replace("{}", &b.label);
        self.flash_message(&m);
    }

    /// 删除第 n 个书签。
    fn remove_bookmark(&mut self, n: usize) {
        if self.playlist_state.bookmarks.items.get(n).is_none() {
            let m = self.i18n.t("msg.bm_not_found").into_owned();
            self.flash_message(&m);
            return;
        }
        let b = self.playlist_state.bookmarks.items.remove(n);
        let m = self.i18n.t("msg.bm_deleted").replace("{}", &b.label);
        self.flash_message(&m);
    }

    /// 异步导航到目录：后台线程读目录，结果由主循环轮询后 apply_loaded。
    fn navigate_async(&mut self, target: &std::path::Path) {
        match self.browser.resolve_target(target) {
            Ok(resolved) => {
                let gen = self.dir_load_gen;
                self.dir_load_gen = self.dir_load_gen.wrapping_add(1);
                let tx = self.dir_load_tx.clone();
                // 优雅降级：线程启动失败（极罕见）时提示而非 panic。
                if std::thread::Builder::new()
                    .name("fx-dir-load".to_string())
                    .spawn(move || {
                        let result = crate::fs_browser::compute_entries(&resolved);
                        let _ = tx.send((gen, resolved, result));
                    })
                    .is_err()
                {
                    let m = self.i18n.t("msg.thread_fail").into_owned();
                    self.flash_message(&m);
                }
            }
            Err(e) => self.flash_message(&e),
        }
    }

    /// 浏览器 Enter：进入目录，或对选中文件加入列表并播放。
    ///
    /// 搜索模式下定位到目标后自动退出搜索——用户搜索的目的就是快速
    /// 跳到某个文件/目录，找到后理应立即回到正常浏览（与 tuneux 一致；
    /// 目录与文件分支都要退，否则旧关键字残留、后续按键仍被搜索框吃掉）。
    pub(crate) fn handle_browser_enter(&mut self, config: &mut Config) {
        let was_searching = self.search_mode && self.search_target == SearchTarget::Browser;
        if let Some(dir) = self.browser.selected_dir() {
            // 异步进入目录；退出搜索态（否则按键被搜索框吞掉、旧关键字残留）。
            self.navigate_async(&dir);
            if was_searching {
                self.exit_browser_search();
            }
        } else if let Some(fs_browser::Entry::File { path, .. }) = self.browser.current() {
            let path = path.clone();
            if tuneux_commonx::fs_browser::is_m3u_file(&path) {
                self.clear_playlist();
                self.load_playlist_m3u(&path, config);
                if was_searching {
                    self.exit_browser_search();
                }
                return;
            }
            // .cue 文件：按 FILE 引用展开分轨并播放第一轨（镜像场景入口）。
            if fs_browser::is_cue_file(&path) {
                match cue::cue_items_from_cue_file(&path) {
                    Some((items, skipped, audio_path)) => {
                        if skipped > 0 {
                            let msg = self
                                .i18n
                                .t("msg.skipped_data")
                                .replace("{}", &skipped.to_string());
                            self.flash_message(&msg);
                        }
                        // 记下第一轨起点：据此定位「第一曲」（CUE 同 path，
                        // 不能只按 path 定位，否则命中任意分轨）。
                        let first_start_ms = items
                            .first()
                            .and_then(|it| it.cue.as_ref().map(|c| c.start_ms));
                        if config.dedup_on_add {
                            self.playlist.add_many_dedup(items);
                        } else {
                            self.playlist.add_many(items);
                        }
                        // 播放第一分轨：直接按「path + 第一轨起点」定位——部分
                        // 去重命中时新分轨追加在已有分轨之后，「首个新加入分轨」
                        // 不是第一轨。定位失败提示，不回退第 0 首。
                        match cue::cue_first_track_index(
                            self.playlist.items(),
                            first_start_ms,
                            &audio_path,
                        ) {
                            Some(play_idx) => {
                                self.playlist.jump_to(play_idx);
                                self.play_manually_and_update_current(play_idx, config);
                            }
                            None => {
                                let m = self.i18n.t("msg.cue_fail").into_owned();
                                self.flash_message(&m);
                            }
                        }
                    }
                    None => {
                        let m = self.i18n.t("msg.cue_fail").into_owned();
                        self.flash_message(&m);
                    }
                }
                if was_searching {
                    self.exit_browser_search();
                }
                return;
            }
            // 整轨 + 同名 .cue → 展开为多首 CUE 曲目，加入并播放本整轨第一曲。
            let (expanded, skipped) = self.cue_items_for(&path);
            if skipped > 0 {
                let msg = self
                    .i18n
                    .t("msg.skipped_data")
                    .replace("{}", &skipped.to_string());
                self.flash_message(&msg);
            }
            if !expanded.is_empty() {
                // 记下第一轨起点：据此定位「第一曲」（同 path 多分轨）。
                let first_start_ms = expanded
                    .first()
                    .and_then(|it| it.cue.as_ref().map(|c| c.start_ms));
                if config.dedup_on_add {
                    self.playlist.add_many_dedup(expanded);
                } else {
                    self.playlist.add_many(expanded);
                }
                // 播放第一分轨：按「path + 第一轨起点」定位——部分去重命中时
                // 新分轨追加在已有分轨之后，「首个新加入分轨」不是第一轨
                // 定位失败提示，不回退第 0 首。
                match cue::cue_first_track_index(self.playlist.items(), first_start_ms, &path) {
                    Some(play_idx) => {
                        self.playlist.jump_to(play_idx);
                        self.play_manually_and_update_current(play_idx, config);
                    }
                    None => {
                        let m = self.i18n.t("msg.cue_fail").into_owned();
                        self.flash_message(&m);
                    }
                }
                if was_searching {
                    self.exit_browser_search();
                }
                return;
            }
            let md = self.get_or_extract_metadata(&path);
            let item = playlist::PlaylistItem {
                path: path.clone(),
                album: md.album.clone(),
                track_number: md.track_number,
                cue: None,
            };
            // 去重加入：已存在则不重复添加。
            let added = if config.dedup_on_add {
                self.playlist.add_dedup(item)
            } else {
                self.playlist.add(item);
                true
            };
            if !added {
                // 去重命中：文件已在列表，定位并立即播放（而非静默无反应）。
                if let Some(idx) = self.playlist.items().iter().position(|it| it.path == path) {
                    self.playlist.jump_to(idx);
                    self.play_manually_and_update_current(idx, config);
                }
                if was_searching {
                    self.exit_browser_search();
                }
                return;
            }
            let new_idx = self.playlist.items().len() - 1;
            // 手动点选播放：压入 history，使 p 键能回到点选前的曲目。
            self.playlist.jump_to(new_idx);
            self.play_manually_and_update_current(new_idx, config);
            if was_searching {
                self.exit_browser_search();
            }
        }
    }

    /// 退出浏览器搜索态（搜索中 Enter 定位到目标后调用）：
    /// 清关键字并恢复一级条目，后续按键不再被搜索框吃掉。
    fn exit_browser_search(&mut self) {
        self.search_mode = false;
        self.search_query.clear();
        self.browser.end_search();
    }

    /// 删除选中的曲目（选中专辑组头时忽略）；删除后同步刷新预载目标。
    fn remove_selected_track(&mut self, config: &Config) {
        let Some(playlist::Selection::Track(index)) = self.playlist.selected().cloned() else {
            return;
        };
        let was_current = self.playlist.current_index() == Some(index);
        self.playlist.remove(index);
        if was_current {
            if let Some(engine) = &self.engine {
                engine.send(audio::AudioCmd::Stop);
            }
            self.reset_current_track_state();
        }
        if self.playlist.is_empty() {
            self.reset_current_track_state();
        }
        self.refresh_preload(config);
    }

    /// 清空播放列表（含停止播放、清空曲目元数据与歌词/封面）。
    fn clear_playlist(&mut self) {
        self.scan_pool.reset();
        self.playlist_sources.clear();
        if let Some(engine) = &self.engine {
            engine.send(audio::AudioCmd::Stop);
        }
        self.playlist.clear();
        self.reset_current_track_state();
    }

    /// 清空「当前曲目」相关状态（元数据 / 路径 / 频谱 / 歌词 / 封面缓存），
    /// 供删除当前曲、清空列表等场景复用。
    fn reset_current_track_state(&mut self) {
        self.current_metadata = None;
        self.current_path = None;
        self.spectrum_peaks.borrow_mut().reset();
        self.current_lyrics = None;
        self.cover_cache = None;
        self.cover_thumb = None;
        self.cover_failed_path = None;
        self.cover_thumbs.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::{
        keycode_to_action, skin_index_by_name, skin_name_by_index, App, LeftPanel, LoadedSkin,
        OFFICIAL_PUBKEY,
    };
    use crate::playlist;
    use crate::tui::theme::Palette;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    /// 自定义键映射：命中返回动作名、未命中 None、不可自定义键 None
    ///（回退默认键）。配置写法差异（大小写 / 修饰符顺序）经规范化对齐。
    #[test]
    fn keymap_custom_binding_hit_and_miss() {
        let mut km = std::collections::HashMap::new();
        km.insert("toggle_play".to_string(), "ctrl+p".to_string());
        let hit = KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL);
        assert_eq!(keycode_to_action(&hit, &km), Some("toggle_play"));
        let miss = KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE);
        assert_eq!(keycode_to_action(&miss, &km), None);
        // F 键不可自定义（不在 key_to_desc 白名单）→ None
        let f5 = KeyEvent::new(KeyCode::F(5), KeyModifiers::NONE);
        assert_eq!(keycode_to_action(&f5, &km), None);
    }

    /// 分轨书签存取往返：存储时从引擎绝对位置减去分轨起点（相对偏移），
    /// 跳转时再由 cue 起点 + 偏移起播——往返必须落回原位（防双重计入起点）。
    #[test]
    fn cue_bookmark_position_roundtrip() {
        // 分轨 2：整轨起点 60s；播放到整轨 75s 处打书签。
        let cue_start_ms = 60_000u64;
        let engine_pos = 75.0; // 引擎返回整轨绝对位置
                               // 存储换算（add_bookmark 口径）：相对偏移 15s。
        let stored = (engine_pos - cue_start_ms as f64 / 1000.0).max(0.0);
        assert_eq!(stored, 15.0);
        // 书签层往返（契约：分轨书签 position_secs 相对分轨开头）。
        let mut list = tuneux_mediax::bookmark::BookmarkList::default();
        let path = std::path::Path::new("/music/album.cue");
        assert!(list.add(path, Some(cue_start_ms), stored, "分轨2"));
        let b = &list.items[0];
        // 消费换算（jump_bookmark → 播放分支口径）：cue 起点 + 偏移起播。
        let jump_secs = b.cue_start_ms.unwrap() as f64 / 1000.0 + b.position_secs;
        assert_eq!(jump_secs, 75.0, "往返必须落回整轨 75s（双重计入会得 135s）");
    }

    #[test]
    fn skin_selector_index_and_saved_name_roundtrip() {
        let mut skins = tuneux_displayx::THEME_ORDER
            .iter()
            .filter(|theme| theme.id != "navy")
            .rev()
            .map(|theme| LoadedSkin {
                name: theme.name.to_string(),
                stem: format!("皮肤-{}", theme.name),
                palette: Palette::default(),
            })
            .collect::<Vec<_>>();
        super::sort_skins(&mut skins);
        let names = skins
            .iter()
            .map(|skin| skin.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            [
                "终端原生",
                "磷光绿",
                "经典青",
                "深蓝",
                "黑白",
                "灰白",
                "暗彩"
            ]
        );
        for (index, theme) in tuneux_displayx::THEME_ORDER.iter().enumerate() {
            assert_eq!(skin_index_by_name(&skins, theme.name), index);
            assert_eq!(skin_name_by_index(&skins, index), theme.name);
            let loaded = super::skin_by_index(&skins, index);
            assert_eq!(loaded.is_some(), theme.id != "navy");
        }
        assert_eq!(skin_index_by_name(&skins, ""), 0, "空配置默认终端原生");
        assert_eq!(skin_index_by_name(&skins, "不存在"), 4);
        assert_eq!(
            skin_name_by_index(&skins, tuneux_displayx::THEME_ORDER.len()),
            ""
        );
        let without_terminal = skins
            .iter()
            .filter(|skin| skin.name != "终端原生")
            .map(|skin| LoadedSkin {
                name: skin.name.clone(),
                stem: skin.stem.clone(),
                palette: skin.palette,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            skin_index_by_name(&without_terminal, ""),
            4,
            "缺终端原生皮肤时回退内置藏青"
        );
    }

    /// 校验某个第一方插件：官方公钥验签 committed 的 .sig 必须匹配
    /// committed 的 manifest 原文与 .wasm（v3 域分离与长度前缀口径）。
    /// 防止「wasm 改动后忘记重新签名」导致插件在用户处被静默降级/加载失败。
    fn assert_officially_signed(name: &str, id: &str) {
        let base = format!("{}/../../plugins/{name}", env!("CARGO_MANIFEST_DIR"));
        let wasm = std::fs::read(format!("{base}.wasm")).expect("读取 wasm 失败");
        let sig_bytes = std::fs::read(format!("{base}.sig")).expect("读取 .sig 失败");
        let manifest = std::fs::read(format!("{base}.manifest")).unwrap_or_default();
        let sig: [u8; 64] = sig_bytes.try_into().expect(".sig 应为 64 字节");
        let message = tuneux_pinx::signed_message(id, &manifest, &wasm);
        assert!(
            tuneux_pinx::verify_signature(&OFFICIAL_PUBKEY, &message, &sig),
            "{name} 的 .sig 与 .wasm/.manifest 不匹配（v3 格式）"
        );
    }

    #[test]
    fn first_party_plugins_are_officially_signed() {
        assert_officially_signed("equalizer", "tuneux-eq");
        assert_officially_signed("compressor", "tuneux-comp");
        for name in [
            "磷光绿",
            "经典青",
            "深蓝",
            "终端原生",
            "黑白",
            "灰白",
            "暗彩",
        ] {
            assert_officially_signed(
                &format!("皮肤-{name}"),
                &tuneux_pinx::ids::skin_id_for_stem(&format!("皮肤-{name}")),
            );
        }
    }

    #[test]
    fn skin_signature_is_bound_to_manifest_and_filename() {
        let base = format!("{}/../../plugins/皮肤-磷光绿", env!("CARGO_MANIFEST_DIR"));
        let wasm = std::fs::read(format!("{base}.wasm")).expect("读取 wasm");
        let manifest = std::fs::read(format!("{base}.manifest")).expect("读取 manifest");
        let sig_bytes = std::fs::read(format!("{base}.sig")).expect("读取签名");
        let sig: [u8; 64] = sig_bytes.try_into().expect("签名长度");
        let id = tuneux_pinx::ids::skin_id_for_stem("皮肤-磷光绿");
        assert_eq!(
            tuneux_pinx::manifest_plugin_id(std::str::from_utf8(&manifest).expect("UTF-8")),
            Ok(Some(id.as_str()))
        );
        let wrong_id = tuneux_pinx::ids::skin_id_for_stem("皮肤-深蓝");
        let message = tuneux_pinx::signed_message(&wrong_id, &manifest, &wasm);
        assert!(
            !tuneux_pinx::verify_signature(&OFFICIAL_PUBKEY, &message, &sig),
            "改名复用其它皮肤 id 必须验签失败"
        );
    }

    fn wat_theme_text(name: &str) -> String {
        let path = format!("{}/assets/皮肤-{name}.wat", env!("CARGO_MANIFEST_DIR"));
        let wat = std::fs::read_to_string(path).expect("读取皮肤 WAT 失败");
        let encoded = wat
            .lines()
            .find_map(|line| {
                line.trim()
                    .strip_prefix("(data (i32.const 0) \"")
                    .and_then(|text| text.strip_suffix("\")"))
            })
            .expect("WAT 应含主题数据段");
        encoded.replace("\\n", "\n")
    }

    #[test]
    fn skin_plugins_register_parseable_themes() {
        // 逐份验证随包皮肤：init 经 theme_register 注册的皮肤文本可解析为调色板，
        // 且与 WAT 数据段逐字节一致（无签名仅影响三态，不影响主题捕获）。
        let eq_slots: [std::sync::Arc<tuneux_corex::EqParams>; tuneux_corex::EQ_SLOTS] =
            std::array::from_fn(|_| std::sync::Arc::new(tuneux_corex::EqParams::new()));
        let comp_slots: [std::sync::Arc<tuneux_corex::CompressorParams>; tuneux_corex::COMP_SLOTS] =
            std::array::from_fn(|_| std::sync::Arc::new(tuneux_corex::CompressorParams::new()));
        let host = tuneux_pinx::WasmHost::new(100_000, 4, eq_slots, comp_slots);
        for name in [
            "磷光绿",
            "经典青",
            "深蓝",
            "终端原生",
            "黑白",
            "灰白",
            "暗彩",
        ] {
            let base = format!("{}/../../plugins/皮肤-{name}", env!("CARGO_MANIFEST_DIR"));
            let wasm = std::fs::read(format!("{base}.wasm")).expect("读取皮肤 wasm 失败");
            let mut plugin = host
                .load(
                    &wasm,
                    &tuneux_pinx::ids::skin_id_for_stem(&format!("皮肤-{name}")),
                    b"",
                    None,
                    &tuneux_pinx::TrustList::default(),
                    &[tuneux_pinx::Capability::Theme],
                    &[tuneux_pinx::Capability::Theme],
                )
                .expect("皮肤插件应加载成功");
            plugin.call_init(0).expect("init 应执行成功");
            let text = std::str::from_utf8(plugin.theme().expect("应注册皮肤"))
                .expect("皮肤文本应为 UTF-8");
            assert_eq!(text, wat_theme_text(name), "{name} 的 WAT/WASM 不一致");
            let pal = crate::tui::theme::Palette::from_skin(text).expect("皮肤应可解析");
            if name == "深蓝" {
                let yellow = Some(ratatui::style::Color::Rgb(0xff, 0xff, 0x55));
                assert_eq!(pal.band_low, yellow);
                assert_eq!(pal.band_mid, yellow);
                assert_eq!(pal.band_high, yellow);
                assert_eq!(
                    pal.bar_fg,
                    Some(ratatui::style::Color::Rgb(0x55, 0xff, 0xff)),
                    "深蓝主频谱柱仍保持亮青色"
                );
            }
            if name == "暗彩" {
                assert_eq!(pal.bg, Some(ratatui::style::Color::Rgb(0x9c, 0xa4, 0x94)));
                assert_eq!(
                    pal.border,
                    Some(ratatui::style::Color::Rgb(0x4d, 0x57, 0x4e))
                );
                assert_eq!(pal.border_type, ratatui::widgets::BorderType::Plain);
                assert!(pal.dim_screen);
            }
        }
    }

    /// 无引擎时 Esc 仍必须能关面板，不能因 alloc 失败吞键。
    #[test]
    fn filter_panel_esc_closes_without_engine() {
        let config = crate::config::Config::default();
        let mut app = App::new_without_audio(&config);
        app.filter_visible = true;
        let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.handle_filter_key(esc));
        assert!(!app.filter_visible, "无引擎时 Esc 也必须能关面板");
    }

    /// 真实设备上另测槽位全满；Windows 无稳定设备时按既有口径忽略。
    #[test]
    #[cfg_attr(windows, ignore = "requires a real audio device")]
    fn filter_panel_esc_closes_when_slots_full() {
        let config = crate::config::Config::default();
        let mut app = App::new(&config);
        let Some(engine) = app.engine.as_ref() else {
            return;
        };
        for params in engine.filter_slots() {
            params.set_enabled(true);
        }
        app.filter_visible = true;
        let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
        assert!(app.handle_filter_key(esc));
        assert!(!app.filter_visible, "无空闲槽时 Esc 也必须能关面板");
    }

    /// 滤波槽位只记账一次——连续按键写同一槽位（步进累积生效），
    /// 其他槽位保持默认（修复前每键重查 alloc，调节漂移到下一个空闲槽）。
    #[test]
    #[cfg_attr(windows, ignore = "requires a real audio device")]
    fn filter_panel_books_single_slot_and_writes_consistently() {
        let config = crate::config::Config::default();
        let mut app = App::new(&config);
        // 先取出槽位参数快照（独立所有权），避免与下方 app 可变借用冲突。
        let Some(slots) = app.engine.as_ref().map(|e| e.filter_slots()) else {
            return; // 无音频设备环境跳过（Esc 分支由上一测试覆盖）
        };
        app.filter_visible = true;
        let down = KeyEvent::new(KeyCode::Down, KeyModifiers::NONE);
        assert!(app.handle_filter_key(down));
        let booked = app.filter_slot.expect("首个调节键应记账槽位");
        let first = slots[booked as usize].cutoff_hz();
        assert!(first < 20_000.0, "Down 应从默认 20kHz 下调");
        assert!(app.handle_filter_key(down));
        assert_eq!(app.filter_slot, Some(booked), "第二次按键不得重新分配槽位");
        let second = slots[booked as usize].cutoff_hz();
        assert!(second < first, "同一槽位连续步进应累积生效");
        for (i, p) in slots.iter().enumerate() {
            if i != booked as usize {
                assert!(
                    (p.cutoff_hz() - 20_000.0).abs() < 1e-3,
                    "其他槽位不得被漂移写入"
                );
            }
        }
    }

    /// 封面浏览态工作区没有浏览器/播放列表，`/` 与
    /// 「编辑 › 搜索」都不得进入看不见的搜索态。
    #[test]
    fn slash_does_not_open_search_in_cover_browser() {
        let config = crate::config::Config::default();
        let mut app = App::new_without_audio(&config);
        app.left_panel = LeftPanel::CoverBrowser;
        let slash = KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE);
        app.focus = playlist::Panel::Playlist;
        assert!(app.handle_key(slash, &mut crate::config::Config::default()));
        assert!(!app.search_mode, "播放列表焦点按 / 不应进入搜索");
        app.focus = playlist::Panel::Browser;
        assert!(app.handle_key(slash, &mut crate::config::Config::default()));
        assert!(!app.search_mode, "浏览器焦点按 / 不应进入搜索");
        app.open_search_for_focus();
        assert!(!app.search_mode, "菜单搜索入口同样不应进入搜索");
    }

    /// 封面墙网格导航（fx 同款）：放大到 30 列后左右方向键在行内换格、
    /// 上下按行移动、左右到行首行尾不换行、翻页按行滚动。
    #[test]
    fn cover_browser_grid_navigation_moves_within_rows() {
        let config = crate::config::Config::default();
        let mut app = App::new_without_audio(&config);
        for i in 0..7usize {
            app.playlist.add(playlist::PlaylistItem {
                path: std::path::PathBuf::from(format!("/music/a{i}/01.mp3")),
                album: Some(format!("A{i}")),
                track_number: None,
                cue: None,
            });
        }
        app.left_panel = LeftPanel::CoverBrowser;
        app.cover_browser_cols = 3;
        app.cover_browser_visible = 9;
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);

        // 行内右移：0 → 1 → 2，到行尾不再动。
        assert!(app.handle_key(key(KeyCode::Right), &mut crate::config::Config::default()));
        assert_eq!(app.cover_browser_sel, 1);
        assert!(app.handle_key(key(KeyCode::Right), &mut crate::config::Config::default()));
        assert_eq!(app.cover_browser_sel, 2);
        assert!(app.handle_key(key(KeyCode::Right), &mut crate::config::Config::default()));
        assert_eq!(app.cover_browser_sel, 2, "行尾右移不应换行");
        // 行首左移不动。
        for expected in [1usize, 0, 0] {
            assert!(app.handle_key(key(KeyCode::Left), &mut crate::config::Config::default()));
            assert_eq!(app.cover_browser_sel, expected);
        }
        // 上下按行：0 → 3 → 4（行内右移）→ 下行超末位钳到 6。
        assert!(app.handle_key(key(KeyCode::Down), &mut crate::config::Config::default()));
        assert_eq!(app.cover_browser_sel, 3);
        assert!(app.handle_key(key(KeyCode::Right), &mut crate::config::Config::default()));
        assert_eq!(app.cover_browser_sel, 4);
        assert!(app.handle_key(key(KeyCode::Down), &mut crate::config::Config::default()));
        assert_eq!(app.cover_browser_sel, 6);
        // 翻页按行：可见 3 行，共 3 行 → 末行起始 scroll=2，选页首 6。
        assert!(app.handle_key(
            key(KeyCode::PageDown),
            &mut crate::config::Config::default()
        ));
        assert_eq!(app.cover_browser_scroll, 2);
        assert_eq!(app.cover_browser_sel, 6);
        assert!(app.handle_key(key(KeyCode::PageUp), &mut crate::config::Config::default()));
        assert_eq!(app.cover_browser_scroll, 0);
        assert_eq!(app.cover_browser_sel, 0);
    }

    /// 手动点播恢复失败计数；自动跳曲不得借播放流程清零计数。
    #[test]
    fn manual_playback_restores_failure_count() {
        let config = crate::config::Config::default();
        let mut app = App::new_without_audio(&config);
        app.playlist.add(playlist::PlaylistItem {
            path: std::path::PathBuf::from("/music/manual-recovery.flac"),
            album: None,
            track_number: None,
            cue: None,
        });
        app.consecutive_failures = tuneux_mediax::CONSECUTIVE_FAILURE_LIMIT;

        app.play_manually_and_update_current(0, &config);
        assert_eq!(app.consecutive_failures, 0, "手动点播应恢复自动跳曲能力");

        app.consecutive_failures = tuneux_mediax::CONSECUTIVE_FAILURE_LIMIT;
        app.handle_nav_outcome(playlist::NavOutcome::Switch(0), &config);
        assert_eq!(
            app.consecutive_failures,
            tuneux_mediax::CONSECUTIVE_FAILURE_LIMIT,
            "自动跳曲不得清零失败计数"
        );
    }
}
