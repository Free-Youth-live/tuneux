//! # 列表滚动的算术（与音频、界面都无关）
//!
//! 「选中行滚出可视窗时偏移该改成多少」「让选中行居中时偏移该是多少」只和
//! 三个整数有关。此前两款 TUI 的播放列表各自实现，收口于此；播放列表之外的
//! 列表（封面墙等）同样可用。本模块不持有任何状态。

/// 让第 `pos` 行尽量落在可视窗中间时的滚动偏移。
///
/// 行数或可视行数为 0（无可滚动）返回 `None`，调用方保持原偏移。
/// 偏移不超过 `row_count - visible`（末尾不留空白）。
pub fn centered(pos: usize, row_count: usize, visible: usize) -> Option<usize> {
    if row_count == 0 || visible == 0 {
        return None;
    }
    let max_scroll = row_count.saturating_sub(visible);
    Some(pos.saturating_sub(visible / 2).min(max_scroll))
}

/// 让第 `pos` 行进入可视窗所需的滚动偏移：在窗上方 → 偏移设为该行；在窗下方 →
/// 使其成为窗的最后一行；本来就在窗内 → 偏移不变。返回 `Some(新偏移)`。
///
/// 可视行数为 0 返回 `None`（没有「可见」可言），调用方保持原偏移。
pub fn ensure_visible(pos: usize, scroll: usize, visible: usize) -> Option<usize> {
    if visible == 0 {
        return None;
    }
    if pos < scroll {
        return Some(pos);
    }
    if pos >= scroll + visible {
        return Some(pos.saturating_sub(visible) + 1);
    }
    Some(scroll)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 居中：选中行两侧大致对称；靠近两端时贴边不留空白。
    #[test]
    fn centered_keeps_selection_in_middle_and_clamps_at_ends() {
        assert_eq!(centered(10, 30, 6), Some(7), "10 - 3");
        assert_eq!(centered(1, 30, 6), Some(0), "顶部贴边");
        assert_eq!(centered(29, 30, 6), Some(24), "底部贴边：30 - 6");
        assert_eq!(centered(3, 4, 6), Some(0), "可视行数多于总行数：偏移为 0");
        assert_eq!(centered(3, 0, 6), None, "无行");
        assert_eq!(centered(3, 10, 0), None, "可视高度为 0");
    }

    /// 滚入可视窗：上方拉到该行，下方使其成为末行，窗内不动。
    #[test]
    fn ensure_visible_pulls_row_into_window() {
        assert_eq!(ensure_visible(2, 5, 10), Some(2), "在窗上方");
        assert_eq!(ensure_visible(15, 5, 10), Some(6), "在窗下方：15 - 10 + 1");
        assert_eq!(ensure_visible(7, 5, 10), Some(5), "窗内不动");
        assert_eq!(ensure_visible(14, 5, 10), Some(5), "恰在窗的末行，不动");
        assert_eq!(ensure_visible(3, 0, 0), None, "可视高度为 0");
        assert_eq!(ensure_visible(0, 0, 1), Some(0));
    }
}
