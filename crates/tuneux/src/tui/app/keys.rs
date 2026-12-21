//! 按键处理：键描述规范化、keymap 反查、动作执行、主按键分派。
//!
//! 依赖 playback / search / actions，是按键的最终入口。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::config::{Config, LeftPanel};
use crate::playlist;
use tuneux_corex as audio;

use super::search::SearchTarget;
use super::App;

/// 把一个按键事件转成规范键描述（与 `config::parse_key_desc` 输出同一套格式）。
///
/// 规则：
/// - `Char(' ')` → `"space"`；
/// - 字母键：恒转小写（无修饰时终端上报恒为小写，大写只可能来自
///   SHIFT 或 CapsLock——SHIFT 计入下方 `"shift+"` 前缀，CapsLock 则归一
///   掉，保证配置 `"n"` 在两种键盘状态下都命中）；带 SHIFT 时加 `"shift+"` 前缀；
/// - 符号键（`+`、`-`、`=`、`/` 等）：忽略 SHIFT——打出符号本身常需按住
///   Shift，若计入前缀会导致 `"+"` 永远匹配不上，故按符号本身输出；
/// - 具名键映射为小写单词（`Up`→`"up"`、`Tab`→`"tab"` 等）；
/// - 无法描述的键（F1~F12、Insert、Delete、PageUp 等）返回 None，
///   不参与自定义映射。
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

/// 介质档位的 i18n key（状态栏提示经语言表翻译；与 fx 介质菜单同源措辞）。
fn medium_display_name(m: audio::PlaybackMedium) -> &'static str {
    match m {
        audio::PlaybackMedium::None => "medium.none",
        audio::PlaybackMedium::TapeClear => "medium.tape_clear",
        audio::PlaybackMedium::TapeWhite => "medium.tape_white",
        audio::PlaybackMedium::TapeClassic => "medium.tape_classic",
        audio::PlaybackMedium::TapeAged => "medium.tape_aged",
        audio::PlaybackMedium::VinylClean => "medium.vinyl_clean",
        audio::PlaybackMedium::VinylDynamic => "medium.vinyl_dynamic",
        audio::PlaybackMedium::VinylStandard => "medium.vinyl_standard",
        audio::PlaybackMedium::VinylAged => "medium.vinyl_aged",
        _ => "medium.unknown",
    }
}

impl App {
    /// 把按键事件翻译成自定义动作名：`KeyEvent → 键描述 → 反查 keymap`。
    ///
    /// 两侧（事件侧与配置侧）都经 `parse_key_desc` 规范化后再比较，
    /// 容忍大小写、别名、修饰符顺序等写法差异。找不到返回 None。
    fn keycode_to_action<'a>(
        &self,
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

    pub(crate) fn action_cycle_cover(&mut self, config: &mut Config) {
        // c：Hidden → Cover → CoverBrowser → Hidden（互斥：开封面会关掉浏览器）。
        // 封面/封面浏览不是可聚焦面板，显示时焦点归回播放列表。
        self.left_panel = match self.left_panel {
            LeftPanel::Cover => LeftPanel::CoverBrowser,
            LeftPanel::CoverBrowser => LeftPanel::Hidden,
            _ => LeftPanel::Cover,
        };
        if self.left_panel != LeftPanel::Hidden {
            self.focus = playlist::Panel::Playlist;
        }
        config.left_panel = self.left_panel;
    }

    pub(crate) fn action_cycle_medium(&mut self, config: &mut Config) {
        // m：循环播放介质风格（无 → 4 磁带 → 4 黑胶 → 无），只改声音，
        // 用 corex 的 ALL 单一真源，新增介质无需改此处。
        let all = audio::PlaybackMedium::ALL;
        let idx = all
            .iter()
            .position(|&m| m == self.playback_medium)
            .unwrap_or(0);
        self.playback_medium = all[(idx + 1) % all.len()];
        // 介质只改声音（corex DSP），不占界面、不动左面板。
        if let Some(engine) = &self.engine {
            engine.set_medium(self.playback_medium);
        }
        config.playback_medium = self.playback_medium.as_str().to_string();
        // 界面不再显示介质，状态栏提示当前档位（声音变化不易一眼看出）。
        self.last_error = Some(format!(
            "{}：{}",
            self.i18n.t("msg.medium"),
            self.i18n.t(medium_display_name(self.playback_medium))
        ));
        self.last_error_at = Some(std::time::Instant::now());
    }

