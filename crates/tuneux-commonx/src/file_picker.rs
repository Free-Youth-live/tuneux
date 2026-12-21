//! 文件与文件夹选择的共享状态：目录导航、路径输入和多选集合。
//!
//! 本模块不依赖 UI，也不判断媒体能否播放。产品层负责绘制、键鼠事件以及
//! 播放列表准入；浏览器仍显示目录内全部文件。

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::fs_browser::{Entry, FsBrowser, FsBrowserConfig};

/// 文件选择模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilePickerMode {
    /// 选择零个或多个文件。
    Files,
    /// 选择当前目录。
    Folder,
}

/// 确认选择后的路径载荷。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilePickerSelection {
    /// 多选文件；顺序与点击顺序无关，按路径稳定排序。
    Files(Vec<PathBuf>),
    /// 当前目录。
    Folder(PathBuf),
}

/// 文件/文件夹选择状态。
#[derive(Debug, Clone)]
pub struct FilePicker {
    browser: FsBrowser,
    mode: FilePickerMode,
    selected: BTreeSet<PathBuf>,
    path_input: String,
}

impl FilePicker {
    /// 打开指定目录；目录不可读时沿用 `FsBrowser` 的主目录/工作目录回退。
    pub fn open(initial_dir: &Path, mode: FilePickerMode, config: FsBrowserConfig) -> Self {
        let browser = FsBrowser::open(initial_dir, config);
        let path_input = browser.cwd().to_string_lossy().into_owned();
        Self {
            browser,
            mode,
            selected: BTreeSet::new(),
            path_input,
        }
    }

    /// 当前选择模式。
    pub fn mode(&self) -> FilePickerMode {
        self.mode
    }

    /// 当前目录。
    pub fn cwd(&self) -> &Path {
        self.browser.cwd()
    }

    /// 当前目录的全部可见条目。
    pub fn entries(&self) -> &[Entry] {
        self.browser.entries()
    }

    /// 当前导航游标下标。
    pub fn selected(&self) -> usize {
        self.browser.selected()
    }

    /// 列表首行下标。
    pub fn scroll(&self) -> usize {
        self.browser.scroll()
    }

    /// 最近一次目录打开错误。
    pub fn last_error(&self) -> Option<&str> {
        self.browser.last_error()
    }

    /// 路径输入框内容。
    pub fn path_input(&self) -> &str {
        &self.path_input
    }

    /// 更新路径输入框，不立即导航。
    pub fn set_path_input(&mut self, value: &str) {
        self.path_input = value.to_string();
    }

    /// 导航到目录；成功后清空多选，避免把不同目录的旧选择误提交。
    pub fn navigate_to(&mut self, path: &Path) -> bool {
        if !self.browser.navigate_to(path) {
            return false;
        }
        self.selected.clear();
        self.path_input = self.browser.cwd().to_string_lossy().into_owned();
        true
    }

    /// 返回上一级目录。
    pub fn go_up(&mut self) -> bool {
        let Some(parent) = self.browser.cwd().parent().map(Path::to_path_buf) else {
            return false;
        };
        self.navigate_to(&parent)
    }

    /// 打开输入框中的目录；失败时保留当前目录和选择。
    pub fn submit_path(&mut self) -> bool {
        let path = PathBuf::from(self.path_input.trim());
        self.navigate_to(&path)
    }

    /// 移动导航游标。
    pub fn select(&mut self, index: usize) {
        self.browser.select(index);
    }

    /// 进入指定目录；文件或越界条目返回 false。
    pub fn enter_entry(&mut self, index: usize) -> bool {
        let Some(entry) = self.browser.entries().get(index) else {
            return false;
        };
        let is_dir = entry.is_dir();
        let path = entry.path().to_path_buf();
        self.browser.select(index);
        is_dir && self.navigate_to(&path)
    }

    /// 文件模式下切换条目的多选状态，并移动导航游标。
    pub fn toggle_entry(&mut self, index: usize) -> bool {
        self.browser.select(index);
        if self.mode != FilePickerMode::Files {
            return false;
        }
        let Some(entry) = self.browser.entries().get(index) else {
            return false;
        };
        if entry.is_dir() {
            return false;
        }
        let path = entry.path();
        if self.selected.contains(path) {
            self.selected.remove(path);
            false
        } else {
            self.selected.insert(path.to_path_buf());
            true
        }
    }

