//! 文件/文件夹选择弹窗的状态与键盘处理；绘制在 `render/popup.rs`。

use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use tuneux_commonx::file_picker::{FilePicker, FilePickerMode, FilePickerSelection};

use super::App;
use crate::config::Config;

pub(crate) const VISIBLE_ROWS: usize = 12;

impl App {
    pub(super) fn open_file_picker(&mut self, mode: FilePickerMode, replace: bool) {
        let initial = self.browser.cwd().to_path_buf();
        self.file_picker = Some(FilePicker::open(
            &initial,
            mode,
            crate::fs_browser::browser_config(),
        ));
        self.file_picker_replace = replace;
        self.file_picker_path_edit = false;
        self.menu_active = false;
        self.menu_dropdown = false;
        self.menu_sub = None;
    }

    pub(super) fn handle_file_picker_key(&mut self, key: KeyEvent, config: &mut Config) -> bool {
        let Some(picker) = self.file_picker.as_mut() else {
            return false;
        };
        if self.file_picker_path_edit {
            match key.code {
                KeyCode::Esc => self.file_picker_path_edit = false,
                KeyCode::Enter => {
                    picker.submit_path();
                    self.file_picker_path_edit = false;
                }
                KeyCode::Backspace => {
                    let mut path = picker.path_input().to_string();
                    path.pop();
                    picker.set_path_input(&path);
                }
                KeyCode::Char(c)
                    if !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    let mut path = picker.path_input().to_string();
                    path.push(c);
                    picker.set_path_input(&path);
                }
                _ => {}
            }
            return true;
        }

