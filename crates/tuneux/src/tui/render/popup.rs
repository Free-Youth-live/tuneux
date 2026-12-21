//! # 弹窗绘制
//!
//! 职责：覆盖在主界面之上的弹窗组件：`draw_about`（"关于"弹窗，
//! `?` 唤起）与 `draw_properties`（当前曲目属性，`i` / Alt+Enter 唤起）。
//!
//! 说明：浏览器/播放列表的"/ 关键词"搜索框不是弹窗，而是内嵌在
//! 各面板顶部的 1 行输入框，随所属面板放在 panels.rs 中。

use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};

use crate::tui::palette;
use tuneux_mediax::metadata::PropertyRowKind;

/// 弹窗底：清掉下层内容后按主题重铺底色/字色。
///
/// 弹窗先 Clear 再画，若只清不铺，未显式着色的行会落到终端默认配色上——
/// 浅色主题（浅底深字）在深色终端里会出现深色弹窗 + 深字不可读。这里统一
/// 用主题底色/字色铺满弹窗区，保证任意终端下弹窗同主题。
fn paint_popup_base(frame: &mut ratatui::Frame, area: Rect) {
    let pal = palette::pal();
    let mut style = Style::default();
    if let Some(bg) = pal.bg {
        style = style.bg(bg);
    }
    if let Some(fg) = pal.fg {
        style = style.fg(fg);
    }
    frame.render_widget(ratatui::widgets::Clear, area);
    frame.render_widget(Block::default().style(style), area);
}

