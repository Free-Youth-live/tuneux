//! # 播放列表显示行模型（纯规则，三产品共用）
//!
//! 「哪些行可见」「上 / 下移一格后该选中谁」「删掉一条后选中怎么变」「搜索
//! 关键字过滤出哪些条目」是音频领域的导航规则，与界面无关。此前三款产品各写
//! 一份：两端 `playlist.rs` 逐行相同约 600 行，max `playlist_rows.rs` 又一份。
//!
//! **视图状态**（选中项、滚动偏移、折叠集合、平铺 / 分组）按 009 对照表
//! （2026-09-20 的口径）留在产品层；本模块只收不持有状态的纯函数，产品层拿自己
//! 的状态进来算、再把结果写回去。滚动偏移的算术在 `tuneux_commonx::list_scroll`。

use std::collections::HashSet;

use crate::{PlaylistCore, PlaylistItem, PlaylistView};

/// 播放列表的一条显示行。
///
/// 渲染层遍历这个列表绘制，移动选中、滚动偏移都以它为基准。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaylistRow {
    /// 专辑组头（可折叠）；`album` 为空串表示「未知专辑」哨兵——渲染层翻译成
    /// 当前语言，折叠 / 选中状态存哨兵值，切换语言不漂移。
    AlbumHeader {
        /// 专辑名（哨兵空串 = 无专辑）。
        album: String,
        /// 该专辑曲目索引（按显示序排列）。
        track_indices: Vec<usize>,
    },
    /// 曲目行（插入序索引）。
    Track {
        /// 条目索引。
        item_index: usize,
    },
}

/// 播放列表面板的选中对象。
///
/// 平铺（Flat）视图只可能选中曲目；按专辑（ByAlbum）视图还可以选中组头
///（用于折叠 / 展开）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    /// 选中曲目（条目索引）。
    Track(usize),
    /// 选中专辑组头（专辑名，哨兵口径同 [`PlaylistRow::AlbumHeader`]）。
    Album(String),
}

/// 选中项移动的一步。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionStep {
    /// 上移一行。
    Up,
    /// 下移一行。
    Down,
    /// 移到第一行。
    First,
    /// 移到最后一行。
    Last,
}

/// 把一串显示序索引变成平铺的曲目行。
pub fn flat_rows(order: impl IntoIterator<Item = usize>) -> Vec<PlaylistRow> {
    order
        .into_iter()
        .map(|item_index| PlaylistRow::Track { item_index })
        .collect()
}

/// 折叠前的显示行：平铺 = 显示序全曲目；按专辑 = 每专辑一个组头 + 该组全部曲目
///（按显示序里相邻的同名专辑归组；显示序已按专辑排好，同名自然相邻）。
pub fn display_rows(core: &PlaylistCore, view: PlaylistView) -> Vec<PlaylistRow> {
    match view {
        PlaylistView::Flat => flat_rows(core.display_order()),
        PlaylistView::ByAlbum => {
            let items = core.items();
            let mut rows: Vec<PlaylistRow> = Vec::new();
            let mut current_album: Option<String> = None;
            let mut current_tracks: Vec<usize> = Vec::new();
            for idx in core.display_order() {
                // 无专辑曲目以空串作分组哨兵。
                let album = items[idx].album.clone().unwrap_or_default();
                match &current_album {
                    Some(a) if *a == album => current_tracks.push(idx),
                    _ => {
                        flush_album(&mut rows, current_album.take(), &mut current_tracks);
                        current_album = Some(album);
                        current_tracks.push(idx);
                    }
                }
            }
            flush_album(&mut rows, current_album, &mut current_tracks);
            rows
        }
    }
}

/// 把已积累的一张专辑落成「组头 + 曲目行」。
fn flush_album(rows: &mut Vec<PlaylistRow>, album: Option<String>, tracks: &mut Vec<usize>) {
    if let Some(album) = album {
        rows.push(PlaylistRow::AlbumHeader {
            album,
            track_indices: tracks.clone(),
        });
        for &track in tracks.iter() {
            rows.push(PlaylistRow::Track { item_index: track });
        }
        tracks.clear();
    }
}

