//! # 弹窗绘制
//!
//! 覆盖在主界面之上的弹窗组件：关于（draw_about，? 键唤起，任意键关闭）、
//! 均衡器（draw_equalizer）、压缩器（draw_compressor）、皮肤/语言选择器、
//! 属性、快捷键一览（菜单表生成）、书签列表、插件管理页。

use ratatui::{
    layout::{Alignment, Rect},
    style::Modifier,
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};

use super::{draw_shadow, pal_style, panel_border};
use crate::tui::app::App;
use crate::tui::theme::Palette;
use tuneux_corex as audio;
use tuneux_mediax::metadata::PropertyRowKind;

/// 皮肤选择器弹窗：按共享主题顺序排列，内置藏青位于第五位；
/// 高亮项即时预览，当前生效项标 √；Enter 确认并持久化、Esc 取消恢复原样。
pub(super) fn draw_skin_picker(frame: &mut ratatui::Frame, area: Rect, app: &App, pal: &Palette) {
    let rows = app.skins.len() + 1; // +1 = 内置藏青
    let box_w = area.width.min(44);
    let box_h = area.height.min(rows as u16 + 6);
    let box_area = Rect {
        x: area.x + (area.width.saturating_sub(box_w)) / 2,
        y: area.y + (area.height.saturating_sub(box_h)) / 2,
        width: box_w,
        height: box_h,
    };
    draw_shadow(frame, box_area);
    frame.render_widget(Clear, box_area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(pal.border_type)
        .border_style(panel_border(pal, true))
        .title(format!(" {} ", app.i18n.t("panel.skin")))
        .style(pal_style(None, pal.bg));
    let inner = block.inner(box_area);
    frame.render_widget(block, box_area);

    let fg = pal_style(pal.fg, pal.bg);
    let accent = pal_style(pal.border, pal.bg).add_modifier(Modifier::BOLD);
    let mut lines: Vec<Line> = vec![Line::from("")];
    for i in 0..rows {
        // 行首光标：高亮行 ▶；行尾 √ 标记当前生效项。
        let cursor = if app.skin_picker_sel == i {
            "▶ "
        } else {
            "  "
        };
        let name = if i == crate::tui::app::builtin_skin_index(&app.skins) {
            app.i18n.t("skin.default_navy").into_owned().to_string()
        } else {
            crate::tui::app::skin_by_index(&app.skins, i)
                .map(|skin| skin.name.clone())
                .unwrap_or_default()
        };
        let cur = if app.skin_sel == i { " √" } else { "" };
        let mut style = fg;
        if app.skin_picker_sel == i {
            style = style.add_modifier(Modifier::REVERSED);
        }
        lines.push(Line::from(vec![
            Span::styled(format!("{cursor}{name}"), style),
            Span::styled(cur, accent),
        ]));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        app.i18n.t("skin.hint").into_owned(),
        fg.add_modifier(Modifier::DIM),
    )));
    frame.render_widget(Paragraph::new(lines), inner);
}

