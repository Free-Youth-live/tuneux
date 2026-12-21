//! 搜索与过滤：搜索目标枚举、播放列表过滤显示序、搜索态导航。
//!
//! 叶子模块（仅依赖 playlist 类型与 App 字段）。

use crate::playlist;

use super::App;

/// 搜索的目标面板（`/` 键在当前焦点下唤出搜索框）。
///
/// 搜索模式期间所有按键都被搜索框吃掉，`Tab` 无法切换焦点，因此
/// 用独立字段记录搜索针对哪个面板，避免靠 `focus` 推断带来的歧义。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchTarget {
    /// 在播放列表中搜索（按曲名/歌手/专辑/路径）。
    Playlist,
    /// 在文件浏览器中搜索（按文件名）。
    Browser,
}

impl App {
    /// 当前是否处于「浏览器搜索」态（搜索框可见且作用于浏览器）。
    /// 主循环判定异步导航结果是否需要连带退出搜索态用。
    pub(crate) fn in_browser_search(&self) -> bool {
        self.search_mode && self.search_target == SearchTarget::Browser
    }

    /// 当前 search_query 下的过滤显示序。
    ///
    /// 匹配范围与大小写口径在 mediax `filter_order`（两端与 max 同一份）；这里只
    /// 提供元数据缓存里的标题 / 艺人。
    pub fn filter_playlist(&self) -> Vec<usize> {
        tuneux_mediax::playlist_view::filter_order(
            self.playlist.items(),
            self.playlist.display_order(),
            &self.search_query,
            |item| {
                self.metadata_cache
                    .get(&item.path)
                    .map(|md| (md.title.clone(), md.artist.clone()))
            },
        )
    }

    /// 渲染播放列表用的显示行（考虑视图、折叠、搜索）。
    ///
    /// 搜索时临时平铺（过滤逻辑见 [`App::filter_playlist`]），退出搜索后
    /// 恢复原视图的分组/折叠状态。
    pub fn playlist_rows(&self) -> Vec<playlist::PlaylistRow> {
        if self.search_mode && self.search_target == SearchTarget::Playlist {
            self.filter_playlist()
                .into_iter()
                .map(|i| playlist::PlaylistRow::Track { item_index: i })
                .collect()
        } else {
            self.playlist.visible_rows(self.playlist.view())
        }
    }

    /// 调整播放列表滚动，使选中项尽量保持在可视窗口中间（使用渲染实际使用的行）。
    ///
    /// 搜索时渲染行是过滤后的平铺行，与 visible_rows(view) 不同，
    /// 故统一用主循环传入的 rows（与渲染同一份，每帧只构建一次，
    /// 与 fx 同源）再调 center_selected_in_rows。
    pub fn center_playlist_selected(&mut self, rows: &[playlist::PlaylistRow], visible: usize) {
        self.playlist.center_selected_in_rows(rows, visible);
    }

    /// 把选中项跳到过滤结果第一条（无结果时回到列表头）。
    pub fn jump_selected_to_filter_first(&mut self) {
        let filter = self.filter_playlist();
        match filter.first() {
            Some(&i) => self.playlist.set_selected(i),
            None => self.playlist.set_selected(0),
        }
    }

    /// 在过滤结果内上下移动选中（delta 正负定方向，越界停住不动）。
    pub fn move_selection_in_filter(&mut self, delta: i64) {
        let filter = self.filter_playlist();
        if let Some(index) = tuneux_mediax::playlist_view::step_in_filter(
            &filter,
            self.playlist.selected_track(),
            delta,
        ) {
            self.playlist.set_selected(index);
        }
    }

    /// 搜索关键字变化后，让当前搜索目标面板刷新过滤结果并跳到首个匹配项。
    pub(crate) fn apply_search_query(&mut self) {
        match self.search_target {
            SearchTarget::Playlist => self.jump_selected_to_filter_first(),
            SearchTarget::Browser => self.browser.set_filter(&self.search_query),
        }
    }

    /// 搜索模式下在过滤结果内上下移动选中项（delta>0 下移，delta<0 上移）。
    pub(crate) fn search_nav(&mut self, delta: i64) {
        match self.search_target {
            SearchTarget::Playlist => self.move_selection_in_filter(delta),
            SearchTarget::Browser => {
                if delta > 0 {
                    self.browser.move_down();
                } else {
                    self.browser.move_up();
                }
            }
        }
    }
}