/// 折叠后的可见行：折叠专辑只保留组头，其余行原样；平铺行没有组头，不受影响。
pub fn visible_rows<'a>(
    rows: impl IntoIterator<Item = &'a PlaylistRow>,
    collapsed: &HashSet<String>,
) -> Vec<PlaylistRow> {
    let mut out = Vec::new();
    let mut skip = false;
    for row in rows {
        match row {
            PlaylistRow::AlbumHeader {
                album,
                track_indices,
            } => {
                out.push(PlaylistRow::AlbumHeader {
                    album: album.clone(),
                    track_indices: track_indices.clone(),
                });
                skip = collapsed.contains(album);
            }
            PlaylistRow::Track { item_index } => {
                if !skip {
                    out.push(PlaylistRow::Track {
                        item_index: *item_index,
                    });
                }
            }
        }
    }
    out
}

/// 显示行对应的选中对象。
pub fn selection_of(row: &PlaylistRow) -> Selection {
    match row {
        PlaylistRow::AlbumHeader { album, .. } => Selection::Album(album.clone()),
        PlaylistRow::Track { item_index } => Selection::Track(*item_index),
    }
}

/// 显示行是否就是选中的对象（组头比专辑名，曲目比条目索引）。
pub fn row_matches(row: &PlaylistRow, sel: &Selection) -> bool {
    match (row, sel) {
        (PlaylistRow::AlbumHeader { album, .. }, Selection::Album(a)) => album == a,
        (PlaylistRow::Track { item_index }, Selection::Track(i)) => item_index == i,
        _ => false,
    }
}

/// 选中对象在行列表里的位置；未选中或不在列表里（被折叠 / 被过滤）为 `None`。
pub fn selection_position(rows: &[PlaylistRow], sel: Option<&Selection>) -> Option<usize> {
    sel.and_then(|sel| rows.iter().position(|row| row_matches(row, sel)))
}

/// 在可见行里移动选中：返回移动后应选中的对象。
///
/// - 未选中（或选中项不在可见行里）：上移落到末行、下移落到首行——「从头开始
///   浏览」的直觉；
/// - 已在边界：返回 `None`，调用方保持原选中不动；
/// - `First` / `Last`：首行 / 末行。
///
/// 行列表为空返回 `None`。
pub fn step_selection(
    rows: &[PlaylistRow],
    sel: Option<&Selection>,
    step: SelectionStep,
) -> Option<Selection> {
    if rows.is_empty() {
        return None;
    }
    let pick = |row: &PlaylistRow| Some(selection_of(row));
    match step {
        SelectionStep::First => rows.first().and_then(pick),
        SelectionStep::Last => rows.last().and_then(pick),
        SelectionStep::Up => match selection_position(rows, sel) {
            Some(pos) if pos > 0 => pick(&rows[pos - 1]),
            Some(_) => None,
            None => rows.last().and_then(pick),
        },
        SelectionStep::Down => match selection_position(rows, sel) {
            Some(pos) if pos + 1 < rows.len() => pick(&rows[pos + 1]),
            Some(_) => None,
            None => rows.first().and_then(pick),
        },
    }
}

/// 删除条目 `removed` 后，选中对象的修正：选中的就是它 → 取消选中；选中的在它
/// 之后 → 索引减一；其余（包括选中组头）不变。
pub fn selection_after_remove(sel: Option<Selection>, removed: usize) -> Option<Selection> {
    match sel {
        Some(Selection::Track(i)) if i == removed => None,
        Some(Selection::Track(i)) if i > removed => Some(Selection::Track(i - 1)),
        other => other,
    }
}

/// 条目里仍存在的专辑名集合（无专辑 = 空串哨兵）；删除条目后用来清理折叠状态。
pub fn existing_albums(items: &[PlaylistItem]) -> HashSet<String> {
    items
        .iter()
        .map(|item| item.album.clone().unwrap_or_default())
        .collect()
}