    pub(crate) fn action_cycle_repeat(&mut self, config: &mut Config) {
        config.repeat = config.repeat.next();
        // 循环模式变了，刷新预载目标：顺序模式预载下一曲，
        // 单曲/随机清掉旧预载（否则旧预载曲会在切曲时抢先播放，声音与界面错位）。
        self.refresh_preload(config);
    }

    pub(crate) fn action_cycle_visual(&mut self, config: &mut Config) {
        self.spectrum_mode = self.spectrum_mode.next();
        config.spectrum_mode = self.spectrum_mode;
    }

    pub(crate) fn action_cycle_theme(&mut self, config: &mut Config) {
        // t：循环切换内置主题（终端原生→磷光绿→经典→深蓝→藏青→黑白→灰白→暗彩）。
        // 即时生效（set_theme 写当前 UI 线程调色板，下一帧即新色）并写回 config.theme
        // （退出随配置持久化），无需手改 toml / 重启。
        let next = crate::tui::palette::next_theme_id(&config.theme);
        config.theme = next.to_string();
        crate::tui::palette::set_theme(next);
        let msg = format!(
            "{}: {}",
            self.i18n.t("msg.theme"),
            self.i18n.t(&format!("theme.{next}"))
        );
        self.flash_message(&msg);
    }

    pub(crate) fn action_toggle_browser(&mut self, config: &mut Config) {
        // b：Hidden ↔ Browser（互斥：开浏览器会关掉封面）
        if self.left_panel == LeftPanel::Browser {
            self.left_panel = LeftPanel::Hidden;
            self.focus = playlist::Panel::Playlist;
        } else {
            self.left_panel = LeftPanel::Browser;
            self.focus = playlist::Panel::Browser;
        }
        config.left_panel = self.left_panel;
    }

    pub(crate) fn action_toggle_group_view(&mut self, config: &mut Config) {
        // g：切换播放列表视图（平铺 ↔ 按专辑分组），并记入配置。
        self.playlist.toggle_view();
        config.playlist_view = self.playlist.view();
    }

    pub(crate) fn action_toggle_lyrics(&mut self, config: &mut Config) {
        // l：切换歌词（显示/隐藏），可与频谱共存。
        self.lyrics_mode = self.lyrics_mode.next();
        config.lyrics_mode = self.lyrics_mode;
    }

