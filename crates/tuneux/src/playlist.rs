//! # 播放列表（产品层：导航核心 + 视图状态）
//!
//! 播放导航核心（items / current / history / shuffle / 显示序 / next / prev / 去重）
//! 已下沉 `tuneux-mediax` 的 [`PlaylistCore`]；本模块经 `Deref` 直接暴露它，
//! 不再手写二十个转发方法。
//!
//! **视图状态**（选中对象、滚动偏移、显示视图、专辑折叠）按 009 对照表
//!（2026-09-20 的口径）留在产品层——那是 ratatui 行渲染 / 面板焦点的产物，max
//! 的 egui 另写。但**规则**不在产品层：显示行怎么构造、上 / 下移一格后该选中谁、
//! 删掉一条后选中怎么变、搜索过滤出哪些条目，都是音频领域的导航规则，统一在
//! `tuneux_mediax::playlist_view`（两端与 max 共用一份）；滚动偏移的算术在
//! `tuneux_commonx::list_scroll`。本模块只持有状态、调用规则、写回结果。
//!
//! ## 排序 vs 显示序
//!
//! `items` 按**插入序**存储——这是索引基准（`current` / `history` / 持久化都用它），
//! 不是播放序。顺序播放走 `display_order()`（按专辑、曲号、路径排序），平铺与
//! 分组视图用同一个顺序。

use std::collections::HashSet;
use std::ops::{Deref, DerefMut};

use tuneux_mediax::playlist_view as rules;
use tuneux_mediax::PlaylistCore;

// 播放列表条目 / CUE 分轨引用 / 导航结果 / 分轨区间钳制：领域类型在 mediax。
pub use tuneux_mediax::{clamp_seek_to_cue, CueRef, NavOutcome, PlaylistItem};
// 显示行与选中对象：规则在 mediax，类型随规则走。
pub use tuneux_mediax::playlist_view::{PlaylistRow, Selection};
pub use tuneux_mediax::PlaylistView;

/// 焦点面板（用于 Tab 切换）。当前只有浏览器和播放列表两个面板，
/// 元数据面板只读不参与焦点。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Panel {
    #[default]
    Browser,
    Playlist,
}

/// 播放列表（导航核心 + 视图状态）。
#[derive(Debug, Clone)]
pub struct Playlist {
    /// 导航核心（领域层）：条目、current、history、shuffle、显示序。
    core: PlaylistCore,
    /// 面板选中对象（曲目或专辑组头）。
    selected: Option<Selection>,
    /// 显示行滚动偏移：渲染时从 `visible_rows[scroll]` 开始画。
    scroll: usize,
    /// 当前显示视图（Flat 平铺 / ByAlbum 分组）。
    view: PlaylistView,
    /// 折叠的专辑（按专辑名）。只在 ByAlbum 视图下生效。
    collapsed_albums: HashSet<String>,
}

/// 导航核心的方法直接可用：`playlist.add(...)`、`playlist.next(...)` 等不必再经
/// 转发。与视图状态有关的 `clear` / `remove` 是本类型自己的方法，优先于核心的。
impl Deref for Playlist {
    type Target = PlaylistCore;

    fn deref(&self) -> &PlaylistCore {
        &self.core
    }
}

impl DerefMut for Playlist {
    fn deref_mut(&mut self) -> &mut PlaylistCore {
        &mut self.core
    }
}

impl Default for Playlist {
    fn default() -> Self {
        Self::new()
    }
}

impl Playlist {
    /// 新建空播放列表（基础版默认按专辑分组）。
    pub fn new() -> Self {
        Self {
            core: PlaylistCore::new_random(),
            selected: None,
            scroll: 0,
            view: PlaylistView::ByAlbum,
            collapsed_albums: HashSet::new(),
        }
    }

    /// 清空列表，重置导航与视图状态。
    pub fn clear(&mut self) {
        self.core.clear();
        self.selected = None;
        // 行数归零后滚动偏移一并复位（remove 有钳制、此处同样回收，
        // 否则清空后重加条目面板从旧偏移起画、整块空白）。
        self.scroll = 0;
        self.collapsed_albums.clear();
    }

