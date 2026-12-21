//! # 持久化开关（测试隔离）
//!
//! 两款 TUI 的单元测试并行跑在同一个测试二进制里，而配置与播放列表状态落在
//! 测试二进制旁的便携文件上：哪个测试触发了保存，就把别的测试刚构造出来的
//! 「启动状态」污染掉——2026-12-20 fx 的搜索过滤测试因此读到别的测试存下的
//! 一首曲目而偶发失败。
//!
//! 约定：产品代码在经**全局路径**读写磁盘之前调用 [`enabled`]，传入
//! `cfg!(test)`——正式构建恒为开；测试构建默认关，只有显式包在
//! [`with_persistence`] 里的测试才真正读写（线程局部，互不影响）。
//! 按显式路径读写的配置单测（`*_to(&tmp, …)` / `load_from(path)`）不经此开关。

use std::cell::Cell;

thread_local! {
    static ENABLED: Cell<bool> = const { Cell::new(false) };
}

/// 当前线程是否应读写磁盘上的持久化状态。
///
/// `product_is_test_build` 传 `cfg!(test)`：正式构建恒 `true`；测试构建默认
/// `false`，除非正处在 [`with_persistence`] 之内。
pub fn enabled(product_is_test_build: bool) -> bool {
    !product_is_test_build || ENABLED.with(|cell| cell.get())
}

/// 在本线程临时打开持久化执行 `body`（测试里验证「保存 → 重载」时用）；
/// 返回前恢复原状，即使 `body` panic 也不会把开关漏在其他测试那里。
pub fn with_persistence<T>(body: impl FnOnce() -> T) -> T {
    struct Reset(bool);
    impl Drop for Reset {
        fn drop(&mut self) {
            ENABLED.with(|cell| cell.set(self.0));
        }
    }
    let previous = ENABLED.with(|cell| cell.replace(true));
    let _reset = Reset(previous);
    body()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 正式构建（`is_test_build == false`）恒开；测试构建默认关，
    /// `with_persistence` 内打开、返回后恢复。
    #[test]
    fn test_builds_are_isolated_unless_opted_in() {
        assert!(enabled(false), "正式构建恒开");
        assert!(!enabled(true), "测试构建默认关");
        with_persistence(|| {
            assert!(enabled(true), "显式打开后可读写");
            assert!(enabled(false), "正式构建不受开关影响");
        });
        assert!(!enabled(true), "返回后恢复");
    }

    /// `body` panic 时开关也恢复（用 catch_unwind 验证）。
    #[test]
    fn panic_inside_restores_switch() {
        with_persistence(|| {
            let result = std::panic::catch_unwind(|| {
                with_persistence(|| {
                    panic!("故意失败");
                })
            });
            assert!(result.is_err());
            assert!(enabled(true), "外层仍打开：内层 panic 不影响外层的开关状态");
        });
        assert!(!enabled(true), "全部返回后已恢复");
    }
}