    pub(crate) fn action_toggle_shuffle(&mut self, config: &mut Config) {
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
        // 随机模式变了，同样刷新预载目标。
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
            // 模式 / 面板动作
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
            "cycle_theme" => {
                self.action_cycle_theme(config);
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

    /// 封面浏览模式按键：Up/Down/j/k 移动、Enter 播放、PageUp/PageDown 翻页；
    /// 其余键（含 c 切换、n/p 切曲、Left/Right seek、l 歌词）返回 false 走全局，避免冲突。
    fn handle_cover_browser_key(&mut self, key: KeyEvent, config: &mut Config) -> bool {
        // 封面浏览无搜索：/ 在封面浏览态吃掉不响应（否则落入播放列表搜索，
        // 搜索框作用于封面面板之外的列表，界面指向混乱）。
        if key.code == KeyCode::Char('/') {
            return true;
        }
        let albums = self.cover_browser_albums();
        let count = albums.len();
        if count == 0 {
            // 空列表无可导航：不吞键，让 c 仍能关闭封面面板。
            return false;
        }
        // 网格导航口径统一在 tuneux_mediax::CoverGrid（三产品共用）：
        // 左右在本行内移动、到行首/行尾不换行；上下按行；翻页按行；
        // scroll 是起始行而不是起始格。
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
            KeyCode::Left | KeyCode::Char('h') => {
                self.cover_browser_sel = grid.left(self.cover_browser_sel);
            }
            KeyCode::Right | KeyCode::Char('l') => {
                self.cover_browser_sel = grid.right(self.cover_browser_sel);
            }
            KeyCode::Enter => {
                if let Some((_, path)) = albums.get(self.cover_browser_sel) {
                    let path = path.clone();
                    if let Some(idx) = self.playlist.items().iter().position(|it| it.path == path) {
                        self.playlist.jump_to(idx);
                        self.play_and_update_current(idx, config, true);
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

    /// 处理一个按键事件。返回 false 表示请求退出。
    pub fn handle_key(&mut self, key: KeyEvent, config: &mut Config) -> bool {
        // Ctrl+C 退出（最优先，恒可退出；弹窗 / 搜索态同样可用）。
        // 其余带修饰字符键不进默认键分派（下方守卫），keymap 显式绑定除外。
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return false;
        }
        if key.code == KeyCode::Char('s') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.save_playlist_m3u();
            return true;
        }
        if key.code == KeyCode::Char('o') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.load_playlist_m3u(config);
            return true;
        }
        // Ctrl+Y：检查并移除失效路径（Y = 移除；与 fx / max 同键）。
        if key.code == KeyCode::Char('y') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.remove_missing_paths(config);
            return true;
        }

        // —— 关于弹窗（最优先：任意键关闭并吃掉，避免误触发其它操作）——
        if self.about_visible {
            self.about_visible = false;
            return true;
        }
        // 属性弹窗同款：任意键关闭并吃掉。
        if self.properties_visible {
            self.properties_visible = false;
            return true;
        }

        // 清空确认：5 秒过期；只有不带修饰键的第二次 x 可确认，其它键取消。
        if self.pending_clear {
            let expired = self
                .pending_clear_at
                .is_some_and(|t| t.elapsed() >= std::time::Duration::from_secs(5));
            let is_plain_x = matches!(key.code, KeyCode::Char('x')) && key.modifiers.is_empty();
            if expired || !is_plain_x {
                self.pending_clear = false;
                self.pending_clear_at = None;
            }
        }

        // —— 搜索模式（吃掉所有按键，按目标面板分派）——
        if self.search_mode {
            match key.code {
                KeyCode::Esc => {
                    self.search_mode = false;
                    self.search_query.clear();
                    // 退出浏览器搜索时恢复一级条目
                    if self.search_target == SearchTarget::Browser {
                        self.browser.end_search();
                    }
                    return true;
                }
                KeyCode::Backspace => {
                    self.search_query.pop();
                    self.apply_search_query();
                    return true;
                }
                // 搜索态导航只用 ↑/↓：j/k 让位给输入（否则含 j/k 的歌名敲不出来）。
                KeyCode::Up => {
                    self.search_nav(-1);
                    return true;
                }
                KeyCode::Down => {
                    self.search_nav(1);
                    return true;
                }
                KeyCode::Char(c) => {
                    self.search_query.push(c);
                    self.apply_search_query();
                    return true;
                }
                KeyCode::Enter => {
                    match self.search_target {
                        SearchTarget::Playlist => {
                            if let Some(sel) = self.playlist.selected_track() {
                                if self.filter_playlist().contains(&sel) {
                                    // 手动点选播放：压入 history。
                                    self.playlist.jump_to(sel);
                                    self.play_and_update_current(sel, config, true);
                                }
                            }
                        }
                        SearchTarget::Browser => {
                            self.handle_browser_enter(config);
                        }
                    }
                    return true;
                }
                _ => return true,
            }
        }

        // —— 封面浏览模式：Up/Down/j/k 移动、Enter 播放、PageUp/PageDown 翻页 ——
        // 置于搜索模式之后：搜索态优先吃键，封面浏览不与搜索输入抢键。
        if self.left_panel == LeftPanel::CoverBrowser && self.handle_cover_browser_key(key, config)
        {
            return true;
        }

        // —— 自定义键映射层（配置驱动，优先于下方硬编码默认键）——
        // KeyEvent → 键描述 → 反查 keymap：命中且为已知动作则执行并返回；
        // 未命中或动作未知则回退到原有硬编码默认键逻辑。
        if let Some(action) = self.keycode_to_action(&key, &config.keymap) {
            // 先复制出动作名，断开对 config 的不可变借用，便于下方可变借用
            let action = action.to_string();
            if self.execute_action(&action, config) {
                return true;
            }
            // 未知动作名：忽略该映射，继续走默认键
        }

        // 默认键只响应无 CTRL/ALT 修饰的字符：避免 Ctrl+D / Ctrl+Q 等组合键
        // 误触删除、退出等单键功能。keymap 层在上方先行匹配，用户显式配置的
        // 组合键（如 ctrl+p）不受影响。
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
                // Browser 时可聚焦；封面等展示面板不可聚焦（防焦点落入
                // 不可见面板后 Enter 播放来历不明曲目）。与 fx 口径一致。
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
            // CUE 分轨曲目：seek 目标经 clamp_cue_seek 钳制在本曲区间 [start, end] 内
            KeyCode::Left => {
                if let Some(engine) = &self.engine {
                    let new_pos = (engine.position() - 5.0).max(0.0);
                    engine.send(audio::AudioCmd::Seek(self.clamp_cue_seek(new_pos)));
                }
                return true;
            }
            KeyCode::Right => {
                if let Some(engine) = &self.engine {
                    let target = engine.position() + 5.0;
                    let new_pos = if self.current_item_is_cue() {
                        // CUE 的进度是整文件绝对秒数，不能用分轨时长钳制它。
                        self.clamp_cue_seek(target)
                    } else {
                        let dur = engine.duration();
                        if dur > 0.0 {
                            target.min(dur)
                        } else {
                            target
                        }
                    };
                    engine.send(audio::AudioCmd::Seek(new_pos));
                }
                return true;
            }
            // +/-：音量增减（全局）
            KeyCode::Char('+') | KeyCode::Char('=') => {
                self.volume_up();
                return true;
            }
            KeyCode::Char('-') => {
                self.volume_down();
                return true;
            }
            // a 键作用于浏览器当前条目：仅左侧面板为 Browser（浏览器可见）
            // 时响应——隐藏/封面态按 a 会把不可见面板的选中条目加入列表
            //（与 Tab 的「浏览器仅在可见时可聚焦」不变式同口径）。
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
            KeyCode::Char('t') => {
                self.action_cycle_theme(config);
                return true;
            }
            KeyCode::Char('x') => {
                // x：清空播放列表（两次确认，防误触）。
                if self.pending_clear {
                    self.clear_playlist();
                    self.pending_clear = false;
                    self.pending_clear_at = None;
                    let msg = self.i18n.t("msg.cleared").into_owned();
                    self.flash_message(&msg);
                } else if !self.playlist.is_empty() {
                    self.pending_clear = true;
                    self.pending_clear_at = Some(std::time::Instant::now());
                    let msg = self.i18n.t("msg.clear_confirm").into_owned();
                    self.flash_message(&msg);
                }
                return true;
            }
            KeyCode::Char('d') => {
                // d：删除选中的曲目（选中组头时忽略）。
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
                // ? = 关于/帮助。
                self.about_visible = !self.about_visible;
                return true;
            }
            KeyCode::Char('i') => {
                // 当前曲目属性弹窗：`i` 主键；Alt+Enter 为兼容既有使用习惯的别名。
                // （三平台考量：Windows 旧 conhost 的 Alt+Enter 被控制台截走切全屏、
                // macOS 终端 Option 组合受终端设置影响——普通键 i 保底恒可用。）
                self.properties_visible = !self.properties_visible;
                return true;
            }
            KeyCode::Enter if key.modifiers.contains(KeyModifiers::ALT) => {
                self.properties_visible = !self.properties_visible;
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
                KeyCode::Char('/') => {
                    self.search_mode = true;
                    self.search_target = SearchTarget::Browser;
                    self.search_query.clear();
                    // 进入搜索态后异步收集目录树（大目录按 `/` 不卡 UI），
                    // 收集期间维持一级列表，结果到达后关键字立即生效。
                    self.browser.begin_search();
                    self.search_async();
                }
                KeyCode::Enter => {
                    self.handle_browser_enter(config);
                }
                KeyCode::Backspace => {
                    // 异步返回上级目录（后台线程读，不卡 UI）。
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
                KeyCode::Char('/') => {
                    self.search_mode = true;
                    self.search_target = SearchTarget::Playlist;
                    self.search_query.clear();
                    self.jump_selected_to_filter_first();
                }
                KeyCode::Enter => {
                    // 先取出选中对象（clone），避免后续可变借用与 selected() 的
                    // 不可变借用冲突。
                    let selection = self.playlist.selected().cloned();
                    match selection {
                        Some(playlist::Selection::Track(i)) => {
                            // 手动点选播放：压入 history。
                            self.playlist.jump_to(i);
                            self.play_and_update_current(i, config, true);
                        }
                        Some(playlist::Selection::Album(a)) => {
                            self.playlist.toggle_album(&a);
                        }
                        None => {
                            if !self.playlist.is_empty() {
                                self.playlist.jump_to(0);
                                self.play_and_update_current(0, config, true);
                            }
                        }
                    }
                }
                // 仅浏览器可见时返回浏览器（与 Tab 同款守卫）：左面板
                // 隐藏/封面时不响应，避免焦点落进不可见面板（j/k 盲导航、
                // Enter 播不可见条目）。
                KeyCode::Backspace if self.left_panel == LeftPanel::Browser => {
                    self.focus = playlist::Panel::Browser;
                }
                _ => {}
            },
        }
        true
    }
}