        let count = picker.entries().len();
        match key.code {
            KeyCode::Esc => {
                config.last_dir = Some(picker.cwd().to_path_buf());
                self.file_picker = None;
            }
            KeyCode::Char('p') => self.file_picker_path_edit = true,
            KeyCode::Backspace => {
                picker.go_up();
            }
            KeyCode::Up | KeyCode::Char('k') => {
                let next = picker.selected().saturating_sub(1);
                picker.select(next);
                picker.center_on_selected(VISIBLE_ROWS);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                let next = (picker.selected() + 1).min(count.saturating_sub(1));
                picker.select(next);
                picker.center_on_selected(VISIBLE_ROWS);
            }
            KeyCode::Home => {
                picker.select(0);
                picker.center_on_selected(VISIBLE_ROWS);
            }
            KeyCode::End => {
                picker.select(count.saturating_sub(1));
                picker.center_on_selected(VISIBLE_ROWS);
            }
            KeyCode::PageUp => {
                let next = picker.selected().saturating_sub(VISIBLE_ROWS);
                picker.select(next);
                picker.center_on_selected(VISIBLE_ROWS);
            }
            KeyCode::PageDown => {
                let next = (picker.selected() + VISIBLE_ROWS).min(count.saturating_sub(1));
                picker.select(next);
                picker.center_on_selected(VISIBLE_ROWS);
            }
            KeyCode::Char('a') if key.modifiers.intersects(KeyModifiers::CONTROL) => {
                picker.select_all_files();
            }
            KeyCode::Char(' ') => {
                picker.toggle_entry(picker.selected());
            }
            KeyCode::Enter if !picker.enter_entry(picker.selected()) => {
                if picker.confirm().is_none() {
                    picker.toggle_entry(picker.selected());
                }
                if let Some(selection) = picker.confirm() {
                    self.file_picker = None;
                    let replace = self.file_picker_replace;
                    self.apply_file_picker_selection(selection, config, replace);
                }
            }
            _ => {}
        }
        true
    }

    fn apply_file_picker_selection(
        &mut self,
        selection: FilePickerSelection,
        config: &mut Config,
        replace: bool,
    ) {
        match selection {
            FilePickerSelection::Files(paths) => {
                let total = paths.len();
                let parent = paths
                    .first()
                    .and_then(|path| path.parent().map(std::path::Path::to_path_buf));
                let playable: Vec<PathBuf> = paths
                    .into_iter()
                    .filter(|path| tuneux_mediax::m3u::is_playlist_source_path(path))
                    .collect();
                if playable.is_empty() {
                    let message = self.i18n.t("msg.not_audio").into_owned();
                    self.flash_message(&message);
                    return;
                }
                if replace {
                    let has_valid = playable.iter().any(|path| {
                        if tuneux_commonx::fs_browser::is_m3u_file(path) {
                            tuneux_mediax::m3u::read_paths(path)
                                .is_ok_and(|items| !items.is_empty())
                        } else {
                            !self.cue_items_for(path).0.is_empty()
                        }
                    });
                    if !has_valid {
                        let message = self.i18n.t("msg.not_audio").into_owned();
                        self.flash_message(&message);
                        return;
                    }
                    self.reset_for_open(config);
                }
                if let Some(parent) = parent {
                    config.last_dir = Some(parent.to_path_buf());
                }
                for path in &playable {
                    self.remember_recent_file(path, config);
                }
                let submitted = playable.len();
                for path in playable {
                    self.scan_pool.submit(path);
                }
                let skipped = total - submitted;
                self.flash_message(&format!(
                    "{}：{submitted}，{}：{skipped}",
                    self.i18n.t("msg.picker_files_submitted"),
                    self.i18n.t("picker.skipped")
                ));
            }
            FilePickerSelection::Folder(path) => {
                config.last_dir = Some(path.clone());
                if replace {
                    self.reset_for_open(config);
                }
                self.add_dir_async(path, config);
            }
        }
    }

    pub(super) fn activate_file_picker_mouse(
        &mut self,
        index: usize,
        double_click: bool,
        config: &mut Config,
    ) {
        let Some(picker) = self.file_picker.as_mut() else {
            return;
        };
        if index >= picker.entries().len() {
            return;
        }
        picker.select(index);
        let is_dir = picker
            .entries()
            .get(index)
            .is_some_and(|entry| entry.is_dir());
        if is_dir {
            if double_click {
                picker.enter_entry(index);
            }
            return;
        }
        if double_click {
            picker.clear_selection();
            picker.toggle_entry(index);
            if let Some(selection) = picker.confirm() {
                self.file_picker = None;
                let replace = self.file_picker_replace;
                self.apply_file_picker_selection(selection, config, replace);
            }
        } else {
            picker.toggle_entry(index);
        }
    }

    fn reset_playlist_runtime(&mut self, config: &Config) {
        self.scan_pool.reset();
        if let Some(engine) = &self.engine {
            engine.send(tuneux_corex::AudioCmd::Stop);
        }
        self.reset_current_track_state();
        self.playlist = crate::playlist::Playlist::new();
        self.playlist.set_view(config.playlist_view);
        self.playlist_sources.clear();
        self.pending_clear = false;
        self.pending_clear_at = None;
    }

    fn reset_for_open(&mut self, config: &Config) {
        self.open_rollback = Some(super::OpenRollback {
            playlist: self.playlist.clone(),
            sources: self.playlist_sources.clone(),
            current_path: self.current_path.clone(),
            current_metadata: self.current_metadata.clone(),
        });
        self.reset_playlist_runtime(config);
    }

    pub(crate) fn finish_open_if_idle(&mut self) {
        if !self.scan_pool.is_idle() || self.open_rollback.is_none() {
            return;
        }
        if self.playlist.is_empty() {
            if let Some(rollback) = self.open_rollback.take() {
                self.playlist = rollback.playlist;
                self.playlist_sources = rollback.sources;
                self.current_path = rollback.current_path;
                self.current_metadata = rollback.current_metadata;
                let message = self.i18n.t("msg.not_audio").into_owned();
                self.flash_message(&message);
            }
        } else {
            self.open_rollback = None;
        }
    }

    pub(super) fn remember_recent_file(&mut self, path: &std::path::Path, config: &mut Config) {
        tuneux_commonx::recent::push_recent(&mut config.recent_files, path.to_path_buf());
        crate::config::save(config);
    }

    pub(super) fn remember_recent_folder(&mut self, path: &std::path::Path, config: &mut Config) {
        tuneux_commonx::recent::push_recent(&mut config.recent_folders, path.to_path_buf());
        crate::config::save(config);
    }

    fn remember_recent_playlist(&mut self, name: &str, config: &mut Config) {
        config
            .recent_playlist_names
            .retain(|existing| existing != name);
        config.recent_playlist_names.insert(0, name.to_string());
        config
            .recent_playlist_names
            .truncate(tuneux_commonx::recent::RECENT_LIMIT);
        crate::config::save(config);
    }

    pub(super) fn open_menu_dialog(
        &mut self,
        kind: super::menu_dialog::MenuDialogKind,
        input: impl Into<String>,
    ) {
        self.menu_dialog = Some(super::menu_dialog::MenuDialog::new(kind, input));
        self.menu_active = false;
        self.menu_dropdown = false;
        self.menu_sub = None;
    }

    pub(crate) fn ordered_playlists(&self, config: &Config) -> Vec<(String, usize)> {
        let mut playlists = Vec::new();
        for name in &config.recent_playlist_names {
            if let Some((index, list)) = self
                .playlist_state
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
        for (index, list) in self.playlist_state.lists.iter().enumerate() {
            if !playlists.iter().any(|(_, existing)| *existing == index) {
                playlists.push((list.name.clone(), index));
            }
        }
        playlists
    }

    pub(super) fn handle_menu_dialog_key(&mut self, key: KeyEvent, config: &mut Config) -> bool {
        let files = config.recent_files.clone();
        let folders = config.recent_folders.clone();
        let playlists = self.ordered_playlists(config);
        let Some(dialog) = self.menu_dialog.as_mut() else {
            return false;
        };
        let count = playlists.len();
        let outcome = dialog.handle_key(key, &files, &folders, count);
        match outcome {
            super::menu_dialog::MenuDialogOutcome::Pending => {}
            super::menu_dialog::MenuDialogOutcome::Closed => self.menu_dialog = None,
            super::menu_dialog::MenuDialogOutcome::Selected(selection) => {
                self.menu_dialog = None;
                match selection {
                    super::menu_dialog::MenuDialogSelection::Playlist(index) => {
                        if let Some((_, actual)) = playlists.get(index) {
                            self.switch_playlist(*actual, config);
                        }
                    }
                    other => self.apply_menu_dialog_selection(other, config),
                }
            }
        }
        true
    }

    fn apply_menu_dialog_selection(
        &mut self,
        selection: super::menu_dialog::MenuDialogSelection,
        config: &mut Config,
    ) {
        match selection {
            super::menu_dialog::MenuDialogSelection::File(path) => {
                if path.exists() {
                    self.apply_file_picker_selection(
                        FilePickerSelection::Files(vec![path]),
                        config,
                        false,
                    );
                } else {
                    let message = self.i18n.t("msg.load_fail").into_owned();
                    self.flash_message(&message);
                }
            }
            super::menu_dialog::MenuDialogSelection::Folder(path) => {
                if path.exists() {
                    self.apply_file_picker_selection(
                        FilePickerSelection::Folder(path),
                        config,
                        false,
                    );
                } else {
                    let message = self.i18n.t("msg.load_fail").into_owned();
                    self.flash_message(&message);
                }
            }
            super::menu_dialog::MenuDialogSelection::Playlist(index) => {
                self.switch_playlist(index, config);
            }
            super::menu_dialog::MenuDialogSelection::Rename(name) => {
                self.rename_playlist(&name, config);
            }
        }
    }

    pub(super) fn activate_menu_dialog_mouse(&mut self, index: usize, config: &mut Config) {
        let Some(dialog) = self.menu_dialog.as_mut() else {
            return;
        };
        dialog.selected = index;
        let _ =
            self.handle_menu_dialog_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), config);
    }

    pub(super) fn menu_dialog_scroll(&mut self, direction: i32, config: &Config) {
        let count = match self.menu_dialog.as_ref().map(|dialog| dialog.kind) {
            Some(super::menu_dialog::MenuDialogKind::RecentFiles) => config.recent_files.len(),
            Some(super::menu_dialog::MenuDialogKind::RecentFolders) => config.recent_folders.len(),
            Some(_) => self.ordered_playlists(config).len(),
            None => return,
        };
        let Some(dialog) = self.menu_dialog.as_mut() else {
            return;
        };
        dialog.selected = if direction < 0 {
            dialog.selected.saturating_sub(3)
        } else {
            (dialog.selected + 3).min(count.saturating_sub(1))
        };
    }

    pub(super) fn new_playlist(&mut self, config: &mut Config) {
        tuneux_commonx::confirm::cancel(&mut self.pending_delete_playlist_at);
        self.save_playlist_to_state();
        let mut number = self.playlist_state.lists.len() + 1;
        let name = loop {
            let candidate = self
                .i18n
                .t("playlist.default_name")
                .replace("{}", &number.to_string());
            if self
                .playlist_state
                .lists
                .iter()
                .any(|list| list.name == candidate)
            {
                number += 1;
            } else {
                break candidate;
            }
        };
        self.playlist_state.lists.push(tuneux_mediax::SavedList {
            name: name.clone(),
            ..tuneux_mediax::SavedList::default()
        });
        self.playlist_state.active = self.playlist_state.lists.len() - 1;
        self.reset_playlist_runtime(config);
        self.remember_recent_playlist(&name, config);
        let _ = crate::config::save_playlist_state(&self.playlist_state);
        self.flash_message(&format!("{}：{name}", self.i18n.t("playlist.created")));
    }

    /// 切换到列表 `index`：先把当前列表的运行态存回，再载入目标列表。
    pub(super) fn switch_playlist(&mut self, index: usize, config: &mut Config) {
        self.save_playlist_to_state();
        tuneux_commonx::confirm::cancel(&mut self.pending_delete_playlist_at);
        self.load_playlist(index, config);
    }

    /// 载入列表 `index` 为当前列表（不先把运行态存回旧列表）。
    ///
    /// 与 [`Self::switch_playlist`] 的区别只有一个「保存」：删除列表后调用——
    /// 被删列表的运行态不该存进任何地方，而此时活动下标已指向相邻列表。
    fn load_playlist(&mut self, index: usize, config: &mut Config) {
        let Some(list) = self.playlist_state.lists.get(index).cloned() else {
            return;
        };
        self.playlist_state.active = index;
        self.reset_playlist_runtime(config);
        self.playlist.add_many(list.items.clone());
        self.playlist.set_shuffle_mode(list.shuffle_mode());
        self.playlist_sources = list.source_dirs.clone();
        self.current_path = list.current.clone().filter(|path| path.exists());
        if let Some(path) = &self.current_path {
            let selected = self.playlist.items().iter().position(|item| {
                &item.path == path && item.cue.as_ref().map(|cue| cue.index) == list.current_cue
            });
            if let Some(selected) = selected {
                self.playlist.set_current(selected);
                self.playlist.set_selected(selected);
            }
        }
        self.remember_recent_playlist(&list.name, config);
        let _ = crate::config::save_playlist_state(&self.playlist_state);
        self.flash_message(&format!(
            "{}：{}",
            self.i18n.t("playlist.switched"),
            list.name
        ));
    }

    /// 复制当前播放列表：先把运行态存回（复制的是最新内容），副本名加序号、
    /// 插在原列表之后；**不切换**（切不切到副本由用户在「最近播放列表」里选）。
    pub(super) fn duplicate_playlist(&mut self) {
        tuneux_commonx::confirm::cancel(&mut self.pending_delete_playlist_at);
        self.save_playlist_to_state();
        let active = self.playlist_state.active;
        let Some(copy) = self.playlist_state.duplicate_list(active) else {
            return;
        };
        let name = self
            .playlist_state
            .lists
            .get(copy)
            .map(|list| list.name.clone())
            .unwrap_or_default();
        let _ = crate::config::save_playlist_state(&self.playlist_state);
        self.flash_message(&format!("{}：{name}", self.i18n.t("playlist.duplicated")));
    }

    /// 删除当前播放列表：两次确认（5 秒内再次执行才删，与 `x` 清空同口径）；
    /// 至少保留一个。删的是正在播放的列表时播放随之停止（载入相邻列表会重置
    /// 运行态），之后切到前一个列表（原是第一个则切到新的第一个）。
    pub(super) fn delete_playlist(&mut self, config: &mut Config) {
        if self.playlist_state.lists.len() <= 1 {
            tuneux_commonx::confirm::cancel(&mut self.pending_delete_playlist_at);
            let message = self.i18n.t("playlist.last_list").into_owned();
            self.flash_message(&message);
            return;
        }
        let step = tuneux_commonx::confirm::two_step(
            &mut self.pending_delete_playlist_at,
            std::time::Instant::now(),
        );
        if step == tuneux_commonx::confirm::ConfirmStep::Armed {
            let message = self.i18n.t("msg.delete_playlist_confirm").into_owned();
            self.flash_message(&message);
            return;
        }
        let active = self.playlist_state.active;
        let name = self
            .playlist_state
            .lists
            .get(active)
            .map(|list| list.name.clone())
            .unwrap_or_default();
        // 不保存被删列表的运行态：remove_list 之后活动下标已指向相邻列表。
        if !self.playlist_state.remove_list(active) {
            return;
        }
        self.load_playlist(self.playlist_state.active, config);
        let message = format!("{}：{name}", self.i18n.t("playlist.deleted"));
        self.flash_message(&message);
    }

    pub(super) fn rename_playlist(&mut self, name: &str, config: &mut Config) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        tuneux_commonx::confirm::cancel(&mut self.pending_delete_playlist_at);
        let active = self.playlist_state.active;
        if self
            .playlist_state
            .lists
            .iter()
            .enumerate()
            .any(|(index, list)| index != active && list.name == name)
        {
            let message = self.i18n.t("playlist.duplicate_name").into_owned();
            self.flash_message(&message);
            return;
        }
        self.save_playlist_to_state();
        if let Some(list) = self.playlist_state.lists.get_mut(active) {
            list.name = name.to_string();
        }
        self.remember_recent_playlist(name, config);
        let _ = crate::config::save_playlist_state(&self.playlist_state);
        self.flash_message(&format!("{}：{name}", self.i18n.t("playlist.renamed")));
    }

    pub(super) fn rescan_playlist_sources(&mut self) {
        let sources = self.playlist_sources.clone();
        if sources.is_empty() {
            let message = self.i18n.t("playlist.no_sources").into_owned();
            self.flash_message(&message);
            return;
        }
        for path in sources {
            self.scan_pool.submit(path);
        }
        self.flash_message(&format!(
            "{}：{}",
            self.i18n.t("playlist.rescan_started"),
            self.playlist_sources.len()
        ));
    }

    pub(super) fn remove_missing_paths(&mut self, config: &Config) {
        let mut removed = 0;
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
                        engine.send(tuneux_corex::AudioCmd::Stop);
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
            self.flash_message(&format!(
                "{}：{removed}",
                self.i18n.t("playlist.missing_removed")
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let id = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("tuneux-fx-picker-{}-{id}", std::process::id()));
            std::fs::create_dir_all(&path).expect("建临时目录");
            std::fs::write(path.join("a.flac"), b"a").expect("建音频占位");
            std::fs::write(path.join("b.flac"), b"b").expect("建音频占位");
            std::fs::write(path.join("cover.jpg"), b"cover").expect("建非音频");
            Self(path)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    #[test]
    fn cancel_keeps_playlist_and_submit_uses_background_scan() {
        let dir = TestDir::new();
        let mut config = Config::default();
        let mut app = App::new_without_audio(&config);
        app.browser.navigate_to(&dir.0);
        let before = app.playlist.len();

        app.open_file_picker(FilePickerMode::Files, false);
        app.handle_key(key(KeyCode::Esc, KeyModifiers::NONE), &mut config);
        assert!(app.file_picker.is_none());
        assert_eq!(app.playlist.len(), before);

        app.open_file_picker(FilePickerMode::Files, false);
        app.handle_key(key(KeyCode::Char('a'), KeyModifiers::CONTROL), &mut config);
        assert_eq!(
            app.file_picker.as_ref().expect("选择器").selection_count(),
            3,
            "全选应保留全部可见文件，提交时再过滤"
        );
        app.handle_key(key(KeyCode::Enter, KeyModifiers::NONE), &mut config);
        assert!(app.file_picker.is_none());
        // 不在这里断言 scan_pool.pending() > 0：扫描在后台线程进行，小目录
        // 可能在断言前就扫完并归还计数（全量测试机器负载高时更易发生），
        // 属线程调度竞态。提交是否成功由下面的结果提示与 last_dir 断言覆盖。
        let message = app.last_error.as_deref().expect("提交结果提示");
        assert!(
            message.contains("：2") && message.contains("：1"),
            "{message}"
        );
        assert_eq!(
            config.last_dir,
            Some(dir.0.canonicalize().expect("规范化路径"))
        );
    }

    #[test]
    fn invalid_replace_keeps_existing_playlist() {
        let dir = TestDir::new();
        let mut config = Config::default();
        let mut app = App::new_without_audio(&config);
        app.playlist.add(crate::playlist::PlaylistItem {
            path: dir.0.join("a.flac"),
            album: None,
            track_number: None,
            cue: None,
        });
        let before = app.playlist.len();
        app.apply_file_picker_selection(
            FilePickerSelection::Files(vec![dir.0.join("cover.jpg")]),
            &mut config,
            true,
        );
        assert_eq!(app.playlist.len(), before, "无效输入不得清空原列表");
        assert_eq!(app.scan_pool.pending(), 0, "无效输入不得启动扫描");
    }

    #[test]
    fn invalid_playlists_keep_existing_playlist() {
        let dir = TestDir::new();
        let mut config = Config::default();
        let mut app = App::new_without_audio(&config);
        app.playlist.add(crate::playlist::PlaylistItem {
            path: dir.0.join("a.flac"),
            album: None,
            track_number: None,
            cue: None,
        });
        let before = app.playlist.len();
        for name in ["invalid.m3u", "invalid.m3u8", "invalid.cue"] {
            std::fs::write(dir.0.join(name), "not a valid playlist").unwrap();
            app.apply_file_picker_selection(
                FilePickerSelection::Files(vec![dir.0.join(name)]),
                &mut config,
                true,
            );
            assert_eq!(app.playlist.len(), before, "{name} 无效时不得清空原列表");
            assert_eq!(app.scan_pool.pending(), 0, "{name} 无效时不得启动扫描");
        }
    }

    /// 弹窗必须在「内置藏青 + 每套随包皮肤」下都能正确渲染。
    ///
    /// 列表区至少要有一条条目：当前行高亮（菜单底色 / 字色）只在有条目时
    /// 才画得出来。弹窗初始目录取自浏览器当前目录，而浏览器默认落在用户
    /// 主目录下的音乐目录——该目录在**任何**系统上都可能是空的或不存在
    ///（全新安装、CI runner、无主目录的账户），此时断言会去比一行提示文字
    /// 的底色而误报。故先把浏览器导航到确定含音频文件的临时目录，不依赖
    /// 运行机器的主目录布局（Windows / macOS / Linux 一致）。
    #[test]
    fn popup_renders_with_every_bundled_palette() {
        let dir = TestDir::new();
        let config = Config::default();
        let mut app = App::new_without_audio(&config);
        assert!(app.browser.navigate_to(&dir.0), "浏览器应能进入测试目录");
        app.open_file_picker(FilePickerMode::Files, false);
        let count = app.skins.len() + 1;
        assert!(count >= 2, "至少应包含内置藏青和随包皮肤");
        // 当前行必须真实存在：没有条目时 (6, 6) 落在提示行上，断言失去意义。
        let has_current_row = app
            .file_picker
            .as_ref()
            .is_some_and(|picker| !picker.entries().is_empty());
        assert!(has_current_row, "弹窗列表需至少一条条目，当前行高亮才存在");
        for index in 0..count {
            let palette = if index == 0 {
                crate::tui::theme::Palette::default()
            } else {
                app.skins[index - 1].palette
            };
            app.skin = Some(palette);
            let backend = ratatui::backend::TestBackend::new(100, 24);
            let mut terminal = ratatui::Terminal::new(backend).expect("测试终端");
            terminal
                .draw(|frame| {
                    crate::tui::render::draw(
                        frame,
                        &mut app,
                        &config,
                        &[],
                        std::time::Duration::ZERO,
                    )
                })
                .expect("绘制选择器");
            let buffer = terminal.backend().buffer();
            let expected_corner = match palette.border_type {
                ratatui::widgets::BorderType::Double => "╔",
                _ => "┌",
            };
            assert_eq!(buffer[(4, 3)].symbol(), expected_corner);
            let expected_palette = palette.for_terminal(tuneux_displayx::env_truecolor());
            if let (Some(bg), Some(fg)) = (expected_palette.menu_bg, expected_palette.menu_fg) {
                assert_eq!(buffer[(6, 6)].bg, bg, "皮肤 {index} 当前行底色");
                assert_eq!(buffer[(6, 6)].fg, fg, "皮肤 {index} 当前行文字色");
            }
        }
    }

    /// Ctrl+Y：检查并移除失效路径——文件不存在的条目被移除、存在的保留；
    /// 快捷键与基础版同一个（008）。
    #[test]
    fn ctrl_y_removes_missing_paths() {
        let dir = TestDir::new();
        let alive = dir.0.join("alive.flac");
        std::fs::File::create(&alive).expect("建存活文件");
        let track = |path: PathBuf| crate::playlist::PlaylistItem {
            path,
            album: None,
            track_number: None,
            cue: None,
        };
        let mut config = Config::default();
        let mut app = App::new_without_audio(&config);
        app.playlist.add(track(dir.0.join("gone.flac")));
        app.playlist.add(track(alive.clone()));
        let ctrl_y = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL);
        assert!(app.handle_key(ctrl_y, &mut config));
        assert_eq!(app.playlist.len(), 1);
        assert_eq!(app.playlist.items()[0].path, alive);
        assert!(app.handle_key(ctrl_y, &mut config));
        assert_eq!(app.playlist.len(), 1, "没有失效路径时不动列表");
    }

    /// 复制列表：副本名加序号、条目随副本、不切换。删除列表：两次确认才删、
    /// 活动列表落到前一个、被删列表的条目不会串进相邻列表；只剩一个时拒绝。
    #[test]
    fn duplicate_and_delete_playlist_follow_two_step_confirm() {
        let dir = TestDir::new();
        let mut config = Config::default();
        let mut app = App::new_without_audio(&config);
        let list = |name: &str| tuneux_mediax::SavedList {
            name: name.to_string(),
            ..tuneux_mediax::SavedList::default()
        };
        app.playlist_state = crate::config::PlaylistState {
            lists: vec![list("默认"), list("乙")],
            active: 1,
            ..crate::config::PlaylistState::default()
        };
        app.load_playlist(1, &mut config);
        app.playlist.add(crate::playlist::PlaylistItem {
            path: dir.0.join("b.flac"),
            album: None,
            track_number: None,
            cue: None,
        });
        let names = |app: &App| -> Vec<String> {
            app.playlist_state
                .lists
                .iter()
                .map(|list| list.name.clone())
                .collect()
        };

        // 复制：活动列表「乙」→ 副本「乙 (2)」插在它之后；条目随副本；不切换。
        app.duplicate_playlist();
        assert_eq!(names(&app), vec!["默认", "乙", "乙 (2)"]);
        assert_eq!(app.playlist_state.active, 1, "复制后不切换");
        assert_eq!(app.playlist_state.lists[2].items.len(), 1, "条目随副本");

        // 删除第一次：只布防，列表不变。
        app.delete_playlist(&mut config);
        assert_eq!(app.playlist_state.lists.len(), 3, "第一次只布防");
        assert!(app.pending_delete_playlist_at.is_some());

        // 第二次（窗口内）：确认删除；活动落到前一个「默认」。
        app.delete_playlist(&mut config);
        assert_eq!(names(&app), vec!["默认", "乙 (2)"]);
        assert_eq!(app.playlist_state.active, 0);
        assert!(
            app.playlist.is_empty(),
            "载入「默认」后运行态是它自己的（空）"
        );
        assert_eq!(
            app.playlist_state.lists[0].items.len(),
            0,
            "被删列表的条目不得串进相邻列表"
        );
        assert_eq!(app.playlist_state.lists[1].items.len(), 1);
        assert!(app.pending_delete_playlist_at.is_none(), "确认后布防清除");

        // 切换会取消布防：布防后切到别的列表，再删只算第一次。
        app.switch_playlist(1, &mut config);
        app.delete_playlist(&mut config);
        app.switch_playlist(0, &mut config);
        app.delete_playlist(&mut config);
        assert_eq!(app.playlist_state.lists.len(), 2, "切换后布防失效");
        assert!(app.pending_delete_playlist_at.is_some());

        // 只剩一个：拒绝，且不进入布防。
        app.switch_playlist(1, &mut config);
        app.delete_playlist(&mut config);
        assert_eq!(
            names(&app),
            vec!["默认", "乙 (2)"],
            "删除当前列表「乙 (2)」需两次确认"
        );
        app.delete_playlist(&mut config);
        assert_eq!(names(&app), vec!["默认"], "第二次确认后删除");
        app.delete_playlist(&mut config);
        app.delete_playlist(&mut config);
        assert_eq!(names(&app), vec!["默认"], "只剩一个时拒绝删除");
        assert!(app.pending_delete_playlist_at.is_none());
    }

    #[test]
    fn playlist_management_preserves_slots_and_actions_change_state() {
        let dir = TestDir::new();
        let mut config = Config::default();
        let mut app = App::new_without_audio(&config);
        app.playlist_state = crate::config::PlaylistState {
            lists: vec![tuneux_mediax::SavedList {
                name: "默认".to_string(),
                ..tuneux_mediax::SavedList::default()
            }],
            active: 0,
            ..crate::config::PlaylistState::default()
        };
        app.playlist.clear();
        app.new_playlist(&mut config);
        assert_eq!(app.playlist_state.lists.len(), 2);
        assert_eq!(app.playlist_state.active, 1);
        assert!(app.playlist.is_empty());
        app.playlist.add(crate::playlist::PlaylistItem {
            path: dir.0.join("a.flac"),
            album: None,
            track_number: None,
            cue: None,
        });
        app.switch_playlist(0, &mut config);
        assert_eq!(app.playlist_state.active, 0);
        assert!(app.playlist.is_empty());
        app.switch_playlist(1, &mut config);
        assert_eq!(app.playlist.len(), 1);
        app.rename_playlist("测试列表", &mut config);
        assert_eq!(app.playlist_state.lists[1].name, "测试列表");
        app.rename_playlist("默认", &mut config);
        assert_eq!(
            app.playlist_state.lists[1].name, "测试列表",
            "重名不得覆盖原列表名"
        );
        config.recent_playlist_names = vec!["测试列表".to_string()];
        assert_eq!(app.ordered_playlists(&config)[0].1, 1);

        app.playlist_sources = vec![dir.0.clone()];
        app.rescan_playlist_sources();
        // 扫描是否已启动，以确定性的副作用（「开始重新扫描」提示）为准，
        // 不看 scan_pool.pending()：后台线程可能在本断言前就扫完小目录并
        // 归还计数，全量测试时负载高会稳定撞上——那是调度竞态，不是缺陷。
        assert!(
            app.last_error
                .as_deref()
                .is_some_and(|m| m.contains(&app.i18n.t("playlist.rescan_started").into_owned())),
            "重新扫描应给出已启动提示"
        );
        app.playlist.add(crate::playlist::PlaylistItem {
            path: dir.0.join("missing.flac"),
            album: None,
            track_number: None,
            cue: None,
        });
        app.remove_missing_paths(&config);
        assert_eq!(app.playlist.len(), 1);
        assert!(app.playlist.items().iter().all(|item| item.path.exists()));
    }

    #[test]
    fn menu_dialogs_render_with_every_bundled_palette() {
        let mut config = Config::default();
        let mut app = App::new_without_audio(&config);
        app.new_playlist(&mut config);
        let count = app.skins.len() + 1;
        assert!(count >= 2, "至少应包含内置藏青和随包皮肤");
        for index in 0..count {
            let palette = if index == 0 {
                crate::tui::theme::Palette::default()
            } else {
                app.skins[index - 1].palette
            };
            app.skin = Some(palette);
            for rename in [true, false] {
                app.open_menu_dialog(
                    if rename {
                        super::super::menu_dialog::MenuDialogKind::RenamePlaylist
                    } else {
                        super::super::menu_dialog::MenuDialogKind::RecentPlaylists
                    },
                    "名称",
                );
                let backend = ratatui::backend::TestBackend::new(100, 24);
                let mut terminal = ratatui::Terminal::new(backend).expect("测试终端");
                terminal
                    .draw(|frame| {
                        crate::tui::render::draw(
                            frame,
                            &mut app,
                            &config,
                            &[],
                            std::time::Duration::ZERO,
                        )
                    })
                    .expect("绘制管理弹窗");
                let expected = match palette.border_type {
                    ratatui::widgets::BorderType::Double => "╔",
                    _ => "┌",
                };
                assert_eq!(terminal.backend().buffer()[(4, 3)].symbol(), expected);
            }
        }
    }
}