/// "关于"弹窗：居中显示品牌、版本、格式、离线承诺、开源依赖、许可与版权。
/// 由 `?` 键唤起，覆盖在主界面之上；任意键关闭。
pub(super) fn draw_about(
    frame: &mut ratatui::Frame,
    area: Rect,
    app: &App,
    pal: &Palette,
    _i18n: &tuneux_commonx::I18n,
) {
    // 与基础版同口径：宽度不超过 66 列，高度不超过 19 行。
    let box_w = area.width.min(66);
    let box_h = area.height.min(19);
    let box_area = Rect {
        x: area.x + (area.width.saturating_sub(box_w)) / 2,
        y: area.y + (area.height.saturating_sub(box_h)) / 2,
        width: box_w,
        height: box_h,
    };
    // Clear 清空弹窗区域，避免下层界面透出来造成叠字。
    draw_shadow(frame, box_area);
    frame.render_widget(Clear, box_area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(pal.border_type)
        .border_style(panel_border(pal, true))
        .title(format!(" {} ", app.i18n.t("panel.about")))
        .style(pal_style(None, pal.bg));
    let inner = block.inner(box_area);
    frame.render_widget(block, box_area);

    let version = env!("CARGO_PKG_VERSION");
    let fg = pal_style(pal.fg, pal.bg);
    let dim = fg.add_modifier(Modifier::DIM);
    let accent = pal_style(pal.border, pal.bg).add_modifier(Modifier::BOLD);
    let lines = vec![
        Line::from(Span::styled(app.i18n.t("about.brand"), accent)),
        Line::from(Span::styled(
            format!("v{version} · {} · host ABI v1", app.i18n.t("about.tagline")),
            fg,
        )),
        Line::from(""),
        Line::from(Span::styled(app.i18n.t("about.formats"), fg)),
        Line::from(Span::styled(app.i18n.t("about.offline"), fg)),
        Line::from(""),
        Line::from(Span::styled(app.i18n.t("about.license"), fg)),
        Line::from(Span::styled(app.i18n.t("about.deps"), fg)),
        Line::from(Span::styled(app.i18n.t("about.dep_audio"), fg)),
        Line::from(Span::styled(app.i18n.t("about.dep_ui"), fg)),
        Line::from(Span::styled(app.i18n.t("about.dep_common"), fg)),
        Line::from(Span::styled(app.i18n.t("about.dep_plugin"), fg)),
        Line::from(Span::styled(app.i18n.t("about.dep_platform"), fg)),
        Line::from(""),
        Line::from(Span::styled(app.i18n.t("about.copyright"), fg)),
        Line::from(""),
        Line::from(Span::styled(app.i18n.t("about.close"), dim)),
    ];
    frame.render_widget(Paragraph::new(lines).alignment(Alignment::Center), inner);
}
/// 均衡器面板：10 段增益显示、选中段反白；↑/↓ 调、←/→ 切、e 旁路、u 卸载/加载、Esc 关闭。
pub(super) fn draw_equalizer(frame: &mut ratatui::Frame, area: Rect, app: &App, pal: &Palette) {
    let box_w = area.width.min(56);
    let box_h = area.height.min(17);
    let box_area = Rect {
        x: area.x + (area.width.saturating_sub(box_w)) / 2,
        y: area.y + (area.height.saturating_sub(box_h)) / 2,
        width: box_w,
        height: box_h,
    };
    draw_shadow(frame, box_area);
    frame.render_widget(Clear, box_area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(pal.border_type)
        .border_style(panel_border(pal, true))
        .title(format!(" {} ", app.i18n.t("panel.eq")))
        .style(pal_style(None, pal.bg));
    let inner = block.inner(box_area);
    frame.render_widget(block, box_area);

    let mut lines: Vec<Line> = Vec::new();
    match &app.eq_plugin {
        Some(plugin) => {
            let eq = &plugin.state().eq_slots[app.eq_slot as usize];
            let enabled = eq.enabled();
            lines.push(Line::from(Span::styled(
                if enabled {
                    app.i18n.t("msg.eq_enabled").into_owned()
                } else {
                    app.i18n.t("msg.eq_bypassed").into_owned()
                },
                pal_style(pal.fg, pal.bg).add_modifier(Modifier::BOLD),
            )));
            for i in 0..audio::EQ_BANDS {
                let gain = eq.band(i);
                let selected = i == app.eq_band_sel;
                let text = format!("{:>5}  {}  {:+5.1}", eq_freq_label(i), eq_bar(gain), gain);
                let st = if selected {
                    pal_style(pal.bg, pal.fg)
                } else {
                    pal_style(pal.fg, pal.bg)
                };
                lines.push(Line::from(Span::styled(text, st)));
            }
        }
        None => {
            lines.push(Line::from(Span::styled(
                app.i18n.t("msg.plugin_eq_missing").into_owned(),
                pal_style(pal.fg, pal.bg),
            )));
        }
    }
    lines.push(Line::from(""));
    let hint = if app.eq_plugin.is_some() {
        app.i18n.t("msg.eq_hint").into_owned()
    } else {
        app.i18n.t("msg.eq_hint_load").into_owned()
    };
    lines.push(Line::from(Span::styled(
        hint,
        pal_style(pal.fg, pal.bg).add_modifier(Modifier::DIM),
    )));
    frame.render_widget(Paragraph::new(lines), inner);
}

/// 段频率显示：<1kHz 显示整数 Hz，≥1kHz 显示 x.xk。
fn eq_freq_label(i: usize) -> String {
    let f = audio::EQ_FREQS[i];
    if f >= 1000.0 {
        format!("{:.1}k", f / 1000.0)
    } else {
        format!("{:.0}", f)
    }
}

/// 增益条：-12..+12 dB 映射到 13 格 ASCII（中线 |，正向 =，负向 -，每格 2 dB）。
fn eq_bar(gain: f32) -> String {
    let clamped = gain.clamp(-12.0, 12.0);
    let units = (clamped / 2.0).round() as i32; // -6..=6
    let mut s = String::with_capacity(13);
    for i in -6i32..=6 {
        s.push(if i == 0 {
            '|'
        } else if i > 0 && i <= units {
            '='
        } else if i < 0 && i >= units {
            '-'
        } else {
            ' '
        });
    }
    s
}
/// 压缩器面板：5 个参数显示与选中高亮；↑/↓ 调、←/→ 切、e 旁路、u 卸载/加载、Esc 关闭。
pub(super) fn draw_compressor(frame: &mut ratatui::Frame, area: Rect, app: &App, pal: &Palette) {
    let box_w = area.width.min(44);
    let box_h = area.height.min(11);
    let box_area = Rect {
        x: area.x + (area.width.saturating_sub(box_w)) / 2,
        y: area.y + (area.height.saturating_sub(box_h)) / 2,
        width: box_w,
        height: box_h,
    };
    draw_shadow(frame, box_area);
    frame.render_widget(Clear, box_area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(pal.border_type)
        .border_style(panel_border(pal, true))
        .title(format!(" {} ", app.i18n.t("panel.compressor")))
        .style(pal_style(None, pal.bg));
    let inner = block.inner(box_area);
    frame.render_widget(block, box_area);

    let mut lines: Vec<Line> = Vec::new();
    match &app.comp_plugin {
        Some(plugin) => {
            let c = &plugin.state().comp_slots[app.comp_slot as usize];
            let enabled = c.enabled();
            lines.push(Line::from(Span::styled(
                if enabled {
                    app.i18n.t("msg.eq_enabled").into_owned()
                } else {
                    app.i18n.t("msg.eq_bypassed").into_owned()
                },
                pal_style(pal.fg, pal.bg).add_modifier(Modifier::BOLD),
            )));
            let rows: [(String, String); 5] = [
                (
                    app.i18n.t("msg.comp_threshold").into_owned(),
                    format!("{:.1} dB", c.threshold()),
                ),
                (
                    app.i18n.t("msg.comp_ratio").into_owned(),
                    format!("{:.1} :1", c.ratio()),
                ),
                (
                    app.i18n.t("msg.comp_attack").into_owned(),
                    format!("{:.1} ms", c.attack_ms()),
                ),
                (
                    app.i18n.t("msg.comp_release").into_owned(),
                    format!("{:.1} ms", c.release_ms()),
                ),
                (
                    app.i18n.t("msg.comp_makeup").into_owned(),
                    format!("{:.1} dB", c.makeup()),
                ),
            ];
            for (i, (name, val)) in rows.iter().enumerate() {
                let selected = i == app.comp_param_sel;
                let text = format!("  {name:<4} {val:>10}");
                let st = if selected {
                    pal_style(pal.bg, pal.fg)
                } else {
                    pal_style(pal.fg, pal.bg)
                };
                lines.push(Line::from(Span::styled(text, st)));
            }
        }
        None => {
            lines.push(Line::from(Span::styled(
                app.i18n.t("msg.plugin_comp_missing").into_owned(),
                pal_style(pal.fg, pal.bg),
            )));
        }
    }
    lines.push(Line::from(""));
    let hint = if app.comp_plugin.is_some() {
        app.i18n.t("msg.comp_hint").into_owned()
    } else {
        app.i18n.t("msg.eq_hint_load").into_owned()
    };
    lines.push(Line::from(Span::styled(
        hint,
        pal_style(pal.fg, pal.bg).add_modifier(Modifier::DIM),
    )));
    frame.render_widget(Paragraph::new(lines), inner);
}

/// 语言选择器弹窗：↑/↓ 选语言、Enter 确认立即生效、Esc 取消。
pub(super) fn draw_lang_picker(frame: &mut ratatui::Frame, area: Rect, app: &App, pal: &Palette) {
    let count = app.lang_list.len();
    let box_h = (count as u16 + 4).min(area.height); // 标题+提示+条目+边框
    let box_w = 42.min(area.width);
    let box_area = Rect {
        x: area.x + (area.width.saturating_sub(box_w)) / 2,
        y: area.y + (area.height.saturating_sub(box_h)) / 2,
        width: box_w,
        height: box_h,
    };
    frame.render_widget(ratatui::widgets::Clear, box_area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(pal.border_type)
        .border_style(pal_style(pal.fg, pal.bg))
        .title(format!(" {} ", app.i18n.t("menu.lang_select")))
        .style(pal_style(None, pal.bg));
    let inner = block.inner(box_area);
    frame.render_widget(block, box_area);

    let current_lang = &app
        .lang_list
        .get(app.lang_picker_sel)
        .map(|(id, _)| id.clone())
        .unwrap_or_default();

    let mut y = inner.y;
    for (i, (lang_id, display)) in app.lang_list.iter().enumerate() {
        if y >= inner.y + inner.height {
            break;
        }
        let cursor = if i == app.lang_picker_sel {
            "▸ "
        } else {
            "  "
        };
        let is_current = lang_id == current_lang;
        let text = format!("{cursor}{display}");
        let style = if i == app.lang_picker_sel {
            pal_style(pal.fg, pal.bg).add_modifier(Modifier::BOLD)
        } else {
            pal_style(pal.fg, pal.bg)
        };
        let _ = is_current;
        frame.render_widget(
            Paragraph::new(Span::styled(text, style)),
            Rect {
                x: inner.x,
                y,
                width: inner.width,
                height: 1,
            },
        );
        y += 1;
    }
    // 底部提示
    if y < inner.y + inner.height {
        frame.render_widget(
            Paragraph::new(Span::styled(
                format!(" {} ", app.i18n.t("skin.hint")),
                pal_style(pal.fg, pal.bg).add_modifier(Modifier::DIM),
            )),
            Rect {
                x: inner.x,
                y,
                width: inner.width,
                height: 1,
            },
        );
    }
}

/// 按 unicode 显示宽截断（CJK 算 2 列）。
fn trunc_w(s: &str, w: usize) -> String {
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

/// 当前曲目属性弹窗（i / Alt+Enter）：标签 + 技术参数 + 路径。
pub(super) fn draw_properties(
    frame: &mut ratatui::Frame,
    area: Rect,
    app: &crate::tui::app::App,
    pal: &Palette,
) {
    use ratatui::style::{Color, Modifier, Style};
    use ratatui::text::Line;
    use ratatui::widgets::{Block, Borders, Paragraph};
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
    frame.render_widget(ratatui::widgets::Clear, box_area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(pal.border_type)
        .border_style(ratatui::style::Style::default().fg(pal.border.unwrap_or(Color::Cyan)))
        .title(format!(" {} ", app.i18n.t("popup.properties")));
    let inner = block.inner(box_area);
    frame.render_widget(block, box_area);

    let i18n = &app.i18n;
    let mut lines: Vec<Line> = Vec::new();
    // 引擎回落（与基础版 / max 同口径）：FFmpeg 长尾曲目的元数据兜底
    // 记录缺技术字段时，以引擎实测源参数补缺。弹窗只针对当前播放曲目。
    let src_params = app.engine.as_ref().and_then(|e| e.src_params());
    let overlaid = match src_params {
        Some(p) => app
            .current_metadata
            .clone()
            .map(|md| md.overlaid_with_engine_params(Some(p))),
        None => app.current_metadata.clone(),
    };
    // 行的文字与顺序由 mediax 统一给出（三产品逐字一致，含「标签: 值」分隔）；
    // fx 只上色：曲名黄色加粗，技术 / 时长 / 路径暗灰。
    let current_path = app
        .playlist
        .current_index()
        .and_then(|index| app.playlist.items().get(index))
        .map(|item| item.path.as_path());
    match &overlaid {
        None => lines.push(Line::styled(
            i18n.t("msg.empty").into_owned(),
            Style::default().fg(Color::DarkGray),
        )),
        Some(md) => {
            let w = inner.width as usize;
            for row in md.property_rows(current_path, |k| i18n.t(k).into_owned()) {
                let style = match row.kind {
                    PropertyRowKind::Title => Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                    PropertyRowKind::Tag => Style::default(),
                    _ => Style::default().fg(Color::DarkGray),
                };
                lines.push(Line::styled(trunc_w(&row.text, w), style));
            }
        }
    }
    lines.push(Line::styled(
        i18n.t("about.close").into_owned(),
        Style::default().fg(Color::DarkGray),
    ));
    frame.render_widget(Paragraph::new(lines), inner);
}

/// 快捷键一览弹窗：内容从菜单静态表生成（`menu::shortcut_rows`），
/// 键位定义只有菜单表一处真相源，本弹窗不手写第二份清单。任意键关闭。
pub(super) fn draw_shortcuts(frame: &mut ratatui::Frame, area: Rect, app: &App, pal: &Palette) {
    let groups = crate::tui::app::menu::shortcut_rows();
    let box_w = area.width.min(46);
    let box_h = area.height.min(30);
    let box_area = Rect {
        x: area.x + (area.width.saturating_sub(box_w)) / 2,
        y: area.y + (area.height.saturating_sub(box_h)) / 2,
        width: box_w,
        height: box_h,
    };
    draw_shadow(frame, box_area);
    frame.render_widget(Clear, box_area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(pal.border_type)
        .border_style(panel_border(pal, true))
        .title(format!(" {} ", app.i18n.t("panel.shortcuts")))
        .style(pal_style(None, pal.bg));
    let inner = block.inner(box_area);
    frame.render_widget(block, box_area);

    let fg = pal_style(pal.fg, pal.bg);
    let dim = fg.add_modifier(Modifier::DIM);
    let accent = pal_style(pal.border, pal.bg).add_modifier(Modifier::BOLD);
    let mut lines: Vec<Line> = Vec::new();
    for (title_key, rows) in &groups {
        lines.push(Line::from(Span::styled(
            app.i18n.t(title_key).into_owned(),
            accent,
        )));
        for (key, label_key) in rows {
            lines.push(Line::from(vec![
                Span::styled(format!(" {key:>6}  "), fg),
                Span::styled(app.i18n.t(label_key).into_owned(), fg),
            ]));
        }
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        app.i18n.t("about.close").into_owned(),
        dim,
    )));
    // 超高内容在小终端自然截断（Paragraph 不换行、超出裁剪）。
    frame.render_widget(Paragraph::new(lines), inner);
}

/// 书签列表弹窗：↑/↓ 选中、Enter 跳转、d 删除、Esc 关闭。
pub(super) fn draw_bookmarks(frame: &mut ratatui::Frame, area: Rect, app: &App, pal: &Palette) {
    let bms = &app.playlist_state.bookmarks.items;
    let box_w = area.width.min(56);
    let box_h = area.height.min((bms.len() as u16 + 4).max(6));
    let box_area = Rect {
        x: area.x + (area.width.saturating_sub(box_w)) / 2,
        y: area.y + (area.height.saturating_sub(box_h)) / 2,
        width: box_w,
        height: box_h,
    };
    draw_shadow(frame, box_area);
    frame.render_widget(Clear, box_area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(pal.border_type)
        .border_style(panel_border(pal, true))
        .title(format!(" {} ", app.i18n.t("panel.bookmarks")))
        .style(pal_style(None, pal.bg));
    let inner = block.inner(box_area);
    frame.render_widget(block, box_area);

    let fg = pal_style(pal.fg, pal.bg);
    let dim = fg.add_modifier(Modifier::DIM);
    let mut lines: Vec<Line> = Vec::new();
    if bms.is_empty() {
        lines.push(Line::from(Span::styled(
            app.i18n.t("msg.bm_empty").into_owned(),
            dim,
        )));
    } else {
        let w = inner.width as usize;
        for (i, b) in bms.iter().enumerate() {
            let cursor = if i == app.bookmark_sel { "▶ " } else { "  " };
            let text = trunc_w(
                &format!("{cursor}{}: {} @ {:.0}s", i, b.label, b.position_secs),
                w,
            );
            let st = if i == app.bookmark_sel {
                fg.add_modifier(Modifier::REVERSED)
            } else {
                fg
            };
            lines.push(Line::from(Span::styled(text, st)));
        }
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        app.i18n.t("msg.bm_hint").into_owned(),
        dim,
    )));
    frame.render_widget(Paragraph::new(lines), inner);
}

/// 文件/文件夹选择弹窗：目录导航与多选状态来自 commonx，颜色和边框取当前皮肤。
pub(super) fn draw_file_picker(frame: &mut ratatui::Frame, area: Rect, app: &App, pal: &Palette) {
    use tuneux_commonx::file_picker::FilePickerMode;

    let Some(picker) = app.file_picker.as_ref() else {
        return;
    };
    let box_w = area.width.min(92);
    let box_h = area
        .height
        .min((crate::tui::app::file_picker::VISIBLE_ROWS + 6) as u16);
    let box_area = Rect {
        x: area.x + (area.width.saturating_sub(box_w)) / 2,
        y: area.y + (area.height.saturating_sub(box_h)) / 2,
        width: box_w,
        height: box_h,
    };
    draw_shadow(frame, box_area);
    frame.render_widget(Clear, box_area);
    let title = match picker.mode() {
        FilePickerMode::Files => app.i18n.t("menu.add_files"),
        FilePickerMode::Folder => app.i18n.t("menu.add_folder"),
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(pal.border_type)
        .border_style(panel_border(pal, true))
        .title(format!(" {title} "))
        .style(pal_style(None, pal.bg));
    let inner = block.inner(box_area);
    frame.render_widget(block, box_area);
    app.file_picker_list_rect.set(Rect {
        x: inner.x,
        y: inner.y.saturating_add(2),
        width: inner.width,
        height: inner
            .height
            .saturating_sub(3)
            .min(crate::tui::app::file_picker::VISIBLE_ROWS as u16)
            .max(1),
    });

    let fg = pal_style(pal.fg, pal.bg);
    let dim = fg.add_modifier(Modifier::DIM);
    let accent = pal_style(pal.fkey_num.or(pal.border), pal.bg).add_modifier(Modifier::BOLD);
    let current_style = match (pal.menu_bg, pal.menu_fg) {
        (Some(bg), Some(fg)) => pal_style(Some(fg), Some(bg)),
        _ => pal_style(pal.bg, pal.fg),
    };
    let mut lines: Vec<Line> = Vec::new();
    let path = trunc_w(picker.path_input(), inner.width.saturating_sub(10) as usize);
    let path_prefix = if app.file_picker_path_edit {
        "路径 > "
    } else {
        "路径："
    };
    lines.push(Line::from(Span::styled(
        format!("{path_prefix}{path}"),
        if app.file_picker_path_edit {
            accent
        } else {
            fg
        },
    )));
    let detail = if picker.mode() == FilePickerMode::Files {
        format!(
            "{}：{} · p {}",
            app.i18n.t("picker.selected_count"),
            picker.selection_count(),
            app.i18n.t("picker.edit_path")
        )
    } else {
        format!(
            "Enter {} · p {}",
            app.i18n.t("picker.add_this_folder"),
            app.i18n.t("picker.edit_path")
        )
    };
    lines.push(Line::from(Span::styled(
        trunc_w(&detail, inner.width as usize),
        dim,
    )));
    let selected = picker.selected();
    let visible = app.file_picker_list_rect.get().height as usize;
    for (index, entry) in picker
        .entries()
        .iter()
        .enumerate()
        .skip(picker.scroll())
        .take(visible)
    {
        let checked = picker.mode() == FilePickerMode::Files
            && !entry.is_dir()
            && picker.is_selected(entry.path());
        let cursor = if index == selected { "▶ " } else { "  " };
        let mark = if entry.is_dir() {
            "[目录]"
        } else if checked {
            "[√]"
        } else {
            "[ ]"
        };
        let style = if index == selected {
            current_style
        } else if checked || entry.is_dir() {
            accent
        } else {
            fg
        };
        lines.push(Line::from(Span::styled(
            trunc_w(
                &format!("{cursor}{mark} {}", entry.name()),
                inner.width as usize,
            ),
            style,
        )));
    }
    if let Some(error) = picker.last_error() {
        lines.push(Line::from(Span::styled(
            trunc_w(error, inner.width as usize),
            pal_style(pal.level_high, pal.bg),
        )));
    } else {
        let hint = if picker.mode() == FilePickerMode::Folder {
            app.i18n.t("picker.folder_hint")
        } else {
            app.i18n.t("picker.files_hint")
        };
        lines.push(Line::from(Span::styled(
            trunc_w(&hint, inner.width as usize),
            dim,
        )));
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

/// 插件管理页（只读）：plugins/ 目录扫描结果 + 类型 + 加载状态；
/// 页内 u 重载已装插件、Esc 关闭。空态显示目录路径与装载方式提示。
pub(super) fn draw_plugin_manager(
    frame: &mut ratatui::Frame,
    area: Rect,
    app: &App,
    pal: &Palette,
) {
    let box_w = area.width.min(64);
    let box_h = area.height.min((app.plugin_rows.len() as u16 + 6).max(8));
    let box_area = Rect {
        x: area.x + (area.width.saturating_sub(box_w)) / 2,
        y: area.y + (area.height.saturating_sub(box_h)) / 2,
        width: box_w,
        height: box_h,
    };
    draw_shadow(frame, box_area);
    frame.render_widget(Clear, box_area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(pal.border_type)
        .border_style(panel_border(pal, true))
        .title(format!(" {} ", app.i18n.t("panel.plugin_mgr")))
        .style(pal_style(None, pal.bg));
    let inner = block.inner(box_area);
    frame.render_widget(block, box_area);

    let fg = pal_style(pal.fg, pal.bg);
    let dim = fg.add_modifier(Modifier::DIM);
    let accent = pal_style(pal.border, pal.bg);
    let w = inner.width as usize;
    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(Span::styled(
        trunc_w(
            &app.i18n.t("msg.pm_dir").replace("{}", &app.plugin_dir_text),
            w,
        ),
        dim,
    )));
    lines.push(Line::from(""));
    if app.plugin_rows.is_empty() {
        lines.push(Line::from(Span::styled(
            app.i18n.t("msg.pm_empty").into_owned(),
            fg,
        )));
    } else {
        for row in &app.plugin_rows {
            let state = if row.loaded {
                app.i18n.t("msg.pm_loaded").into_owned()
            } else {
                app.i18n.t("msg.pm_not_loaded").into_owned()
            };
            let state_style = if row.loaded { accent } else { dim };
            let text = trunc_w(
                &format!("{}  [{}]", row.name, app.i18n.t(row.kind_key)),
                w.saturating_sub(8),
            );
            lines.push(Line::from(vec![
                Span::styled(text, fg),
                Span::styled(format!("  {state}"), state_style),
            ]));
        }
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        app.i18n.t("msg.pm_hint").into_owned(),
        dim,
    )));
    frame.render_widget(Paragraph::new(lines), inner);
}

/// 最近记录与播放列表管理弹窗；使用当前皮肤的边框、反白与强调色。
pub(super) fn draw_menu_dialog(
    frame: &mut ratatui::Frame,
    area: Rect,
    app: &App,
    pal: &Palette,
    config: &crate::config::Config,
) {
    use crate::tui::app::menu_dialog::MenuDialogKind;

    let Some(dialog) = app.menu_dialog.as_ref() else {
        return;
    };
    let playlists = app.ordered_playlists(config);
    let title = match dialog.kind {
        MenuDialogKind::RecentFiles => app.i18n.t("menu.recent_files"),
        MenuDialogKind::RecentFolders => app.i18n.t("menu.recent_folders"),
        MenuDialogKind::RecentPlaylists => app.i18n.t("menu.recent_playlists"),
        MenuDialogKind::RenamePlaylist => app.i18n.t("menu.rename_playlist"),
    };
    let box_w = area.width.min(92);
    let box_h = area
        .height
        .min((crate::tui::app::file_picker::VISIBLE_ROWS + 6) as u16);
    let box_area = Rect {
        x: area.x + (area.width.saturating_sub(box_w)) / 2,
        y: area.y + (area.height.saturating_sub(box_h)) / 2,
        width: box_w,
        height: box_h,
    };
    draw_shadow(frame, box_area);
    frame.render_widget(Clear, box_area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(pal.border_type)
        .border_style(panel_border(pal, true))
        .title(format!(" {title} "))
        .style(pal_style(None, pal.bg));
    let inner = block.inner(box_area);
    frame.render_widget(block, box_area);
    app.menu_dialog_list_rect.set(Rect {
        x: inner.x,
        y: inner.y.saturating_add(1),
        width: inner.width,
        height: inner
            .height
            .saturating_sub(2)
            .min(crate::tui::app::file_picker::VISIBLE_ROWS as u16)
            .max(1),
    });

    let fg = pal_style(pal.fg, pal.bg);
    let dim = fg.add_modifier(Modifier::DIM);
    let accent = pal_style(pal.fkey_num.or(pal.border), pal.bg).add_modifier(Modifier::BOLD);
    let current_style = match (pal.menu_bg, pal.menu_fg) {
        (Some(bg), Some(fg)) => pal_style(Some(fg), Some(bg)),
        _ => pal_style(pal.bg, pal.fg),
    };
    let mut lines = Vec::new();
    if dialog.kind == MenuDialogKind::RenamePlaylist {
        lines.push(Line::from(Span::styled(
            trunc_w(&dialog.input, inner.width.saturating_sub(2) as usize),
            accent,
        )));
        lines.push(Line::from(Span::styled(
            trunc_w(&app.i18n.t("playlist.rename_hint"), inner.width as usize),
            dim,
        )));
        frame.render_widget(Paragraph::new(lines), inner);
        return;
    }

    let entries: Vec<String> = match dialog.kind {
        MenuDialogKind::RecentFiles => config
            .recent_files
            .iter()
            .map(|path| path.display().to_string())
            .collect(),
        MenuDialogKind::RecentFolders => config
            .recent_folders
            .iter()
            .map(|path| path.display().to_string())
            .collect(),
        _ => playlists
            .iter()
            .map(|(name, index)| {
                let mark = if *index == app.playlist_state.active {
                    "√ "
                } else {
                    ""
                };
                format!("{mark}{name}")
            })
            .collect(),
    };
    lines.push(Line::from(Span::styled(app.i18n.t("recent.hint"), dim)));
    if entries.is_empty() {
        lines.push(Line::from(Span::styled(app.i18n.t("recent.empty"), dim)));
    }
    let start = dialog
        .selected
        .saturating_sub(crate::tui::app::file_picker::VISIBLE_ROWS - 1);
    for (index, label) in entries
        .iter()
        .enumerate()
        .skip(start)
        .take(app.menu_dialog_list_rect.get().height as usize)
    {
        let cursor = if index == dialog.selected {
            "▶ "
        } else {
            "  "
        };
        let style = if index == dialog.selected {
            current_style
        } else {
            fg
        };
        lines.push(Line::from(Span::styled(
            trunc_w(&format!("{cursor}{label}"), inner.width as usize),
            style,
        )));
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn about_uses_common_content_and_centers_popup() {
        let config = crate::config::Config::default();
        let app = App::new_without_audio(&config);
        let backend = ratatui::backend::TestBackend::new(100, 30);
        let mut terminal = ratatui::Terminal::new(backend).expect("测试终端");
        terminal
            .draw(|frame| {
                let area = frame.area();
                draw_about(frame, area, &app, &Palette::default(), &app.i18n);
            })
            .expect("绘制关于");
        let backend = terminal.backend();
        let text = backend
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>()
            .split_whitespace()
            .collect::<String>();
        for expected in [
            "tuneux-fx·FreeYouth",
            "hostABIv1",
            "纯离线·不收集任何数据",
            "基于以下开源项目构建",
            "©不羁的青春（FreeYouth）",
            "按任意键关闭",
        ] {
            assert!(
                text.contains(expected),
                "关于缺少统一内容：{expected}\n{text}"
            );
        }
        assert_ne!(
            backend.buffer().cell((17, 5)).expect("边框坐标").symbol(),
            " ",
            "左上边框应居中"
        );
    }

    /// 把属性弹窗画到 100×24 的测试后端，返回去掉空白的整屏文本。
    fn rendered(app: &App) -> String {
        tuneux_displayx::render_compact_text(100, 24, |frame| {
            draw_properties(
                frame,
                ratatui::layout::Rect::new(0, 0, 100, 24),
                app,
                &crate::tui::theme::Palette::default(),
            )
        })
        .expect("fx 属性弹窗应可绘制")
    }

    /// 属性弹窗画出 mediax 给出的扩展标签行，格式是三端统一的「标签: 值」
    ///（此前 fx 把标签与值直接连成「歌手甲 / ArtistThe Band」）；与艺人相同的
    /// 演奏者不单列；标签齐全时路径行仍画得出来。行的取舍与取值本身由 mediax
    /// 的 `extra_tag_rows` 单测覆盖，这里只验接入。
    #[test]
    fn properties_popup_draws_extra_tag_rows() {
        let md = tuneux_mediax::metadata::TrackMetadata {
            artist: Some("甲".into()),
            performer: Some("甲".into()),
            date: Some("2001-05-03".into()),
            composer: Some("巴赫".into()),
            ..Default::default()
        };
        let track = crate::playlist::PlaylistItem {
            path: std::path::PathBuf::from("/x.dsf"),
            album: None,
            track_number: None,
            cue: None,
        };
        let mut app = App::new_without_audio(&crate::config::Config::default());
        app.current_metadata = Some(md);
        app.playlist.add(track);
        app.playlist.set_current(0);
        let text = rendered(&app);
        for expected in ["歌手:甲", "日期:2001-05-03", "作曲:巴赫", "路径:/x.dsf"] {
            assert!(
                text.contains(expected),
                "属性行应为「标签: 值」：{expected:?}\n{text}"
            );
        }
        assert!(!text.contains("演奏者"), "演奏者与艺人相同，不单列：{text}");
        // 属性行请求的键必须在 fx 的中文表里——缺键会原样显示键名，而守卫只查
        // 「英文表 ⊇ 中文表」这一向。
        for key in tuneux_mediax::metadata::PROPERTY_ROW_KEYS {
            assert_ne!(app.i18n.t(key), *key, "fx 中文表缺键 {key}");
        }
    }
}
