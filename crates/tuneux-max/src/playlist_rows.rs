//! # 播放列表显示行（分组 / 平铺呈现模型）
//!
//! 行模型（`PlaylistRow`、显示行构造、折叠过滤）是三产品共用的导航规则，
//! 2026-12-20 起统一在 `tuneux_mediax::playlist_view`（此前两端 TUI 与本模块各写
//! 一份）；本模块只保留 max 自己的两样东西：既有的函数签名（薄委托），以及
//! 曲目序号的口径（分组 = 专辑内 1..N，平铺 = 全局 1..N）。不持 UI 状态。
//!
//! 无专辑名以**空串哨兵**归组（渲染层译「未知专辑」，折叠状态存哨兵值，
//! 切换语言不漂移）。

use std::collections::{HashMap, HashSet};

use tuneux_mediax::playlist_view;
use tuneux_mediax::{PlaylistCore, PlaylistView};

// 显示行类型随规则走；调用方仍从本模块导入。
pub use tuneux_mediax::playlist_view::PlaylistRow;

/// 折叠前的显示行：ByAlbum = 组头 + 组内曲目，Flat = 显示序全曲目（规则在 mediax）。
pub fn display_rows(core: &PlaylistCore, view: PlaylistView) -> Vec<PlaylistRow> {
    playlist_view::display_rows(core, view)
}

/// 折叠后的可见行：折叠专辑只保留组头，其余行原样（规则在 mediax）。
pub fn visible_rows(rows: Vec<PlaylistRow>, collapsed: &HashSet<String>) -> Vec<PlaylistRow> {
    playlist_view::visible_rows(rows.iter(), collapsed)
}

/// 组头预扫描：item_index → **专辑内序号 1..N**（每专辑从头计，
/// 不是 metadata 曲号，是专辑内顺序号）。
pub fn album_track_seq(rows: &[PlaylistRow]) -> HashMap<usize, usize> {
    let mut map = HashMap::new();
    for row in rows {
        if let PlaylistRow::AlbumHeader { track_indices, .. } = row {
            for (pos, &idx) in track_indices.iter().enumerate() {
                map.insert(idx, pos + 1);
            }
        }
    }
    map
}

/// 曲目序号口径：分组 = 专辑内 1..N；平铺 = 显示序全局大排行 1..N。
/// 序号与过滤 / 折叠无关（恒按完整显示行预扫描），过滤态仍读全局序号。
pub fn track_sequences(core: &PlaylistCore, view: PlaylistView) -> HashMap<usize, usize> {
    match view {
        PlaylistView::Flat => core
            .display_order()
            .into_iter()
            .enumerate()
            .map(|(pos, idx)| (idx, pos + 1))
            .collect(),
        PlaylistView::ByAlbum => album_track_seq(&display_rows(core, view)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tuneux_mediax::PlaylistItem;

    fn item(album: Option<&str>, name: &str) -> PlaylistItem {
        PlaylistItem {
            path: std::path::PathBuf::from(format!("/music/{name}.flac")),
            album: album.map(|a| a.to_string()),
            track_number: None,
            cue: None,
        }
    }

    fn core_with(items: Vec<PlaylistItem>) -> PlaylistCore {
        let mut core = PlaylistCore::new_random();
        for it in items {
            core.add(it);
        }
        core
    }

    #[test]
    fn album_seq_restarts_per_album_not_metadata() {
        let core = core_with(vec![
            item(Some("A"), "a1"),
            item(Some("A"), "a2"),
            item(Some("B"), "b1"),
        ]);
        let rows = display_rows(&core, PlaylistView::ByAlbum);
        let seq = album_track_seq(&rows);
        // 每专辑从头计 1..N。
        let a: Vec<usize> = core
            .display_order()
            .into_iter()
            .filter(|&i| core.items()[i].album.as_deref() == Some("A"))
            .map(|i| seq[&i])
            .collect();
        assert_eq!(a, vec![1, 2]);
        let b: Vec<usize> = core
            .display_order()
            .into_iter()
            .filter(|&i| core.items()[i].album.as_deref() == Some("B"))
            .map(|i| seq[&i])
            .collect();
        assert_eq!(b, vec![1], "新专辑序号从头计");
    }

    #[test]
    fn flat_seq_is_global_rank() {
        let core = core_with(vec![
            item(Some("A"), "a1"),
            item(Some("B"), "b1"),
            item(Some("A"), "a2"),
        ]);
        let seq = track_sequences(&core, PlaylistView::Flat);
        let order = core.display_order();
        for (pos, idx) in order.iter().enumerate() {
            assert_eq!(seq[idx], pos + 1, "平铺 = 全局大排行");
        }
        let grouped = track_sequences(&core, PlaylistView::ByAlbum);
        assert_ne!(seq, grouped, "分组与平铺序号口径不同");
    }
}
