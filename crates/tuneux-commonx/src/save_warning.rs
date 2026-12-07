//! # 保存结果提示
//!
//! 各产品共享「非 UTF-8 路径跳过数量」的一次性提示机制；保存与界面呈现仍由产品负责。

use crate::i18n::I18n;

/// 把保存结果转换为一次性提示：仅在成功保存、跳过数大于零且本次运行尚未提示时返回文案。
/// 保存失败、零跳过或已经提示过均返回 `None`。
pub fn non_utf8_save_message<E>(
    result: Result<usize, E>,
    i18n: &I18n,
    warned: &mut bool,
) -> Option<String> {
    let skipped = match result {
        Ok(skipped) if skipped > 0 && !*warned => skipped,
        _ => return None,
    };
    *warned = true;
    Some(
        i18n.t("msg.m3u_skipped")
            .replace("{}", &skipped.to_string()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::LangTable;

    fn i18n() -> I18n {
        I18n::new(
            LangTable::default(),
            LangTable::parse("msg.m3u_skipped = \"skipped {}\"\n"),
        )
    }

    #[test]
    fn positive_skip_count_warns_only_once() {
        let i18n = i18n();
        let mut warned = false;
        assert_eq!(
            non_utf8_save_message(Ok::<usize, ()>(0), &i18n, &mut warned),
            None
        );
        assert_eq!(
            non_utf8_save_message(Ok::<usize, ()>(2), &i18n, &mut warned).as_deref(),
            Some("skipped 2")
        );
        assert!(warned);
        assert_eq!(
            non_utf8_save_message(Ok::<usize, ()>(3), &i18n, &mut warned),
            None
        );
    }

    #[test]
    fn save_error_does_not_consume_warning() {
        let i18n = i18n();
        let mut warned = false;
        assert_eq!(
            non_utf8_save_message(Err::<usize, _>("io"), &i18n, &mut warned),
            None
        );
        assert!(!warned);
        assert!(non_utf8_save_message(Ok::<usize, ()>(1), &i18n, &mut warned).is_some());
    }
}