    /// 当前条目是否已选中。
    pub fn is_selected(&self, path: &Path) -> bool {
        self.selected.contains(path)
    }

    /// 文件模式加入当前目录的全部文件（不含目录）。
    pub fn select_all_files(&mut self) {
        if self.mode != FilePickerMode::Files {
            return;
        }
        self.selected.extend(
            self.browser
                .entries()
                .iter()
                .filter(|entry| !entry.is_dir())
                .map(Entry::path)
                .map(Path::to_path_buf),
        );
    }

    /// 清空多选。
    pub fn clear_selection(&mut self) {
        self.selected.clear();
    }

    /// 已选文件数。
    pub fn selection_count(&self) -> usize {
        self.selected.len()
    }

    /// 按路径稳定顺序返回已选文件。
    pub fn selected_paths(&self) -> Vec<PathBuf> {
        self.selected.iter().cloned().collect()
    }

    /// 按导航游标滚动，使当前条目留在可视区。
    pub fn ensure_visible(&mut self, visible_rows: usize) {
        self.browser.ensure_visible(visible_rows);
    }

    /// 按导航游标滚动，使当前条目尽量保持在列表窗口中间。
    pub fn center_on_selected(&mut self, visible_rows: usize) {
        self.browser.center_on_selected(visible_rows);
    }

    /// 生成确认载荷；文件模式未选文件时返回 None。
    pub fn confirm(&self) -> Option<FilePickerSelection> {
        match self.mode {
            FilePickerMode::Files => (!self.selected.is_empty())
                .then(|| FilePickerSelection::Files(self.selected_paths())),
            FilePickerMode::Folder => Some(FilePickerSelection::Folder(
                self.browser.cwd().to_path_buf(),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("tuneux-picker-{}-{id}", std::process::id()));
            std::fs::create_dir_all(path.join("album")).expect("建测试目录");
            std::fs::write(path.join("a.flac"), b"a").expect("建文件");
            std::fs::write(path.join("b.jpg"), b"b").expect("建文件");
            std::fs::write(path.join("album/c.flac"), b"c").expect("建文件");
            Self(path)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn make_picker(dir: &TestDir, mode: FilePickerMode) -> FilePicker {
        FilePicker::open(
            &dir.0,
            mode,
            FsBrowserConfig {
                audio_exts: &["flac"],
            },
        )
    }

    #[test]
    fn multi_select_is_stable_and_navigation_clears_it() {
        let dir = TestDir::new();
        let mut picker = make_picker(&dir, FilePickerMode::Files);
        picker.select_all_files();
        assert_eq!(picker.selection_count(), 2);
        let files = picker.confirm();
        assert!(matches!(files, Some(FilePickerSelection::Files(_))));
        assert!(picker.enter_entry(0), "首项应为目录");
        assert_eq!(picker.selection_count(), 0);
        assert_eq!(
            picker.cwd(),
            dir.0.join("album").canonicalize().expect("规范化目录")
        );
        assert!(picker.path_input().ends_with("album"));
    }

    #[test]
    fn toggle_and_folder_confirmation_follow_mode() {
        let dir = TestDir::new();
        let mut picker = make_picker(&dir, FilePickerMode::Files);
        let file_index = picker
            .entries()
            .iter()
            .position(|entry| entry.name() == "a.flac")
            .expect("测试文件");
        assert!(picker.toggle_entry(file_index));
        assert!(picker.is_selected(&dir.0.join("a.flac").canonicalize().expect("规范化文件")));
        assert!(!picker.toggle_entry(file_index));
        assert_eq!(picker.selection_count(), 0);
        assert!(picker.confirm().is_none());

        let mut folder = make_picker(&dir, FilePickerMode::Folder);
        assert_eq!(
            folder.confirm(),
            Some(FilePickerSelection::Folder(
                dir.0.canonicalize().expect("规范化")
            ))
        );
        folder.select_all_files();
        assert_eq!(folder.selection_count(), 0);
    }

    #[test]
    fn failed_navigation_preserves_directory_and_selection() {
        let dir = TestDir::new();
        let mut picker = make_picker(&dir, FilePickerMode::Files);
        picker.select_all_files();
        picker.set_path_input(&dir.0.join("missing").to_string_lossy());
        assert!(!picker.submit_path());
        assert_eq!(picker.cwd(), dir.0.canonicalize().expect("规范化"));
        assert_eq!(picker.selection_count(), 2);
        assert!(picker.last_error().is_some());
    }
}