    /// 删除指定项（item index），同步调整 current/selected/折叠。
    pub fn remove(&mut self, index: usize) -> bool {
        if !self.core.remove(index) {
            return false;
        }
        // 回收 scroll：删除条目后行数减少，防止 skip(scroll) 越过新行数致面板空白。
        self.scroll = self.scroll.min(self.len().saturating_sub(1));
        self.selected = rules::selection_after_remove(self.selected.take(), index);
        // 只保留 items 中仍存在的专辑（无专辑 = 空串哨兵）。
        self.collapsed_albums
            .retain(|album| rules::existing_albums(self.core.items()).contains(album));
        true
    }

    // =========================================================================
    // 视图状态
    // =========================================================================

    /// 面板选中对象（曲目或组头）。
    pub fn selected(&self) -> Option<&Selection> {
        self.selected.as_ref()
    }

    /// 选中的曲目索引（若选中的是曲目；选中组头时返回 None）。
    pub fn selected_track(&self) -> Option<usize> {
        match &self.selected {
            Some(Selection::Track(i)) => Some(*i),
            _ => None,
        }
    }

    /// 当前显示视图。
    pub fn view(&self) -> PlaylistView {
        self.view
    }

    /// 设置显示视图。
    pub fn set_view(&mut self, view: PlaylistView) {
        self.view = view;
    }

    /// 切换显示视图：Flat ↔ ByAlbum。
    pub fn toggle_view(&mut self) {
        self.view = match self.view {
            PlaylistView::Flat => PlaylistView::ByAlbum,
            PlaylistView::ByAlbum => PlaylistView::Flat,
        };
    }

    /// 某专辑是否处于折叠状态。
    pub fn is_album_collapsed(&self, album: &str) -> bool {
        self.collapsed_albums.contains(album)
    }

    /// 折叠/展开某专辑。
    pub fn toggle_album(&mut self, album: &str) {
        if !self.collapsed_albums.remove(album) {
            self.collapsed_albums.insert(album.to_string());
        }
    }

    /// 展开某专辑（播放/切歌时确保当前曲目可见）。
    pub fn expand_album(&mut self, album: &str) {
        self.collapsed_albums.remove(album);
    }

    /// 显示序滚动偏移（首行对应的显示行索引）。
    pub fn scroll(&self) -> usize {
        self.scroll
    }

    /// 当前视图的"展开前"显示行：ByAlbum 时每专辑一个组头+该组全部曲目，
    /// Flat 时只有曲目。
    pub fn display_rows(&self, view: PlaylistView) -> Vec<PlaylistRow> {
        rules::display_rows(&self.core, view)
    }

    /// 当前视图的"折叠后"可见行（折叠的专辑只保留组头）。
    pub fn visible_rows(&self, view: PlaylistView) -> Vec<PlaylistRow> {
        match view {
            PlaylistView::Flat => self.display_rows(view),
            PlaylistView::ByAlbum => {
                rules::visible_rows(self.display_rows(view).iter(), &self.collapsed_albums)
            }
        }
    }

    /// 按给定的显示行调整滚动偏移，使选中项尽量保持在可视窗口中间。
    pub fn center_selected_in_rows(&mut self, rows: &[PlaylistRow], visible: usize) {
        let Some(pos) = rules::selection_position(rows, self.selected.as_ref()) else {
            return;
        };
        if let Some(scroll) = tuneux_commonx::list_scroll::centered(pos, rows.len(), visible) {
            self.scroll = scroll;
        }
    }

    /// 面板选择上移（不修改 current），按当前视图的可见行移动。
    pub fn move_selection_up(&mut self) {
        self.step_selection(rules::SelectionStep::Up);
    }

    /// 面板选择下移（不修改 current）。
    pub fn move_selection_down(&mut self) {
        self.step_selection(rules::SelectionStep::Down);
    }

    /// 面板选择移到可见行第一行。
    pub fn move_selection_to_top(&mut self) {
        self.step_selection(rules::SelectionStep::First);
    }

    /// 面板选择移到可见行最后一行。
    pub fn move_selection_to_bottom(&mut self) {
        self.step_selection(rules::SelectionStep::Last);
    }

    /// 在当前视图的可见行里移动选中；规则返回 `None`（已在边界 / 无行）时保持不动。
    fn step_selection(&mut self, step: rules::SelectionStep) {
        let rows = self.visible_rows(self.view);
        if let Some(sel) = rules::step_selection(&rows, self.selected.as_ref(), step) {
            self.selected = Some(sel);
        }
    }

    /// 外部设置选中曲目（播放/跳转时让选中跟随当前曲目）。
    pub fn set_selected(&mut self, index: usize) {
        if index < self.len() {
            self.selected = Some(Selection::Track(index));
        }
    }
}

