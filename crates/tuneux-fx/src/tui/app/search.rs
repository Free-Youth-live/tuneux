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

    /// 调整播放列表滚动，确保选中项可见（使用渲染实际使用的行）。
    ///
    /// 搜索时渲染行是过滤后的平铺行，与 visible_rows(view) 不同，
    /// 故统一从 playlist_rows() 取行再调 ensure_visible_in_rows。
    pub fn ensure_playlist_visible(&mut self, rows: &[playlist::PlaylistRow], visible: usize) {
        self.playlist.ensure_visible_in_rows(rows, visible);
    }

    /// 调整播放列表滚动，使选中项尽量保持在可视窗口中间。
    pub fn center_playlist_selected(&mut self, rows: &[playlist::PlaylistRow], visible: usize) {
        self.playlist.center_selected_in_rows(rows, visible);
    }

    /// 搜索关键字变化后，让当前搜索目标面板刷新过滤结果并跳到首个匹配项。
    pub fn jump_selected_to_filter_first(&mut self) {
        let filter = self.filter_playlist();
        match filter.first() {
            Some(&i) => self.playlist.set_selected(i),
            None => self.playlist.set_selected(0),
        }
    }

    /// 在过滤结果内上下移动选中（delta 正负定方向，越界停住不动）。
    fn move_selection_in_filter(&mut self, delta: i64) {
        let filter = self.filter_playlist();
        if let Some(index) = tuneux_mediax::playlist_view::step_in_filter(
            &filter,
            self.playlist.selected_track(),
            delta,
        ) {
            self.playlist.set_selected(index);
        }
    }

    /// 搜索关键字变化后，按当前目标分派刷新：Playlist 跳到首个匹配项，
    /// Browser 应用过滤关键字。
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// 标题/歌手搜索走 metadata_cache——未播曲目（文件名不含关键字）
    /// 只要缓存已回填（启动预填 / 扫描合入回填）就必须命中。
    #[test]
    fn filter_playlist_matches_cached_title_and_artist() {
        let config = crate::config::Config::default();
        let mut app = App::new_without_audio(&config);
        let path = PathBuf::from("/music/01.flac");
        app.playlist.add(playlist::PlaylistItem {
            path: path.clone(),
            album: None,
            track_number: None,
            cue: None,
        });
        // 模拟回填后的缓存：标题/歌手与文件名无关。
        let md = tuneux_mediax::metadata::TrackMetadata {
            title: Some("月半小夜曲".to_string()),
            artist: Some("李克勤".to_string()),
            ..Default::default()
        };
        app.metadata_cache.insert(path, md);

        app.search_query = "夜曲".to_string();
        assert_eq!(app.filter_playlist(), vec![0], "按标题应命中");
        app.search_query = "李克勤".to_string();
        assert_eq!(app.filter_playlist(), vec![0], "按歌手应命中");
        app.search_query = "不存在的字".to_string();
        assert!(app.filter_playlist().is_empty(), "无关关键字零命中");
    }

    /// 缓存缺失时回退文件名/路径匹配——扫描回填前的曲目
    /// 至少能按文件名搜到，且搜索结果与「曲名/歌手/专辑/路径」声明一致。
    #[test]
    fn filter_playlist_falls_back_to_path_match() {
        let config = crate::config::Config::default();
        let mut app = App::new_without_audio(&config);
        let path = PathBuf::from("/music/月半小夜曲.flac");
        app.playlist.add(playlist::PlaylistItem {
            path: path.clone(),
            album: None,
            track_number: None,
            cue: None,
        });
        // 不填缓存：仅路径回退应命中。
        app.search_query = "小夜曲".to_string();
        assert_eq!(app.filter_playlist(), vec![0], "文件名/路径回退应命中");
        app.search_query = "查无此曲".to_string();
        assert!(app.filter_playlist().is_empty(), "无关关键字零命中");
    }
}
