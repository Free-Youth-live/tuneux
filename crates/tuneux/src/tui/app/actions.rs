//! 列表与浏览器操作：清空、删除、加入播放列表、浏览器 Enter。
//!
//! 依赖 media / cue / playback，被 keys（handle_key）引用。

use std::path::PathBuf;

use crate::config::Config;
use crate::fs_browser;
use crate::playlist;
use tuneux_corex as audio;

use super::search::SearchTarget;
use super::App;

impl App {
    /// 清空播放列表（含停止播放、清空曲目元数据与歌词）。
    pub fn clear_playlist(&mut self) {
        self.scan_pool.reset();
        if let Some(engine) = &self.engine {
            engine.send(audio::AudioCmd::Stop);
        }
        self.playlist.clear();
        self.reset_current_track_state();
        // 清空后残留的二次确认状态一并复位（否则下次 x 仍处于"待确认"）。
        self.pending_clear = false;
        self.pending_clear_at = None;
    }

    /// 删除选中的曲目（若选中的是曲目）。
    ///
    /// 删除当前播放项时停止播放；列表清空时清空曲目元数据与歌词。
    /// 删除后重新计算预载目标，防止曲终切入已经从列表移除的曲目。
    pub fn remove_selected_track(&mut self, config: &Config) {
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

    /// 检查并移除失效路径：删掉文件已不存在的条目（`Ctrl+Y`）。
    ///
    /// 删的是当前播放项时停止播放；列表清空时清空曲目元数据。删除后重算
    /// 预载目标，防止曲终切入已移除的曲目。与 fx / max 的同名菜单项同一
    /// 行为、同一快捷键（008：同一操作，三个产品按同一个键）。
    ///
    /// 注意：外接盘未挂载时，盘上的曲目会被当作失效移除——这是用户主动
    /// 发起的命令，不做自动推断。
    pub fn remove_missing_paths(&mut self, config: &Config) {
        let mut removed = 0usize;
        for index in (0..self.playlist.len()).rev() {
            if self
                .playlist
                .items()
                .get(index)
                .is_some_and(|item| !item.path.exists())
            {
                let was_current = self.playlist.current_index() == Some(index);
                self.playlist.remove(index);
                if was_current {
                    if let Some(engine) = &self.engine {
                        engine.send(audio::AudioCmd::Stop);
                    }
                    self.reset_current_track_state();
                }
                removed += 1;
            }
        }
        if self.playlist.is_empty() {
            self.reset_current_track_state();
        }
        self.refresh_preload(config);
        if removed == 0 {
            let message = self.i18n.t("playlist.no_missing").into_owned();
            self.flash_message(&message);
        } else {
            let message = format!("{}：{removed}", self.i18n.t("playlist.missing_removed"));
            self.flash_message(&message);
        }
    }

    /// 清空「当前曲目」相关状态（元数据 / 路径 / 频谱 / 歌词 / 封面缓存），
    /// 供删除当前曲、清空列表等场景复用（与 fx 同名方法同源）。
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

    /// 把单个音频或视频路径加入列表，复用同名 CUE 展开与去重规则。
    fn add_media_path(&mut self, path: PathBuf, config: &mut Config) {
        let (expanded, skipped) = self.cue_items_for(&path);
        if skipped > 0 {
            self.flash_message(
                &self
                    .i18n
                    .t("msg.skipped_data")
                    .replace("{}", &skipped.to_string()),
            );
        }
        if !expanded.is_empty() {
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
    }

    /// 从 M3U 追加实际条目；相对路径按列表所在目录解析，嵌套列表与失效路径跳过。
    fn append_m3u(&mut self, path: &std::path::Path, config: &mut Config) -> Result<usize, String> {
        let paths = tuneux_mediax::m3u::read_paths(path)?;
        let before = self.playlist.len();
        for resolved in paths {
            self.add_media_path(resolved, config);
        }
        Ok(self.playlist.len() - before)
    }

    fn report_m3u_result(&mut self, result: Result<usize, String>) -> Option<usize> {
        match result {
            Ok(added) => {
                self.flash_message(&self.i18n.t("msg.added").replace("{}", &added.to_string()));
                Some(added)
            }
            Err(error) => {
                self.flash_message(&format!("{}：{error}", self.i18n.t("msg.load_fail")));
                None
            }
        }
    }

    /// 浏览器 Enter 打开 M3U / Ctrl+O：与显式载入命令一致，替换当前播放列表。
    ///
    /// 先读取并校验列表、再替换：读取失败（文件缺失/损坏）或解析结果为空时
    /// 保留原列表，避免「先清空再失败」把用户列表清掉。
    pub(super) fn replace_playlist_m3u(&mut self, path: &std::path::Path, config: &mut Config) {
        let paths = match tuneux_mediax::m3u::read_paths(path) {
            Ok(paths) if !paths.is_empty() => paths,
            Ok(_) => {
                let msg = self.i18n.t("msg.load_fail").into_owned();
                self.flash_message(&msg);
                return;
            }
            Err(error) => {
                self.flash_message(&format!("{}：{error}", self.i18n.t("msg.load_fail")));
                return;
            }
        };
        self.clear_playlist();
        for resolved in paths {
            self.add_media_path(resolved, config);
        }
        let added = self.playlist.len();
        self.report_m3u_result(Ok(added));
    }

    /// Ctrl+S：把当前列表保存到浏览器当前目录的 playlist.m3u。
    pub fn save_playlist_m3u(&mut self) {
        let path = self.browser.cwd().join("playlist.m3u");
        let mut paths = Vec::new();
        for item in self.playlist.items() {
            if !paths.contains(&item.path) {
                paths.push(item.path.clone());
            }
        }
        let (content, skipped) = tuneux_mediax::m3u::serialize_with_report(&paths);
        match std::fs::write(&path, content) {
            Ok(()) => {
                let mut message = self
                    .i18n
                    .t("msg.saved_m3u")
                    .replace("{}", &paths.len().to_string())
                    .replace("{}", &path.display().to_string());
                if skipped > 0 {
                    let suffix = self
                        .i18n
                        .t("msg.m3u_skipped")
                        .replace("{}", &skipped.to_string());
                    message = format!("{message}（{suffix}）");
                }
                self.flash_message(&message);
            }
            Err(error) => {
                self.flash_message(&format!("{}：{error}", self.i18n.t("msg.save_failed")));
            }
        }
    }

    /// Ctrl+O：载入浏览器当前目录的 playlist.m3u 并替换当前列表。
    pub fn load_playlist_m3u(&mut self, config: &mut Config) {
        let path = self.browser.cwd().join("playlist.m3u");
        self.replace_playlist_m3u(&path, config);
    }

    /// "a" 键：把浏览器当前选中条目加入播放列表（仅浏览器可见时响应，
    /// 可见性守卫在 keys.rs 的按键分派层）。
    ///
    /// 文件分支同步加入（单个文件，开销小）；目录分支经扫描池异步递归
    /// 加入，结果由主循环合入——空列表的自动首播由两分支各自触发。
    pub fn add_current_browser_to_playlist(&mut self, config: &mut Config) {
        let Some(entry) = self.browser.current() else {
            return;
        };
        match entry {
            fs_browser::Entry::File { path, .. } => {
                let was_empty = self.playlist.is_empty();
                let path = path.clone();
                if tuneux_commonx::fs_browser::is_m3u_file(&path) {
                    let result = self.append_m3u(&path, config);
                    let added = self.report_m3u_result(result);
                    if was_empty && added.is_some_and(|count| count > 0) {
                        let first = self.playlist.display_order().first().copied().unwrap_or(0);
                        self.playlist.set_selected(first);
                        self.play_and_update_current(first, config, true);
                    }
                    return;
                }
                // .cue 文件：按 FILE 引用展开分轨（cue+bin / cue+flac 镜像场景）。
                if fs_browser::is_cue_file(&path) {
                    let was_empty = self.playlist.is_empty();
                    match super::cue::cue_items_from_cue_file(&path) {
                        Some((items, skipped, _)) => {
                            if skipped > 0 {
                                self.last_error = Some(
                                    self.i18n
                                        .t("msg.skipped_data")
                                        .replace("{}", &skipped.to_string()),
                                );
                                self.last_error_at = Some(std::time::Instant::now());
                            }
                            if config.dedup_on_add {
                                self.playlist.add_many_dedup(items);
                            } else {
                                self.playlist.add_many(items);
                            }
                            if was_empty && !self.playlist.is_empty() {
                                // 空列表加入 .cue：自动首播（与文件分支/目录分支/
                                // 浏览器 Enter 三处口径一致）。
                                let first =
                                    self.playlist.display_order().first().copied().unwrap_or(0);
                                self.playlist.set_selected(first);
                                self.play_and_update_current(first, config, true);
                            }
                        }
                        None => {
                            self.last_error = Some(self.i18n.t("msg.cue_fail").into_owned());
                            self.last_error_at = Some(std::time::Instant::now());
                            return;
                        }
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
                // 整轨 + 同名 .cue → 展开为多首 CUE 曲目；否则按普通文件加入
                let (expanded, skipped) = self.cue_items_for(&path);
                if skipped > 0 {
                    self.flash_message(
                        &self
                            .i18n
                            .t("msg.skipped_data")
                            .replace("{}", &skipped.to_string()),
                    );
                }
                if !expanded.is_empty() {
                    // 按配置决定是否去重（CUE 分轨按 (path, cue.index) 判定唯一性）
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
                    // 播放/选中"专辑-曲序"排序后的第一首，而非插入序第 0 个。
                    // （预排序后二者通常相同；跨批次添加时仍以全局显示序为准。）
                    let first = self.playlist.display_order().first().copied().unwrap_or(0);
                    self.playlist.set_selected(first);
                    self.play_and_update_current(first, config, true);
                }
            }
            fs_browser::Entry::Dir { path, .. } => {
                // 异步递归加入：目录遍历、CUE 展开、逐文件元数据探测全在
                // 后台线程（重活不卡 UI），结果由主循环合入。
                let path = path.clone();
                self.add_dir_async(path);
            }
        }
    }

    /// 异步递归收集目录并构建播放列表条目（`a` 键加目录用）：
    /// 目录遍历、CUE 展开与逐文件元数据探测全在扫描池后台线程（重活
    /// 不卡 UI），结果经 ScanEvent 由主循环轮询批量合入。
    pub(crate) fn add_dir_async(&mut self, dir: PathBuf) {
        let msg = format!("{}：{}", self.i18n.t("msg.scan_dir"), dir.display());
        self.flash_message(&msg);
        self.scan_pool.submit(dir);
    }

    /// 异步收集当前目录树（浏览器搜索 `/` 用）：后台线程递归收集，
    /// 结果由主循环轮询后经 [`fs_browser::FsBrowser::apply_search_collected`]
    /// 提交；收集期间浏览器维持一级列表，已输入的关键字在结果到达后生效。
    pub(crate) fn search_async(&mut self) {
        let cwd = self.browser.cwd().to_path_buf();
        let gen = self.search_load_gen;
        self.search_load_gen = self.search_load_gen.wrapping_add(1);
        let tx = self.search_load_tx.clone();
        // 优雅降级：线程启动失败（极罕见）时提示而非 panic。
        if std::thread::Builder::new()
            .name("tuneux-search-load".to_string())
            .spawn(move || {
                let (entries, truncated) = crate::fs_browser::collect_recursive_entries(&cwd);
                let _ = tx.send((gen, entries, truncated));
            })
            .is_err()
        {
            let msg = self.i18n.t("msg.thread_fail").into_owned();
            self.flash_message(&msg);
        }
    }

    /// 异步导航到目录：后台线程读目录，结果由主循环轮询后 apply_loaded。
    /// 大目录/网络盘不再卡 UI；快速连续导航只应用最新一次（代次计数丢陈旧结果）。
    pub(crate) fn navigate_async(&mut self, target: &std::path::Path) {
        match self.browser.resolve_target(target) {
            Ok(resolved) => {
                let gen = self.dir_load_gen;
                self.dir_load_gen = self.dir_load_gen.wrapping_add(1);
                let tx = self.dir_load_tx.clone();
                // 优雅降级：线程启动失败（极罕见）时提示而非 panic。
                if std::thread::Builder::new()
                    .name("tuneux-dir-load".to_string())
                    .spawn(move || {
                        let result = crate::fs_browser::compute_entries(&resolved);
                        let _ = tx.send((gen, resolved, result));
                    })
                    .is_err()
                {
                    let msg = self.i18n.t("msg.thread_fail").into_owned();
                    self.flash_message(&msg);
                }
            }
            Err(e) => {
                self.flash_message(&e);
            }
        }
    }

    /// 浏览器 Enter：进入目录或播放文件（普通模式与搜索模式共用）。
    ///
    /// 搜索模式下定位到目标后自动退出搜索——用户搜索的目的就是快速
    /// 跳到某个文件/目录，找到后理应立即回到正常浏览。
    pub(crate) fn handle_browser_enter(&mut self, config: &mut Config) {
        let was_searching = self.search_mode && self.search_target == SearchTarget::Browser;
        if let Some(dir) = self.browser.selected_dir() {
            // 异步进入目录（后台线程读，不卡 UI）。
            self.navigate_async(&dir);
        } else if let Some(fs_browser::Entry::File { path, .. }) = self.browser.current() {
            let path = path.clone();
            if tuneux_commonx::fs_browser::is_m3u_file(&path) {
                self.replace_playlist_m3u(&path, config);
                if was_searching {
                    self.search_mode = false;
                    self.search_query.clear();
                    self.browser.end_search();
                }
                return;
            }
            // .cue 文件：按 FILE 引用展开分轨并播放第一轨（镜像场景入口）。
            if fs_browser::is_cue_file(&path) {
                match super::cue::cue_items_from_cue_file(&path) {
                    Some((items, skipped, audio_path)) => {
                        if skipped > 0 {
                            self.last_error = Some(
                                self.i18n
                                    .t("msg.skipped_data")
                                    .replace("{}", &skipped.to_string()),
                            );
                            self.last_error_at = Some(std::time::Instant::now());
                        }
                        // 记下第一轨起点：去重全命中时据此定位「第一曲」
                        //（CUE 同 path，不能只按 path 定位，否则命中任意分轨）。
                        let first_start_ms = items
                            .first()
                            .and_then(|it| it.cue.as_ref().map(|c| c.start_ms));
                        let start_idx = self.playlist.items().len();
                        if config.dedup_on_add {
                            self.playlist.add_many_dedup(items);
                        } else {
                            self.playlist.add_many(items);
                        }
                        // 播放首个加入的分轨；全部去重命中时按「path + 第一轨起点」定位。
                        let play_idx = if start_idx < self.playlist.items().len() {
                            start_idx
                        } else {
                            self.playlist
                                .items()
                                .iter()
                                .position(|it| {
                                    it.path == audio_path
                                        && first_start_ms.is_some_and(|ms| {
                                            it.cue.as_ref().map(|c| c.start_ms) == Some(ms)
                                        })
                                })
                                .unwrap_or(0)
                        };
                        self.playlist.jump_to(play_idx);
                        self.play_and_update_current(play_idx, config, true);
                    }
                    None => {
                        self.last_error = Some(self.i18n.t("msg.cue_fail").into_owned());
                        self.last_error_at = Some(std::time::Instant::now());
                    }
                }
                // .cue 文件处理完毕——搜索态要退（否则旧关键字残留、后续按键
                // 仍被搜索框吃掉），与函数末尾的退出块同口径。
                if was_searching {
                    self.search_mode = false;
                    self.search_query.clear();
                    self.browser.end_search();
                }
                return;
            }
            // 整轨 + 同名 .cue → 展开为多首 CUE 曲目，加入并播放本整轨第一曲。
            let (expanded, skipped) = self.cue_items_for(&path);
            if skipped > 0 {
                self.flash_message(
                    &self
                        .i18n
                        .t("msg.skipped_data")
                        .replace("{}", &skipped.to_string()),
                );
            }
            if !expanded.is_empty() {
                // 记下第一轨起点：去重全命中时据此定位「第一曲」（同 path 多分轨）。
                let first_start_ms = expanded
                    .first()
                    .and_then(|it| it.cue.as_ref().map(|c| c.start_ms));
                let start_idx = self.playlist.items().len();
                if config.dedup_on_add {
                    self.playlist.add_many_dedup(expanded);
                } else {
                    self.playlist.add_many(expanded);
                }
                // 播放首个加入的分轨；若全部去重命中，则按「path + 第一轨起点」定位。
                let play_idx = if start_idx < self.playlist.items().len() {
                    start_idx
                } else {
                    self.playlist
                        .items()
                        .iter()
                        .position(|it| {
                            it.path == path
                                && first_start_ms.is_some_and(|ms| {
                                    it.cue.as_ref().map(|c| c.start_ms) == Some(ms)
                                })
                        })
                        .unwrap_or(0)
                };
                self.playlist.jump_to(play_idx);
                self.play_and_update_current(play_idx, config, true);
            } else {
                let md = self.get_or_extract_metadata(&path);
                let item = playlist::PlaylistItem {
                    path: path.clone(),
                    album: md.album.clone(),
                    track_number: md.track_number,
                    cue: None,
                };
                // 按配置决定是否去重；去重命中时定位并立即播放（与 fx 同口径）。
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
                        self.play_and_update_current(idx, config, true);
                    }
                } else {
                    let new_idx = self.playlist.len() - 1;
                    // 手动点选播放：压入 history，使 p 键能回到点选前的曲目。
                    self.playlist.jump_to(new_idx);
                    self.play_and_update_current(new_idx, config, true);
                }
            }
        }
        // 搜索模式下定位到目标后退出搜索
        if was_searching {
            self.search_mode = false;
            self.search_query.clear();
            self.browser.end_search();
        }
    }
}
