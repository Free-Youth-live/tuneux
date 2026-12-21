//! 时间工具（纯数据变换，供各发行版共享）。
//!
//! - [`hms_parts`]：把整秒分解为（时, 分, 秒）；
//! - [`fmt_clock`]：秒 → `M:SS` / `H:MM:SS`，三产品共用的显示格式
//!   （2026-12-20 起：原三份同实现的 `fmt_time` 收口于此，取整与格式由
//!   跨产品一致性驱动，不再各写一份）。

/// 把非负整秒分解为（时, 分, 秒）。
///
/// 输入应为调用方已取整的秒数（f64 → u64 的取整策略由调用方决定）；
/// 例：`hms_parts(3675)` = `(1, 1, 15)`，`hms_parts(59)` = `(0, 0, 59)`。
pub fn hms_parts(total_secs: u64) -> (u64, u64, u64) {
    (total_secs / 3600, (total_secs % 3600) / 60, total_secs % 60)
}

/// 秒 → `M:SS`，满一小时 `H:MM:SS`（四舍五入到秒；负数与 NaN 按 0）。
///
/// 三产品的时间显示与属性弹窗的时长行共用；各产品的 `fmt_time` 只是别名。
pub fn fmt_clock(secs: f64) -> String {
    let (h, m, s) = hms_parts((secs.max(0.0) + 0.5) as u64);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decomposes_boundaries() {
        assert_eq!(hms_parts(0), (0, 0, 0));
        assert_eq!(hms_parts(59), (0, 0, 59));
        assert_eq!(hms_parts(60), (0, 1, 0));
        assert_eq!(hms_parts(3599), (0, 59, 59));
        assert_eq!(hms_parts(3600), (1, 0, 0));
        assert_eq!(hms_parts(3675), (1, 1, 15));
        assert_eq!(hms_parts(86_399), (23, 59, 59));
        // 超过一天的时长（长播放列表累计场景）：小时位无上限增长。
        assert_eq!(hms_parts(90_000), (25, 0, 0));
    }

    /// 四舍五入到秒；不满一小时 `M:SS`，满一小时 `H:MM:SS`；负数与 NaN 按 0。
    #[test]
    fn fmt_clock_rounds_and_promotes_hours() {
        assert_eq!(fmt_clock(0.0), "0:00");
        assert_eq!(fmt_clock(59.6), "1:00");
        assert_eq!(fmt_clock(232.4), "3:52");
        assert_eq!(fmt_clock(3725.0), "1:02:05");
        assert_eq!(fmt_clock(-3.0), "0:00");
        assert_eq!(fmt_clock(f64::NAN), "0:00");
    }
}