/// 搜索关键字过滤显示序：命中的条目按原显示序返回。
///
/// 匹配范围（大小写不敏感）：文件路径、专辑标签、CUE 分轨的标题 / 表演者，以及
/// 元数据缓存里的标题 / 艺人——后两者由调用方经 `cached` 提供（命中缓存才传，
/// 没读到标签的条目不参与标题 / 艺人匹配）。关键字为空时原样返回显示序。
pub fn filter_order(
    items: &[PlaylistItem],
    order: impl IntoIterator<Item = usize>,
    query: &str,
    cached: impl Fn(&PlaylistItem) -> Option<(Option<String>, Option<String>)>,
) -> Vec<usize> {
    let order: Vec<usize> = order.into_iter().collect();
    if query.is_empty() {
        return order;
    }
    let q = query.to_lowercase();
    order
        .into_iter()
        .filter(|&idx| {
            let Some(item) = items.get(idx) else {
                return false;
            };
            if item.path.to_string_lossy().to_lowercase().contains(&q) {
                return true;
            }
            if item
                .album
                .as_deref()
                .is_some_and(|a| a.to_lowercase().contains(&q))
            {
                return true;
            }
            // CUE 分轨：匹配 .cue 的标题/表演者（否则搜分轨名零命中）。
            if let Some(cue) = &item.cue {
                if cue.title.to_lowercase().contains(&q) {
                    return true;
                }
                if cue
                    .performer
                    .as_deref()
                    .is_some_and(|p| p.to_lowercase().contains(&q))
                {
                    return true;
                }
            }
            if let Some((title, artist)) = cached(item) {
                if title.is_some_and(|t| t.to_lowercase().contains(&q)) {
                    return true;
                }
                if artist.is_some_and(|a| a.to_lowercase().contains(&q)) {
                    return true;
                }
            }
            false
        })
        .collect()
}

