//! # 封面墙网格导航（纯逻辑，三产品共用）
//!
//! 原两款 TUI 各自实现一份网格导航，语义已经分叉过一次（放大封面后
//! 一端缺左右键、翻页按「格」滚动导致第二屏错位半行）。这里把边界
//! 语义只定义一次，按键映射留在各产品的按键层：
//!
//! - 左右在**本行内**移动，行首左移 / 行尾右移**不换行**（换到上一行
//!   末尾会让人找不到光标去了哪）；
//! - 上下按行移动（±cols），越界钳到最后一张；
//! - 翻页按行：翻一屏 = 前进「可视行数」行，选中落到新页首格；
//! - `scroll` 是**起始行**（不是起始格）——按格滚动会让第二屏错位半行，
//!   每行多格时非常扎眼。

/// 封面墙网格几何与滚动规则（纯数据，无 UI 依赖）。
///
/// `cols`：每行列数（0 按 1 处理）；
/// `visible`：可视**格**数（= 列数 × 可视行数）；
/// `count`：专辑总数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoverGrid {
    /// 每行列数（至少 1）。
    pub cols: usize,
    /// 可视格数（列数 × 可视行数）。
    pub visible: usize,
    /// 专辑总数。
    pub count: usize,
}

impl CoverGrid {
    /// 构造网格；`cols` 归一为至少 1（未渲染前渲染侧写入 0 时按键仍可用）。
    pub fn new(cols: usize, visible: usize, count: usize) -> Self {
        Self {
            cols: cols.max(1),
            visible,
            count,
        }
    }

    /// 可视行数（至少 1）。
    pub fn visible_rows(&self) -> usize {
        (self.visible / self.cols).max(1)
    }

    /// 总行数。
    pub fn total_rows(&self) -> usize {
        self.count.div_ceil(self.cols)
    }

    /// 选中项上界钳制。
    pub fn clamp_sel(&self, sel: usize) -> usize {
        sel.min(self.count.saturating_sub(1))
    }

    /// 起始行上界钳制。
    pub fn clamp_scroll(&self, scroll: usize) -> usize {
        scroll.min(self.total_rows().saturating_sub(1))
    }

    /// 让选中项所在行滚入可视窗（按行）；选中在某行内时该行整体可见。
    pub fn scroll_into_view(&self, sel: usize, scroll: usize) -> usize {
        let sel_row = sel / self.cols;
        let mut next = scroll;
        if sel_row < next {
            next = sel_row;
        }
        let visible_rows = self.visible_rows();
        if sel_row >= next + visible_rows {
            next = sel_row + 1 - visible_rows;
        }
        next.min(self.total_rows().saturating_sub(1))
    }

    /// 渲染前兜底：把越界的 sel / scroll 钳回，并保证选中项所在行可见。
    /// 返回 `(sel, scroll)`。
    pub fn normalize(&self, sel: usize, scroll: usize) -> (usize, usize) {
        let sel = self.clamp_sel(sel);
        let scroll = self.clamp_scroll(scroll);
        (sel, self.scroll_into_view(sel, scroll))
    }

    /// 上移一行（行首不再越界）。
    pub fn up(&self, sel: usize) -> usize {
        sel.saturating_sub(self.cols)
    }

    /// 下移一行（越界钳到最后一张）。
    pub fn down(&self, sel: usize) -> usize {
        (sel + self.cols).min(self.count.saturating_sub(1))
    }

    /// 本行内左移一格；行首不动。
    pub fn left(&self, sel: usize) -> usize {
        if sel.is_multiple_of(self.cols) {
            sel
        } else {
            sel - 1
        }
    }

    /// 本行内右移一格；行尾或已是最后一首则不动（不换行）。
    pub fn right(&self, sel: usize) -> usize {
        let at_row_end = sel % self.cols == self.cols - 1;
        if !at_row_end && sel + 1 < self.count {
            sel + 1
        } else {
            sel
        }
    }

    /// 向下一页：返回 `(新起始行, 新选中)`；选中落到新页首格。
    pub fn page_down(&self, scroll: usize) -> (usize, usize) {
        let last_row = self.total_rows().saturating_sub(1);
        let scroll = (scroll + self.visible_rows()).min(last_row);
        (
            scroll,
            (scroll * self.cols).min(self.count.saturating_sub(1)),
        )
    }

    /// 向上一页：返回 `(新起始行, 新选中)`；选中落到新页首格。
    pub fn page_up(&self, scroll: usize) -> (usize, usize) {
        let scroll = scroll.saturating_sub(self.visible_rows());
        (
            scroll,
            (scroll * self.cols).min(self.count.saturating_sub(1)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::CoverGrid;

    /// 7 张专辑、3 列、可视 3 行：左右不换行、上下按行、翻页按行。
    #[test]
    fn grid_navigation_stays_within_rows_and_pages_by_row() {
        let grid = CoverGrid::new(3, 9, 7);
        assert_eq!(grid.total_rows(), 3);
        assert_eq!(grid.visible_rows(), 3);
        // 左右：0 → 1 → 2，行尾右移不动。
        assert_eq!(grid.right(0), 1);
        assert_eq!(grid.right(1), 2);
        assert_eq!(grid.right(2), 2);
        // 行首左移不动。
        assert_eq!(grid.left(2), 1);
        assert_eq!(grid.left(1), 0);
        assert_eq!(grid.left(0), 0);
        // 上下按行；下行越界钳到最后一张（6）。
        assert_eq!(grid.down(0), 3);
        assert_eq!(grid.down(3), 6);
        assert_eq!(grid.down(4), 6);
        assert_eq!(grid.up(6), 3);
        assert_eq!(grid.up(3), 0);
        assert_eq!(grid.up(0), 0);
        // 最后一格（行尾）右移不动。
        assert_eq!(grid.right(6), 6);
        // 翻页按行：下翻到末行起始（scroll=2）选中 6；上翻回 0。
        assert_eq!(grid.page_down(0), (2, 6));
        assert_eq!(grid.page_up(2), (0, 0));
        assert_eq!(grid.page_up(0), (0, 0));
    }

    /// scroll 是起始行：选中走两行后 scroll 跟上；归位时 scroll 跟回。
    #[test]
    fn scroll_follows_selected_row() {
        // 12 张、3 列 = 4 行；可视 6 格 = 2 行。
        let grid = CoverGrid::new(3, 6, 12);
        assert_eq!(grid.visible_rows(), 2);
        assert_eq!(grid.scroll_into_view(3, 0), 0, "第 2 行仍在窗内");
        assert_eq!(
            grid.scroll_into_view(6, 0),
            1,
            "第 3 行越出 2 行窗 → 滚一行"
        );
        assert_eq!(grid.scroll_into_view(0, 1), 0, "回到首行 → scroll 跟回");
    }

    /// 渲染前兜底：列表变短后越界的 sel/scroll 被钳回且选中可见。
    #[test]
    fn normalize_clamps_stale_selection_and_scroll() {
        let grid = CoverGrid::new(3, 9, 4);
        // sel=99 越界 → 3；scroll=99 越界 → 最后一行（1），选中行 1 可见。
        assert_eq!(grid.normalize(99, 99), (3, 1));
        // 选中首行、scroll 在末行 → scroll 拉回 0。
        assert_eq!(grid.normalize(0, 1), (0, 0));
        // 0 张时不 panic。
        let empty = CoverGrid::new(3, 9, 0);
        assert_eq!(empty.normalize(5, 5), (0, 0));
    }
}
