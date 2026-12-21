//! # 两步确认（危险操作的「再做一次确认」窗口）
//!
//! 清空 / 删除一类不可撤销的操作不弹窗打断，而是「第一次给出提示并布防，
//! 窗口期内再做一次才执行」——与双 TUI `x` 清空播放列表同口径（008：两次确认，
//! 第二次须在 5 秒内）。本模块只做时刻判定、不持有任何 UI 状态：布防标记
//!（`Option<Instant>`）由产品层自己保存。

use std::time::{Duration, Instant};

/// 默认确认窗口：与提示条同寿命（5 秒），避免「提示早消失了、几分钟后随手一按
/// 仍无提示执行」。
pub const CONFIRM_WINDOW: Duration = Duration::from_secs(5);

/// 两步确认一次判定的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmStep {
    /// 第一次（或上一次布防已过期）：已重新布防，提示用户再操作一次确认。
    Armed,
    /// 窗口期内第二次：确认执行（布防随之清除，不会连续触发）。
    Confirmed,
}

/// 判定一次：未布防或布防已过期 → 记下本次时刻并返回 [`ConfirmStep::Armed`]；
/// 窗口期内 → 清除布防并返回 [`ConfirmStep::Confirmed`]。
pub fn two_step(pending: &mut Option<Instant>, now: Instant) -> ConfirmStep {
    if pending.is_some_and(|at| now.saturating_duration_since(at) < CONFIRM_WINDOW) {
        *pending = None;
        ConfirmStep::Confirmed
    } else {
        *pending = Some(now);
        ConfirmStep::Armed
    }
}

/// 取消布防：操作对象变了（切换 / 新建 / 复制了列表）或打开了弹窗时调用，
/// 防止「对 A 布防、却在 B 上确认」。
pub fn cancel(pending: &mut Option<Instant>) {
    *pending = None;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 窗口内第二次确认，且确认后布防清除（第三次重新布防）。
    #[test]
    fn second_step_within_window_confirms_then_rearms() {
        let start = Instant::now();
        let mut pending = None;
        assert_eq!(two_step(&mut pending, start), ConfirmStep::Armed);
        assert_eq!(
            two_step(
                &mut pending,
                start + CONFIRM_WINDOW - Duration::from_millis(1)
            ),
            ConfirmStep::Confirmed
        );
        assert!(pending.is_none(), "确认后布防清除");
        assert_eq!(
            two_step(&mut pending, start + CONFIRM_WINDOW),
            ConfirmStep::Armed
        );
    }

    /// 过期后不确认，重新布防；`cancel` 清除布防。
    #[test]
    fn expired_or_cancelled_does_not_confirm() {
        let start = Instant::now();
        let mut pending = Some(start);
        assert_eq!(
            two_step(&mut pending, start + CONFIRM_WINDOW),
            ConfirmStep::Armed,
            "恰好到窗口边界即过期"
        );
        cancel(&mut pending);
        assert!(pending.is_none());
        assert_eq!(
            two_step(&mut pending, start + CONFIRM_WINDOW),
            ConfirmStep::Armed
        );
    }
}