/// 在过滤结果里上下移动（`delta` 正负定方向，越界停住不动）。
///
/// 返回移动后选中的条目索引：当前选中不在过滤结果里时，向下落到第一条、向上落到最后
/// 一条；过滤结果为空返回 `None`。
pub fn step_in_filter(filter: &[usize], current: Option<usize>, delta: i64) -> Option<usize> {
    if filter.is_empty() {
        return None;
    }
    let cur_pos = current.and_then(|s| filter.iter().position(|&i| i == s));
    let new_pos = match cur_pos {
        Some(p) if delta > 0 && p + 1 < filter.len() => p + 1,
        Some(p) if delta < 0 && p > 0 => p - 1,
        Some(p) => p,
        None => {
            if delta > 0 {
                0
            } else {
                filter.len() - 1
            }
        }
    };
    filter.get(new_pos).copied()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn item(album: Option<&str>, track: Option<u32>, name: &str) -> PlaylistItem {
        PlaylistItem {
            path: PathBuf::from(name),
            album: album.map(String::from),
            track_number: track,
            cue: None,
        }
    }

    fn core_of(items: &[PlaylistItem]) -> PlaylistCore {
        let mut core = PlaylistCore::new();
        core.add_many(items.iter().cloned());
        core
    }

    /// 按专辑视图：每专辑一个组头，组头后跟该组曲目（按曲序）。
    #[test]
    fn display_rows_groups_by_album() {
        let core = core_of(&[
            item(Some("B"), Some(2), "/2.mp3"),
            item(Some("A"), Some(1), "/1.mp3"),
            item(Some("A"), Some(2), "/3.mp3"),
            item(Some("B"), Some(1), "/4.mp3"),
        ]);
        let rows = display_rows(&core, PlaylistView::ByAlbum);
        // 显示序按（专辑、曲序）排：A#1、A#2、B#1、B#2 → 2 个组头 + 4 行曲目。
        assert_eq!(rows.len(), 6, "2 个组头 + 4 行曲目");
        assert!(matches!(
            rows[0],
            PlaylistRow::AlbumHeader { ref album, .. } if album == "A"
        ));
        assert!(matches!(rows[1], PlaylistRow::Track { item_index: 1 }));
        assert!(matches!(rows[2], PlaylistRow::Track { item_index: 2 }));
        assert!(matches!(
            rows[3],
            PlaylistRow::AlbumHeader { ref album, .. } if album == "B"
        ));
        assert!(matches!(rows[4], PlaylistRow::Track { item_index: 3 }));
        assert!(matches!(rows[5], PlaylistRow::Track { item_index: 0 }));

        // 平铺：只有曲目行，顺序即显示序。
        let flat = display_rows(&core, PlaylistView::Flat);
        assert_eq!(flat.len(), 4);
        assert!(flat
            .iter()
            .all(|row| matches!(row, PlaylistRow::Track { .. })));
    }

    /// 折叠只隐藏该专辑的曲目行，组头保留；未折叠专辑不受影响。
    #[test]
    fn collapse_hides_tracks() {
        let core = core_of(&[
            item(Some("A"), Some(1), "/1.mp3"),
            item(Some("A"), Some(2), "/2.mp3"),
            item(Some("B"), Some(1), "/3.mp3"),
        ]);
        let rows = display_rows(&core, PlaylistView::ByAlbum);
        let collapsed: HashSet<String> = ["A".to_string()].into_iter().collect();
        // 行序：A 组头、A#1、A#2、B 组头、B#1。折叠 A → A 组头、B 组头、B#1。
        let visible = visible_rows(rows.iter(), &collapsed);
        assert_eq!(visible.len(), 3);
        assert!(matches!(visible[0], PlaylistRow::AlbumHeader { .. }));
        assert!(matches!(visible[1], PlaylistRow::AlbumHeader { .. }));
        assert!(matches!(visible[2], PlaylistRow::Track { item_index: 2 }));
        // 只折叠 B：A 的两首仍在，B 的曲目消失。
        let collapsed_b: HashSet<String> = ["B".to_string()].into_iter().collect();
        let visible = visible_rows(rows.iter(), &collapsed_b);
        assert_eq!(visible.len(), 4, "A 组头 + A 两首 + B 组头");
        assert!(
            !visible
                .iter()
                .any(|row| matches!(row, PlaylistRow::Track { item_index: 2 })),
            "B 的曲目被折叠"
        );
    }

    /// 上下移动会落到组头上；未选中时上移落末行、下移落首行；边界处不动。
    #[test]
    fn selection_moves_onto_album_header() {
        let core = core_of(&[
            item(Some("A"), Some(1), "/1.mp3"),
            item(Some("A"), Some(2), "/2.mp3"),
            item(Some("B"), Some(1), "/3.mp3"),
        ]);
        let rows = display_rows(&core, PlaylistView::ByAlbum);
        // 行序：A 组头、A#1、A#2、B 组头、B#1。
        // 从 A#2 上移 → A#1 → A 组头 → 再上移：已在首行，不动。
        let sel = Some(Selection::Track(1));
        let up = step_selection(&rows, sel.as_ref(), SelectionStep::Up);
        assert_eq!(up, Some(Selection::Track(0)));
        let up = step_selection(&rows, up.as_ref(), SelectionStep::Up);
        assert_eq!(up, Some(Selection::Album("A".to_string())), "应落到组头");
        assert_eq!(
            step_selection(&rows, up.as_ref(), SelectionStep::Up),
            None,
            "首行再上移不动"
        );
        let down = step_selection(&rows, None, SelectionStep::Down);
        assert_eq!(down, Some(Selection::Album("A".to_string())));
        let down = step_selection(&rows, down.as_ref(), SelectionStep::Down);
        assert_eq!(down, Some(Selection::Track(0)));
    }

    /// 未选中时上移落末行、下移落首行；已在边界时不动。
    #[test]
    fn step_selection_from_none_picks_endpoints() {
        let rows = flat_rows([3, 1, 2]);
        assert_eq!(
            step_selection(&rows, None, SelectionStep::Up),
            Some(Selection::Track(2))
        );
        assert_eq!(
            step_selection(&rows, None, SelectionStep::Down),
            Some(Selection::Track(3))
        );
        assert_eq!(
            step_selection(&rows, Some(&Selection::Track(1)), SelectionStep::Up),
            Some(Selection::Track(3))
        );
        assert_eq!(
            step_selection(&rows, Some(&Selection::Track(2)), SelectionStep::Down),
            None,
            "末行再下移不动"
        );
        assert_eq!(
            step_selection(&rows, None, SelectionStep::First),
            Some(Selection::Track(3))
        );
        assert_eq!(
            step_selection(&rows, None, SelectionStep::Last),
            Some(Selection::Track(2))
        );
        // 选中项不在可见行里（被折叠）：按未选中处理。
        assert_eq!(
            step_selection(
                &rows,
                Some(&Selection::Album("X".to_string())),
                SelectionStep::Down
            ),
            Some(Selection::Track(3))
        );
        // 空列表：不动。
        assert_eq!(step_selection(&[], None, SelectionStep::Down), None);
    }

    /// 删除条目：选中的就是它 → 取消；在它之后 → 减一；组头不变。
    #[test]
    fn selection_after_remove_shifts_indices() {
        assert_eq!(selection_after_remove(Some(Selection::Track(2)), 2), None);
        assert_eq!(
            selection_after_remove(Some(Selection::Track(3)), 2),
            Some(Selection::Track(2))
        );
        assert_eq!(
            selection_after_remove(Some(Selection::Track(1)), 2),
            Some(Selection::Track(1))
        );
        assert_eq!(
            selection_after_remove(Some(Selection::Album("A".to_string())), 2),
            Some(Selection::Album("A".to_string()))
        );
        assert_eq!(selection_after_remove(None, 2), None);
    }

    /// 过滤：路径 / 专辑 / CUE 分轨 / 缓存的标题与艺人，大小写不敏感；空关键字原样返回。
    #[test]
    fn filter_order_matches_path_album_cue_and_cache() {
        let mut cue_item = item(Some("Greatest Hits"), None, "/x.flac");
        cue_item.cue = Some(crate::CueRef {
            index: 1,
            title: "月半小夜曲".to_string(),
            performer: Some("李克勤".to_string()),
            start_ms: 0,
            end_ms: None,
        });
        let items = vec![
            item(None, None, "/music/稻香.mp3"),
            cue_item,
            item(Some("Greatest Hits"), Some(1), "/y.flac"),
        ];
        let all = [0, 1, 2];
        assert_eq!(filter_order(&items, all, "", |_| None), vec![0, 1, 2]);
        assert_eq!(
            filter_order(&items, all, "稻香", |_| None),
            vec![0],
            "按路径"
        );
        assert_eq!(
            filter_order(&items, all, "greatest", |_| None),
            vec![1, 2],
            "按专辑，大小写不敏感"
        );
        assert_eq!(
            filter_order(&items, all, "小夜曲", |_| None),
            vec![1],
            "按 CUE 分轨标题"
        );
        assert_eq!(
            filter_order(&items, all, "克勤", |_| None),
            vec![1],
            "按 CUE 表演者"
        );
        let cached = |it: &PlaylistItem| {
            (it.path == *"/y.flac")
                .then(|| (Some("牛仔很忙".to_string()), Some("周杰伦".to_string())))
        };
        assert_eq!(
            filter_order(&items, all, "牛仔", cached),
            vec![2],
            "按缓存标题"
        );
        assert_eq!(
            filter_order(&items, all, "杰伦", cached),
            vec![2],
            "按缓存艺人"
        );
        // CUE 分轨标题里也含「夜曲」：即使缓存没命中，按分轨标题也能搜到第 1 条。
        assert_eq!(filter_order(&items, all, "夜曲", cached), vec![1]);
        assert_eq!(
            filter_order(&items, all, "查无此曲", cached),
            Vec::<usize>::new()
        );
        // 索引越界的条目直接跳过，不 panic。
        assert_eq!(filter_order(&items, [0, 9], "稻香", cached), vec![0]);
    }

    /// 过滤态移动：越界停住；当前选中不在结果里时，向下落第一条、向上落最后一条。
    #[test]
    fn step_in_filter_walks_the_filtered_order() {
        let filter = [10, 20, 30];
        assert_eq!(step_in_filter(&filter, Some(10), 1), Some(20));
        assert_eq!(step_in_filter(&filter, Some(30), 1), Some(30), "末尾停住");
        assert_eq!(step_in_filter(&filter, Some(20), -1), Some(10));
        assert_eq!(step_in_filter(&filter, Some(10), -1), Some(10), "开头停住");
        assert_eq!(step_in_filter(&filter, Some(99), 1), Some(10));
        assert_eq!(step_in_filter(&filter, Some(99), -1), Some(30));
        assert_eq!(step_in_filter(&filter, None, 1), Some(10));
        assert_eq!(step_in_filter(&[], Some(1), 1), None);
    }

    /// 折叠状态只保留条目里仍存在的专辑。
    #[test]
    fn existing_albums_uses_sentinel_for_missing() {
        let items = [item(Some("A"), None, "/1"), item(None, None, "/2")];
        let existing = existing_albums(&items);
        assert!(existing.contains("A"));
        assert!(existing.contains(""), "无专辑 = 空串哨兵");
        assert!(!existing.contains("B"));
    }
}