// =============================================================================
// 单元测试（产品层的接线：状态 + 共享规则）
// =============================================================================
#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use tuneux_mediax::RepeatMode;

    fn item(album: Option<&str>, track: Option<u32>, name: &str) -> PlaylistItem {
        PlaylistItem {
            path: PathBuf::from(name),
            album: album.map(String::from),
            track_number: track,
            cue: None,
        }
    }

    /// 组头可被选中：未选中时下移落到组头，再下移落到第一首。
    #[test]
    fn selection_moves_onto_album_header() {
        let mut p = Playlist::new();
        p.add(item(Some("A"), Some(1), "/a1.mp3"));
        p.add(item(Some("A"), Some(2), "/a2.mp3"));

        p.move_selection_down();
        assert!(matches!(p.selected(), Some(Selection::Album(a)) if a == "A"));
        p.move_selection_down();
        assert_eq!(p.selected_track(), Some(0));
    }

    /// 删除条目：current 与 selected 的索引同步前移；删的是选中项则取消选中。
    #[test]
    fn remove_adjusts_selected_and_scroll() {
        let mut p = Playlist::new();
        for i in 0..5 {
            p.add(item(None, None, &format!("/{i}.mp3")));
        }
        p.jump_to(3);
        p.set_selected(4);
        assert!(p.remove(1));
        assert_eq!(p.current_index(), Some(2), "current 3 → 2");
        assert_eq!(p.selected_track(), Some(3), "selected 4 → 3");
        assert!(p.remove(3));
        assert_eq!(p.selected(), None, "删的是选中项 → 取消选中");
    }

    #[test]
    fn clear_resets_ui_state() {
        let mut p = Playlist::new();
        p.add(item(None, None, "/a.mp3"));
        p.jump_to(0);
        p.move_selection_down();
        p.toggle_album("未知专辑");
        p.clear();
        assert!(p.is_empty());
        assert_eq!(p.current_index(), None);
        assert_eq!(p.selected(), None);
        assert!(!p.is_album_collapsed("未知专辑"));
    }

    /// 清空后滚动偏移复位，否则重新加入条目时面板从旧偏移起画、整块空白。
    #[test]
    fn clear_resets_scroll() {
        let mut p = Playlist::new();
        p.set_view(PlaylistView::Flat);
        for i in 0..30 {
            p.add(item(None, None, &format!("/{i}.mp3")));
        }
        // 选中末尾并把可视行数压小，让居中滚动把偏移推离 0
        p.set_selected(29);
        let rows = p.visible_rows(PlaylistView::Flat);
        p.center_selected_in_rows(&rows, 5);
        assert!(p.scroll() > 0, "前置：滚动应已被推离顶部");
        p.clear();
        assert_eq!(p.scroll(), 0, "清空后滚动应复位");
    }

    /// 居中滚动：选中行落在可视窗中间，两端贴边。
    #[test]
    fn center_selected_in_rows_keeps_selection_centered() {
        let mut p = Playlist::new();
        p.set_view(PlaylistView::Flat);
        for i in 0..20 {
            p.add(item(None, None, &format!("/{i:02}.mp3")));
        }
        let rows = p.visible_rows(PlaylistView::Flat);
        p.set_selected(1);
        p.center_selected_in_rows(&rows, 10);
        assert_eq!(p.scroll(), 0);
        p.set_selected(10);
        p.center_selected_in_rows(&rows, 10);
        assert_eq!(p.scroll(), 5);
        p.set_selected(19);
        p.center_selected_in_rows(&rows, 10);
        assert_eq!(p.scroll(), 10);
    }

    /// `Deref` 直通导航核心：加入 / 随机 / 下一曲不经转发方法。
    #[test]
    fn core_methods_reach_through_deref() {
        let mut p = Playlist::new();
        p.add(item(None, None, "/1.mp3"));
        p.add(item(None, None, "/2.mp3"));
        p.set_shuffle(true);
        assert!(p.is_shuffle());
        p.set_shuffle(false);
        p.jump_to(0);
        assert_eq!(p.next(RepeatMode::Off), NavOutcome::Switch(1));
        assert_eq!(p.peek_next_item(RepeatMode::Off), None, "已是最后一曲");
        p.move_selection_down();
        p.clear();
        assert!(p.is_empty());
        assert_eq!(
            p.selected(),
            None,
            "clear 是本类型的方法：核心与视图状态一起清"
        );
    }
}