/// "关于"弹窗：居中显示版本号、简介、特性、开源声明与版权。
///
/// 由 `?` 键唤起，覆盖在主界面之上；任意键关闭（见 `App::handle_key`）。
/// 版本号取编译期的 `CARGO_PKG_VERSION`，与 Cargo.toml 保持一致，
/// 避免手工写死导致版本漂移。
pub(super) fn draw_about(frame: &mut ratatui::Frame, area: Rect, i18n: &tuneux_commonx::I18n) {
    // 弹窗尺寸：宽度不超过 66 列，高度不超过 19 行（内容恰好放得下）。
    let box_w = area.width.min(66);
    let box_h = area.height.min(19);
    let box_area = Rect {
        x: area.x + (area.width.saturating_sub(box_w)) / 2,
        y: area.y + (area.height.saturating_sub(box_h)) / 2,
        width: box_w,
        height: box_h,
    };
    // 清空弹窗区域（避免下层叠字）并按主题重铺底色/字色。
    paint_popup_base(frame, box_area);
    let block = Block::default().borders(Borders::ALL).title(Span::styled(
        format!(" {} ", i18n.t("panel.about")),
        Style::default()
            .fg(palette::pal().chrome)
            .add_modifier(Modifier::BOLD),
    ));
    let inner = block.inner(box_area);
    frame.render_widget(block, box_area);

    let version = env!("CARGO_PKG_VERSION");
    let lines = vec![
        Line::from(vec![
            // 商标：tuneux 为**未注册**商标 → \u{2122}（™，普通文本商标符号）；
            // 用转义写法与紧随的作者标记 \u{00AE}（®）保持同族，避免文件编码差异。
            Span::styled(
                format!("tuneux\u{2122} v{version}"),
                Style::default()
                    .fg(palette::pal().title_fg.unwrap_or(Color::Yellow))
                    .add_modifier(Modifier::BOLD),
            ),
            // 商标：紧随版本号之后，青色加粗；\u{00AE} 是普通文本注册商标符号 ®
            Span::styled(
                "  不羁的青春\u{00AE} FreeYouth\u{00AE}",
                Style::default()
                    .fg(palette::pal().chrome)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(i18n.t("about.description").into_owned()),
        Line::from(""),
        Line::from(i18n.t("about.formats").into_owned()),
        Line::from(i18n.t("about.offline").into_owned()),
        Line::from(""),
        Line::from(i18n.t("about.license").into_owned()),
        Line::from(i18n.t("about.deps").into_owned()),
        Line::from(i18n.t("about.dep_audio").into_owned()),
        Line::from(i18n.t("about.dep_ui").into_owned()),
        Line::from(i18n.t("about.dep_common").into_owned()),
        Line::from(i18n.t("about.dep_plugin").into_owned()),
        Line::from(i18n.t("about.dep_platform").into_owned()),
        Line::from(""),
        // \u{00A9} 是普通文本版权符号（非 emoji 变体 \u{00A9}\u{FE0F}），
        // 与周围文字同号同宽，避免在部分终端上被渲染成大号 emoji 图标。
        Line::from("\u{00A9} 不羁的青春（FreeYouth）"),
        Line::from(""),
        Line::from(Span::styled(
            i18n.t("about.close").into_owned(),
            Style::default().fg(palette::pal().dim),
        )),
    ];
    frame.render_widget(Paragraph::new(lines), inner);
}

/// 按 unicode 显示宽截断（CJK 算 2 列）：超长路径 / 标题防撑破弹窗。
fn trunc(s: &str, w: usize) -> String {
    use unicode_width::UnicodeWidthChar;
    let mut out = String::new();
    let mut used = 0usize;
    for ch in s.chars() {
        let cw = ch.width().unwrap_or(0);
        if used + cw > w.saturating_sub(1) {
            out.push('…');
            return out;
        }
        out.push(ch);
        used += cw;
    }
    out
}

/// 当前曲目属性弹窗：标签（标题/歌手/专辑/曲序）+ 技术参数（编码/码率/
/// 采样率/位深/声道/时长）+ 文件路径。`i` / Alt+Enter 唤起，任意键关闭。
pub(super) fn draw_properties(
    frame: &mut ratatui::Frame,
    area: Rect,
    app: &crate::tui::app::App,
    i18n: &tuneux_commonx::I18n,
) {
    let box_w = area.width.min(64);
    // 最多 14 行内容（标题 / 艺人 / 专辑 / 最多 7 行扩展标签 / 技术信息 / 时长 / 路径 /
    // 关闭提示）+ 2 行边框；15 行时全标签曲目会把路径和提示挤掉。
    let box_h = area.height.min(18);
    let box_area = Rect {
        x: area.x + (area.width.saturating_sub(box_w)) / 2,
        y: area.y + (area.height.saturating_sub(box_h)) / 2,
        width: box_w,
        height: box_h,
    };
    paint_popup_base(frame, box_area);
    let block = Block::default().borders(Borders::ALL).title(Span::styled(
        format!(" {} ", i18n.t("popup.properties")),
        Style::default()
            .fg(palette::pal().chrome)
            .add_modifier(Modifier::BOLD),
    ));
    let inner = block.inner(box_area);
    frame.render_widget(block, box_area);

    let dim = Style::default().fg(palette::pal().dim);
    let mut lines: Vec<Line> = Vec::new();
    // 引擎回落：FFmpeg 长尾曲目的文件探测只有兜底记录（技术字段全
    // None）时，用后端 open 实测的源参数补缺（元数据优先，码率不补）。
    // 弹窗只针对当前播放曲目，引擎快照即此文件参数。
    let overlaid = app
        .current_metadata
        .clone()
        .map(|md| md.overlaid_with_engine_params(app.engine.as_ref().and_then(|e| e.src_params())));
    // 行的文字与顺序由 mediax 统一给出（三产品逐字一致，含「标签: 值」分隔）；
    // 这里只按行类上色、按弹窗宽度截断。
    match &overlaid {
        None => lines.push(Line::styled(
            i18n.t("msg.empty").into_owned(),
            Style::default().fg(palette::pal().dim),
        )),
        Some(md) => {
            let w = inner.width as usize;
            for row in md.property_rows(app.current_file_path(), |k| i18n.t(k).into_owned()) {
                let style = if row.kind == PropertyRowKind::Tag {
                    Style::default()
                } else {
                    dim
                };
                lines.push(Line::styled(trunc(&row.text, w), style));
            }
        }
    }
    let hint = Line::styled(
        i18n.t("about.close").into_owned(),
        Style::default().fg(palette::pal().dim),
    );
    lines.push(hint);
    frame.render_widget(Paragraph::new(lines), inner);
}

#[cfg(test)]
mod tests {
    use super::draw_properties;

    /// 把属性弹窗画到 100×24 的测试后端，返回去掉空白的整屏文本。
    fn rendered(app: &crate::tui::app::App) -> String {
        let i18n = tuneux_commonx::build_i18n("zh", crate::config::zh_table());
        tuneux_displayx::render_compact_text(100, 24, |frame| {
            draw_properties(frame, ratatui::layout::Rect::new(0, 0, 100, 24), app, &i18n)
        })
        .expect("基础版属性弹窗应可绘制")
    }

    /// 属性弹窗的扩展标签行：有则显示（专辑艺术家 / 日期 / 碟号 / 曲号 / 作曲 / 指挥 /
    /// 演奏者）；与艺人相同的专辑艺术家不单列；编码名原样带出（`DSD128`）；
    /// 全部标签都在时路径与关闭提示仍画得出来。
    #[test]
    fn properties_popup_lists_extended_tags() {
        let config = crate::config::Config::default();
        let mut app = crate::tui::app::App::new(&config);
        // 路径行取自播放列表的当前条目（current_file_path）。
        app.playlist.add(crate::playlist::PlaylistItem {
            path: std::path::PathBuf::from("/m/a.dsf"),
            album: None,
            track_number: None,
            cue: None,
        });
        app.playlist.set_current(0);
        app.current_metadata = Some(tuneux_mediax::metadata::TrackMetadata {
            title: Some("曲".to_string()),
            artist: Some("甲".to_string()),
            album_artist: Some("甲".to_string()),
            album: Some("专辑".to_string()),
            track_number: Some(3),
            disc_number: Some(1),
            disc_total: Some(2),
            date: Some("2001-05-03".to_string()),
            composer: Some("巴赫".to_string()),
            conductor: Some("克伦佩勒".to_string()),
            performer: Some("格伦·古尔德".to_string()),
            codec: Some("DSD128".to_string()),
            ..Default::default()
        });
        let text = rendered(&app);
        for expected in [
            "日期: 2001-05-03",
            "碟号: 1/2",
            "曲号: 3",
            "作曲: 巴赫",
            "指挥: 克伦佩勒",
            "演奏者: 格伦·古尔德",
            "编码: DSD128",
            "/m/a.dsf",
        ] {
            let expected = expected.replace(' ', "");
            assert!(
                text.contains(&expected),
                "属性弹窗应包含 {expected:?}\n{text}"
            );
        }
        assert!(!text.contains("专辑艺术家"), "专辑艺术家与艺人相同，不单列");

        // 属性行请求的每个语言表键都必须在中文表里——缺键时界面会原样显示键名
        //（守卫只查「英文表 ⊇ 中文表」，查不出这一向）。
        let i18n = tuneux_commonx::build_i18n("zh", crate::config::zh_table());
        for key in tuneux_mediax::metadata::PROPERTY_ROW_KEYS {
            assert_ne!(i18n.t(key), *key, "基础版中文表缺键 {key}");
        }

        // 没有扩展标签的曲目：一行都不多画。
        app.current_metadata = Some(tuneux_mediax::metadata::TrackMetadata {
            title: Some("曲".to_string()),
            artist: Some("甲".to_string()),
            ..Default::default()
        });
        let text = rendered(&app);
        for absent in [
            "日期:",
            "碟号:",
            "曲号:",
            "作曲:",
            "指挥:",
            "演奏者:",
            "专辑艺术家",
        ] {
            assert!(!text.contains(absent), "{absent:?} 不应出现");
        }
    }
}
