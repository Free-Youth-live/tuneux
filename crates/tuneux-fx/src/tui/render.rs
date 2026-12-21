//! # 渲染主入口与调度
//!
//! 四段布局：菜单栏 → 工作区 → 状态栏 → 功能键栏。
//! 工作区为多面板拼合：左侧面板（文件浏览器/专辑封面，互斥）+ 播放列表/频谱
//!（纵向）+ 歌词（横向），承 tuneux 的面板模型。配色完全由【调色板】驱动
//!（见 [`super::theme`]）：渲染只认调色板里的颜色，不写死任何色值——皮肤插件
//! 换肤即换一份调色板，零返工。

mod gauge;
mod layout;
mod popup;
mod spectrum;

pub use self::layout::{layout_metrics, LayoutMetrics};

use std::path::Path;

use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use tuneux_corex as audio;
use unicode_width::UnicodeWidthStr;

use super::app::menu::menus;
use super::app::App;
use super::theme::{cover_pixel, Palette};
use crate::config::{Config, LeftPanel, LyricsMode, SpectrumMode};
use crate::fs_browser::Entry;
use crate::playlist::{Panel, PlaylistRow, Selection};
use tuneux_mediax::lyrics;

use self::gauge::draw_gauge_panel;
use self::popup::{
    draw_about, draw_bookmarks, draw_compressor, draw_equalizer, draw_file_picker,
    draw_lang_picker, draw_menu_dialog, draw_plugin_manager, draw_properties, draw_shortcuts,
    draw_skin_picker,
};
use self::spectrum::{
    draw_audio_panel, draw_band_column, draw_level_meter, draw_oscilloscope, draw_visual_panel,
};

// —— 样式与排版小工具 ——

/// 由可选前景/背景拼一个样式；`None` = 沿用终端默认色。
fn pal_style(fg: Option<Color>, bg: Option<Color>) -> Style {
    let mut s = Style::default();
    if let Some(f) = fg {
        s = s.fg(f);
    }
    if let Some(b) = bg {
        s = s.bg(b);
    }
    s
}

/// 面板边框样式：聚焦的面板加粗突出。
fn panel_border(pal: &Palette, focused: bool) -> Style {
    let s = pal_style(pal.border, None);
    if focused {
        s.add_modifier(Modifier::BOLD)
    } else {
        s
    }
}

/// 弹窗 / 下拉菜单的淡投影：框体右侧两列、下侧一行，给下层已绘内容叠加
/// `Modifier::DIM`——字符与配色保留、只压暗亮度，不擦除下层内容
///（终端无真半透明，此为 Turbo Vision 式阴影的惯例做法）。纯修饰符实现，
/// 不动调色板、不进皮肤；框体贴右 / 下缘时投影自然裁剪消失。
fn draw_shadow(frame: &mut ratatui::Frame, box_area: Rect) {
    let buf = frame.buffer_mut();
    let right = buf.area().right();
    let bottom = buf.area().bottom();
    // 右侧两列：从框体第二行起，到框体底下一行止（含右下角）。
    let x0 = box_area.x.saturating_add(box_area.width);
    let x1 = x0.saturating_add(2).min(right);
    let y0 = box_area.y.saturating_add(1);
    let y1 = box_area
        .y
        .saturating_add(box_area.height)
        .saturating_add(1)
        .min(bottom);
    for y in y0..y1 {
        for x in x0..x1 {
            let style = buf[(x, y)].style().add_modifier(Modifier::DIM);
            buf[(x, y)].set_style(style);
        }
    }
    // 下侧一行：从框体左缘右移两列起，与右侧投影在右下角汇合。
    let sy = box_area.y.saturating_add(box_area.height);
    if sy < bottom {
        let bx0 = box_area.x.saturating_add(2);
        for x in bx0..x1 {
            let style = buf[(x, sy)].style().add_modifier(Modifier::DIM);
            buf[(x, sy)].set_style(style);
        }
    }
}

/// 秒数 → "m:ss"（超过 1 小时 "h:mm:ss"）。
fn fmt_time(secs: f64) -> String {
    // 四舍五入到秒：避免 3.999 显示为 0:03 的观感问题；分解用共享数据层。
    // 取整与格式统一在 mediax（三产品同一实现）。
    tuneux_mediax::time::fmt_clock(secs)
}

/// 按显示宽度截断到 max_w（CJK 全角字符按 2 计）。收口 displayx。
use tuneux_displayx::{pad_left_to_width, pad_to_width};

/// 按显示宽度截断到 max_w（CJK 全角字符按 2 计）。收口 displayx。
fn truncate_to_width(s: &str, max_w: usize) -> String {
    tuneux_displayx::truncate_to_width(s, max_w)
}

/// 取路径文件干名（去扩展名），缺标题时兜底显示。
fn file_stem(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

// —— 主入口 ——

/// 分轨内进度（CUE 分轨按分轨区间换算）：返回（位置秒, 时长秒）。
///
/// 无时长时返回（位置, 0.0）。供状态条与进度相关显示共用同一口径。
///
/// **契约：`duration` 为文件总时长口径，不得传区间长度**——CUE 末轨
/// （end_ms=None）分支按「文件总时长 − 起点」计算；区间播放
/// （`PlayRange`）下 `engine.duration()` 已被覆盖为区间长度，直接传入
/// 会把时长算成 0（当前被“end_ms=None ⟺ 文件时长未知”的上游约束
/// 掩盖，但契约必须显式冻结，防时长来源变化后静默回归）。
pub(super) fn track_progress(
    engine: &audio::Engine,
    duration: Option<f64>,
    cue: Option<&crate::playlist::CueRef>,
) -> (f64, f64) {
    let mut pos = engine.position();
    let mut dur = duration.unwrap_or(0.0);
    // CUE 分轨口径：进度/时长按本分轨区间显示，而非整轨时间。
    if let Some(c) = cue {
        let start_s = c.start_ms as f64 / 1000.0;
        let track_dur = match c.end_ms {
            Some(end) => (end.saturating_sub(c.start_ms)) as f64 / 1000.0,
            None => (dur - start_s).max(0.0),
        };
        pos = (pos - start_s).max(0.0);
        dur = track_dur;
    }
    (pos, dur)
}

/// 渲染主入口：四段垂直布局，自上而下；取当前主题的调色板。
pub fn draw(
    frame: &mut ratatui::Frame,
    app: &mut App,
    config: &Config,
    rows: &[PlaylistRow],
    dt: std::time::Duration,
) {
    let pal = app
        .skin
        .unwrap_or_default()
        .for_terminal(tuneux_displayx::env_truecolor());
    let area = frame.area();
    app.spectrum_tick = tuneux_displayx::spectrum_time_now();
    // 鼠标命中矩形每帧重置（本帧未画的面板 = 不命中）
    app.browser_list_rect.set(ratatui::layout::Rect::default());
    app.menu_dropdown_rect.set(ratatui::layout::Rect::default());
    app.menu_sub_rect.set(ratatui::layout::Rect::default());
    app.playlist_list_rect.set(ratatui::layout::Rect::default());
    app.file_picker_list_rect
        .set(ratatui::layout::Rect::default());
    app.menu_dialog_list_rect
        .set(ratatui::layout::Rect::default());
    let m = layout_metrics(
        (area.width, area.height),
        app.spectrum_mode,
        app.lyrics_mode,
        app.left_panel,
        app.search_mode,
        app.search_target,
        config.browser_ratio,
    );
    let vertical = Layout::vertical([
        Constraint::Length(m.menu_bar_h),
        Constraint::Length(m.now_playing_h),
        Constraint::Fill(1),
        Constraint::Length(m.status_bar_h),
        Constraint::Length(m.fkey_bar_h),
    ])
    .split(area);

    draw_menu_bar(frame, vertical[0], app, &pal);
    draw_now_playing(frame, vertical[1], app, &pal);

    // 工作区：左侧面板（浏览器/封面/隐藏）+ 列表/频谱/歌词。
    // 介质只作用于声音（corex DSP），不占界面：左侧面板始终按
    // 浏览器 / 封面等正常切换，频谱照常嵌入右侧。
    // rows 由主循环每帧计算一次传入（避免重复构建）。
    match app.left_panel {
        LeftPanel::Browser => {
            let main = Layout::horizontal([
                Constraint::Percentage(m.browser_pct),
                Constraint::Percentage(100 - m.browser_pct),
            ])
            .split(vertical[2]);
            draw_browser(frame, main[0], app, &pal, m.browser_searching);
            draw_playlist_or_spectrum(
                frame,
                main[1],
                app,
                &pal,
                &m,
                rows,
                dt,
                config.lyrics_offset,
            );
        }
        LeftPanel::Cover => {
            let main = Layout::horizontal([
                Constraint::Percentage(m.cover_pct),
                Constraint::Percentage(100 - m.cover_pct),
            ])
            .split(vertical[2]);
            draw_cover_panel(frame, main[0], app, &pal);
            draw_playlist_or_spectrum(
                frame,
                main[1],
                app,
                &pal,
                &m,
                rows,
                dt,
                config.lyrics_offset,
            );
        }
        LeftPanel::Hidden => {
            draw_playlist_or_spectrum(
                frame,
                vertical[2],
                app,
                &pal,
                &m,
                rows,
                dt,
                config.lyrics_offset,
            );
        }
        LeftPanel::CoverBrowser => {
            // 封面网格浏览占满整个工作区（不含播放列表）。
            draw_cover_browser(frame, vertical[2], app, &pal);
        }
    }

    draw_status_bar(frame, vertical[3], app, config, &pal);
    draw_fkey_bar(frame, vertical[4], &pal, &app.i18n);

    // 菜单下拉：覆盖在工作区之上（在关于弹窗之前）。
    draw_menu_dropdown(frame, area, app, config, &pal);

    // 均衡器面板：覆盖在工作区之上（关于弹窗之前）。
    if app.eq_visible {
        draw_equalizer(frame, area, app, &pal);
    }

    // 滤波器面板：与均衡器同级覆盖。
    if app.filter_visible {
        // Simple filter panel: centered text box (minimal, avoid popup.rs complexity)
        let pct = 50;
        let popup_w = area.width * pct / 100;
        let popup_h = 7.min(area.height.saturating_sub(2));
        let popup_x = area.x + (area.width.saturating_sub(popup_w)) / 2;
        let popup_y = area.y + (area.height.saturating_sub(popup_h)) / 2;
        let popup = ratatui::layout::Rect {
            x: popup_x,
            y: popup_y,
            width: popup_w,
            height: popup_h,
        };
        let block = ratatui::widgets::Block::default()
            .borders(ratatui::widgets::Borders::ALL)
            .border_type(pal.border_type)
            .title(format!(" {} ", app.i18n.t("panel.filter")));
        let mut lines: Vec<ratatui::text::Line> = Vec::new();
        // 走记账式取参：渲染不再每帧 alloc——旧代码每帧向
        // alloc_filter_slot 要第一个空闲槽，启用滤波后下一帧漂到别的槽、
        // 面板数值跳变；未记账时才由 filter_params 分配一次。
        if let Some(params) = app.filter_params() {
            let l1 = format!(
                "  {}  {}  ",
                app.i18n.t("filter.cutoff"),
                if params.cutoff_hz() >= 1000.0 {
                    format!("{:.1} kHz", params.cutoff_hz() / 1000.0)
                } else {
                    format!("{:.0} Hz", params.cutoff_hz())
                }
            );
            let l2 = format!(
                "  {}  Q {:.2}  ",
                app.i18n.t("filter.resonance"),
                params.resonance_q()
            );
            let l3 = format!(
                "  {}  ",
                if params.enabled() {
                    app.i18n.t("filter.on").into_owned()
                } else {
                    app.i18n.t("filter.off").into_owned()
                }
            );
            lines.push(ratatui::text::Line::from(l1));
            lines.push(ratatui::text::Line::from(l2));
            lines.push(ratatui::text::Line::from(l3));
        }
        lines.push(ratatui::text::Line::from(""));
        lines.push(ratatui::text::Line::from(
            app.i18n.t("filter.hint").into_owned(),
        ));
        let para = ratatui::widgets::Paragraph::new(lines).block(block);
        frame.render_widget(ratatui::widgets::Clear, popup);
        frame.render_widget(para, popup);
    }
    if app.comp_visible {
        draw_compressor(frame, area, app, &pal);
    }

    // 弹窗层：最后绘制，覆盖在其它内容之上。
    if app.about_visible {
        draw_about(frame, area, app, &pal, &app.i18n);
    }
    if app.properties_visible {
        draw_properties(frame, area, app, &pal);
    }

    // 皮肤选择器：最上层（覆盖关于弹窗）。
    if app.skin_picker {
        draw_skin_picker(frame, area, app, &pal);
    }
    if app.lang_picker {
        draw_lang_picker(frame, area, app, &pal);
    }

    // 快捷键一览 / 书签列表 / 插件管理：最上层弹窗。
    if app.shortcuts_visible {
        draw_shortcuts(frame, area, app, &pal);
    }
    if app.bookmark_popup {
        draw_bookmarks(frame, area, app, &pal);
    }
    if app.plugins_visible {
        draw_plugin_manager(frame, area, app, &pal);
    }
    if app.file_picker.is_some() {
        draw_file_picker(frame, area, app, &pal);
    }
    if app.menu_dialog.is_some() {
        draw_menu_dialog(frame, area, app, &pal, config);
    }
}

/// 菜单栏（顶部 1 行）：顶级菜单（文件…帮助，共八栏）；激活栏（menu_top）反白，下拉见 [`draw_menu_dropdown`]。
fn draw_menu_bar(frame: &mut ratatui::Frame, area: Rect, app: &App, pal: &Palette) {
    let ms = menus();
    let mut spans: Vec<Span> = Vec::new();
    spans.push(Span::styled(" ", pal_style(pal.menu_fg, pal.menu_bg)));
    for (i, menu) in ms.iter().enumerate() {
        let active = app.menu_active && app.menu_top == i;
        let st = if active {
            // 激活菜单：前后景互换（反白）。
            pal_style(pal.menu_bg, pal.menu_fg).add_modifier(Modifier::BOLD)
        } else {
            pal_style(pal.menu_fg, pal.menu_bg).add_modifier(Modifier::BOLD)
        };
        // 数字前缀（dim 弱化，与标题区分；按数字直接打开该栏）。
        spans.push(Span::styled(
            (i + 1).to_string(),
            pal_style(pal.menu_fg, pal.menu_bg).add_modifier(Modifier::DIM),
        ));
        spans.push(Span::styled(app.i18n.t(menu.title).into_owned(), st));
        spans.push(Span::styled("  ", pal_style(pal.menu_fg, pal.menu_bg)));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

/// 顶级菜单标题在菜单栏中的起始列（供下拉定位）。
/// 菜单标题起始列（用翻译后的标题宽度——与 draw_menu_bar 渲染一致）。
pub(super) fn menu_x_offset_translated(index: usize, app: &App) -> u16 {
    let ms = menus();
    let mut x = 1u16;
    for m in ms.iter().take(index) {
        let title = app.i18n.t(m.title).into_owned();
        x += UnicodeWidthStr::width(title.as_str()) as u16 + 3;
    }
    x
}

/// 菜单下拉的期望尺寸（未按可用区裁剪）：宽 = 最宽项（标签+快捷键/▸尾标）
/// + 勾选位与边距；高 = 项数 + 2 边框。
fn menu_list_dim(items: &[crate::tui::app::menu::MenuItem], app: &App) -> (usize, usize) {
    let mut item_w = 0usize;
    for it in items {
        let suffix_w = if it.children.is_some() {
            3 // " ▸" 尾标位
        } else if it.shortcut.is_empty() {
            0
        } else {
            UnicodeWidthStr::width(it.shortcut) + 2
        };
        item_w = item_w.max(UnicodeWidthStr::width(app.i18n.t(it.label).as_ref()) + 3 + suffix_w);
        // 3 = 勾选位 2 + 间隔 1
    }
    (item_w + 2, items.len() + 2)
}

/// 菜单下拉框：菜单栏激活且展开时，覆盖在工作区之上渲染当前栏的菜单项。
/// 开关/单选类项按运行时状态打 √；子菜单父项带 ▸ 尾标；不可用项灰显；
/// 选中项反白。子菜单展开时在其父项右侧绘制第二层下拉。
fn draw_menu_dropdown(
    frame: &mut ratatui::Frame,
    area: Rect,
    app: &App,
    config: &Config,
    pal: &Palette,
) {
    if !(app.menu_active && app.menu_dropdown) {
        return;
    }
    let ms = menus();
    let Some(menu) = ms.get(app.menu_top) else {
        return;
    };
    let right = area.x + area.width;
    // 主下拉：对齐标题列；右侧放不下时整体左移，保证完整显示。
    let (want_w, _) = menu_list_dim(&menu.items, app);
    let x = area.x + menu_x_offset_translated(app.menu_top, app);
    let x = x.min(right.saturating_sub(want_w as u16).max(area.x));
    let Some((main_box, main_inner)) = draw_menu_list(
        frame,
        area,
        app,
        config,
        pal,
        &menu.items,
        app.menu_item,
        x,
        area.y + 1,
    ) else {
        return;
    };
    // 主下拉命中矩形：鼠标层按此解析顶级项；子菜单另记 menu_sub_rect，
    // 互不覆盖——此前子菜单后写覆盖主矩形，点击按顶级索引误解析。
    app.menu_dropdown_rect.set(main_inner);
    // 子菜单：贴在主下拉右缘、与父项同行（父项行 = 框体首行 + 边框 1 + 下标）；
    // 右缘放不下时同样左移（极端窄终端下允许叠在主下拉上，不裁字）。
    if let Some(sub_idx) = app.menu_sub {
        if let Some(children) = menu
            .items
            .get(sub_idx)
            .and_then(|it| it.children.as_deref())
        {
            let (sub_w, _) = menu_list_dim(children, app);
            let sub_x = main_box
                .x
                .saturating_add(main_box.width)
                .min(right.saturating_sub(sub_w as u16).max(area.x));
            let sub_y = main_box.y + 1 + sub_idx as u16;
            if let Some((_, sub_inner)) = draw_menu_list(
                frame,
                area,
                app,
                config,
                pal,
                children,
                app.menu_sub_item,
                sub_x,
                sub_y,
            ) {
                app.menu_sub_rect.set(sub_inner);
            }
        }
    }
}

/// 绘制一层菜单下拉（主下拉与子菜单共用），返回 (框体矩形, 内区矩形)
/// （过小不画返回 None）。命中矩形由调用方按层写入：主下拉记
/// `menu_dropdown_rect`、子菜单记 `menu_sub_rect`，互不覆盖。
#[allow(clippy::too_many_arguments)]
fn draw_menu_list(
    frame: &mut ratatui::Frame,
    area: Rect,
    app: &App,
    config: &Config,
    pal: &Palette,
    items: &[crate::tui::app::menu::MenuItem],
    sel: usize,
    x: u16,
    y: u16,
) -> Option<(Rect, Rect)> {
    let (want_w, want_h) = menu_list_dim(items, app);
    let avail_w = (area.x + area.width).saturating_sub(x) as usize;
    let avail_h = (area.y + area.height).saturating_sub(y) as usize;
    let box_w = (want_w.min(avail_w)) as u16;
    let box_h = (want_h.min(avail_h)) as u16;
    if box_w < 4 || box_h < 3 {
        return None;
    }
    let box_area = Rect {
        x,
        y,
        width: box_w,
        height: box_h,
    };

    draw_shadow(frame, box_area);
    frame.render_widget(Clear, box_area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(pal.border_type)
        .border_style(pal_style(pal.border, None))
        .style(pal_style(None, pal.menu_bg));
    let inner = block.inner(box_area);
    frame.render_widget(block, box_area);

    let inner_w = inner.width as usize;
    let lines: Vec<Line> = items
        .iter()
        .enumerate()
        .map(|(i, it)| {
            // 开关/单选类的勾选态（按运行时状态）。
            let checked = app.menu_checked(it.action, config);
            let mark = match checked {
                Some(true) => "√ ",
                _ => "  ",
            };
            // 标签 + （快捷键 / ▸ 尾标右对齐）。
            let mut text = format!("{mark}{}", app.i18n.t(it.label));
            let suffix = if it.children.is_some() {
                "▸"
            } else {
                it.shortcut
            };
            if !suffix.is_empty() {
                let lw = UnicodeWidthStr::width(text.as_str());
                let sw = UnicodeWidthStr::width(suffix);
                let gap = inner_w.saturating_sub(lw + sw);
                text = format!("{}{}{}", text, " ".repeat(gap.max(1)), suffix);
            }
            let st = if i == sel && it.enabled {
                pal_style(pal.menu_bg, pal.menu_fg).add_modifier(Modifier::BOLD)
            } else if !it.enabled {
                pal_style(pal.menu_fg, pal.menu_bg).add_modifier(Modifier::DIM)
            } else {
                pal_style(pal.menu_fg, pal.menu_bg)
            };
            Line::from(Span::styled(pad_to_width(&text, inner_w), st))
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), inner);
    Some((box_area, inner))
}

/// 播放列表区（或频谱/歌词）渲染分发器。
///
/// 歌词与频谱可共存：歌词 Visible 时左（列表+频谱）右（歌词）横向分屏；
/// 频谱 Full 覆盖一切。歌词 Hidden 时走频谱 Hidden/Half/Full 逻辑。
#[allow(clippy::too_many_arguments)]
fn draw_playlist_or_spectrum(
    frame: &mut ratatui::Frame,
    area: Rect,
    app: &App,
    pal: &Palette,
    m: &LayoutMetrics,
    rows: &[PlaylistRow],
    dt: std::time::Duration,
    lyrics_offset: f64,
) {
    match app.lyrics_mode {
        LyricsMode::Visible => {
            if app.spectrum_mode == SpectrumMode::Full {
                draw_audio_panel(
                    frame,
                    area,
                    &app.engine,
                    app.spectrum_tick,
                    pal,
                    &app.spectrum_peaks,
                    dt,
                    &app.i18n,
                );
            } else if app.spectrum_mode == SpectrumMode::Oscilloscope {
                draw_oscilloscope(frame, area, &app.engine, pal, app.spectrum_tick, &app.i18n);
            } else if app.spectrum_mode == SpectrumMode::Plugin {
                // 插件面板与 Full / 示波器同为整区早返（不与歌词分屏，
                // 与下方 Hidden 分支的 Plugin 臂口径一致）。
                draw_visual_panel(frame, area, &app.visual_text, pal, &app.i18n);
            } else if app.spectrum_mode == SpectrumMode::Gauge {
                // 指针表（所有皮肤统一使用灰阶 2.5D 字符网格；与 Full 同为整区早返）
                draw_gauge_panel(
                    frame,
                    area,
                    &app.engine,
                    pal,
                    &app.gauge_needles,
                    dt,
                    &app.i18n,
                );
            } else {
                let split = Layout::horizontal([
                    Constraint::Percentage(m.playlist_w_pct),
                    Constraint::Percentage(m.lyrics_w_pct),
                ])
                .split(area);
                match app.spectrum_mode {
                    SpectrumMode::Hidden => {
                        draw_playlist(frame, split[0], app, pal, rows, m.playlist_searching);
                    }
                    SpectrumMode::Half => {
                        let left = Layout::vertical([
                            Constraint::Percentage(50),
                            Constraint::Percentage(50),
                        ])
                        .split(split[0]);
                        draw_playlist(frame, left[0], app, pal, rows, m.playlist_searching);
                        draw_audio_panel(
                            frame,
                            left[1],
                            &app.engine,
                            app.spectrum_tick,
                            pal,
                            &app.spectrum_peaks,
                            dt,
                            &app.i18n,
                        );
                    }
                    // Full / Oscilloscope / Plugin 已被外层分支拦截早返，
                    // 此处仅为 match 穷尽性，不会执行到。
                    _ => {}
                }
                let cue = app.current_cue();
                let pos = app.engine.as_ref().map(|e| e.position()).unwrap_or(0.0);
                let position =
                    tuneux_mediax::cue_relative_position(pos, cue.as_ref()) - lyrics_offset;
                draw_lyrics_panel(
                    frame,
                    split[1],
                    position,
                    app.current_lyrics.as_ref(),
                    pal,
                    &app.i18n,
                );
            }
        }
        LyricsMode::Hidden => match app.spectrum_mode {
            SpectrumMode::Hidden => {
                draw_playlist(frame, area, app, pal, rows, m.playlist_searching);
            }
            SpectrumMode::Half => {
                let split =
                    Layout::vertical([Constraint::Percentage(50), Constraint::Percentage(50)])
                        .split(area);
                draw_playlist(frame, split[0], app, pal, rows, m.playlist_searching);
                draw_audio_panel(
                    frame,
                    split[1],
                    &app.engine,
                    app.spectrum_tick,
                    pal,
                    &app.spectrum_peaks,
                    dt,
                    &app.i18n,
                );
            }
            SpectrumMode::Full => {
                draw_audio_panel(
                    frame,
                    area,
                    &app.engine,
                    app.spectrum_tick,
                    pal,
                    &app.spectrum_peaks,
                    dt,
                    &app.i18n,
                );
            }
            SpectrumMode::Oscilloscope => {
                draw_oscilloscope(frame, area, &app.engine, pal, app.spectrum_tick, &app.i18n);
            }
            SpectrumMode::Plugin => {
                draw_visual_panel(frame, area, &app.visual_text, pal, &app.i18n);
            }
            SpectrumMode::Gauge => {
                draw_gauge_panel(
                    frame,
                    area,
                    &app.engine,
                    pal,
                    &app.gauge_needles,
                    dt,
                    &app.i18n,
                );
            }
        },
    }
}
/// 文件浏览器面板：目录/音乐文件列表，↑↓ 选择、Enter 进入/播放，含内嵌搜索框。
fn draw_browser(frame: &mut ratatui::Frame, area: Rect, app: &App, pal: &Palette, searching: bool) {
    let focused = matches!(app.focus, Panel::Browser);
    // 标题按面板宽度截断，避免深/长路径撑爆边框。
    let path_str = app.browser.cwd().display().to_string();
    let title = format!(
        " {} ",
        truncate_to_width(&path_str, (area.width as usize).saturating_sub(4))
    );
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(pal.border_type)
        .border_style(panel_border(pal, focused))
        .title(title)
        .style(pal_style(None, pal.bg));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    // 特殊状态优先：错误 / 空目录。
    if let Some(err) = app.browser.last_error() {
        let msg = Paragraph::new(format!("{}: {err}", app.i18n.t("msg.error")))
            .style(pal_style(pal.fg, pal.bg).add_modifier(Modifier::BOLD));
        frame.render_widget(msg, inner);
        return;
    }
    // 空目录 / 搜索零匹配的提示移到搜索框渲染**之后**（见下方同款判断）：
    // 搜索态下 entries 是过滤结果，零匹配时同样为空；提前 return 会把搜索
    // 输入框与「Esc 退出」提示一起顶掉，而按键仍被搜索分支全量吞掉。

    // 搜索模式：顶部 1 行搜索输入框，剩余给列表。
    let list_area = if searching {
        let chunks = Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).split(inner);
        let prompt = if app.browser.search_truncated() {
            format!(
                "/ {}█  {}  {}",
                app.search_query,
                app.i18n.t("search.esc_exit"),
                app.i18n.t("search.truncated")
            )
        } else {
            format!("/ {}█  {}", app.search_query, app.i18n.t("search.esc_exit"))
        };
        frame.render_widget(
            Paragraph::new(Span::styled(
                prompt,
                pal_style(pal.fg, pal.bg).add_modifier(Modifier::BOLD),
            )),
            chunks[0],
        );
        chunks[1]
    } else {
        inner
    };
    app.browser_list_rect.set(list_area);

    if app.browser.entries().is_empty() {
        let msg = if searching {
            app.i18n.t("search.esc_exit_search").into_owned()
        } else {
            app.i18n.t("empty.dir").into_owned()
        };
        let msg = Paragraph::new(msg)
            .style(pal_style(pal.fg, pal.bg).add_modifier(Modifier::DIM))
            .alignment(Alignment::Center);
        frame.render_widget(msg, list_area);
        return;
    }

    let entries = app.browser.entries();
    let scroll = app.browser.scroll();
    let sel = app.browser.selected();
    let vis_h = list_area.height as usize;
    let w = list_area.width as usize;
    let mut lines: Vec<Line> = Vec::new();
    for (i, entry) in entries.iter().enumerate().skip(scroll).take(vis_h) {
        let is_sel = i == sel;
        let label = match entry {
            Entry::Dir { name, .. } => format!("▸ {name}/"),
            Entry::File { name, .. } => format!("  {name}"),
        };
        let mut st = pal_style(pal.fg, pal.bg);
        if is_sel {
            st = st.add_modifier(Modifier::REVERSED);
        }
        lines.push(Line::from(Span::styled(pad_to_width(&label, w), st)));
    }
    frame.render_widget(Paragraph::new(lines), list_area);
}

/// 多列播放列表面板：曲名 | 艺术家 | 时长，含内嵌搜索框。
fn draw_playlist(
    frame: &mut ratatui::Frame,
    area: Rect,
    app: &App,
    pal: &Palette,
    rows: &[PlaylistRow],
    searching: bool,
) {
    let focused = matches!(app.focus, Panel::Playlist);
    let count = app.playlist.len();
    // 标题：搜索时显示 "匹配 N/M" 让用户知道过滤效果。
    let title = if searching && !app.search_query.is_empty() {
        format!(
            " {} ({}/{}) ",
            app.i18n.t("panel.playlist"),
            rows.len(),
            count
        )
    } else {
        // 与基础版同一格式「播放列表 (N)」（2026-12-20 统一；原为「播放列表 · N」）。
        format!(" {} ({}) ", app.i18n.t("panel.playlist"), count)
    };
    // 底部统计栏（占底边框，不占列表行数；三产品统一口径）：
    // 「共 N 首 · 总时长」；过滤时「匹配 N / 共 M 首 · 总时长」。
    // 时长未读齐显示 --:--（与组头同口径，不显示部分和）。
    let durations: Vec<_> = app
        .playlist
        .items()
        .iter()
        .map(|item| {
            tuneux_mediax::item_duration_triple(
                item,
                app.metadata_cache.get(&item.path).and_then(|m| m.duration),
            )
        })
        .collect();
    let summary = tuneux_mediax::playlist_summary(&durations, false);
    let visible = if searching && !app.search_query.is_empty() {
        Some(
            rows.iter()
                .filter(|r| matches!(r, PlaylistRow::Track { .. }))
                .count(),
        )
    } else {
        None
    };
    let time_label = if summary.complete {
        fmt_time(summary.total_secs as f64)
    } else {
        "--:--".to_string()
    };
    let summary_fmt = app.i18n.t("group.list_summary");
    let filtered_fmt = app.i18n.t("group.list_summary_filtered");
    let stats = tuneux_mediax::playlist_summary_text(
        &summary,
        visible,
        count,
        &summary_fmt,
        &filtered_fmt,
        &time_label,
    );
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(pal.border_type)
        .border_style(panel_border(pal, focused))
        .title(title)
        // 统计栏是次要信息：正文字色加 DIM（与本文件弹窗的次要文字同写法）。
        .title_bottom(
            Line::from(Span::styled(
                format!(" {stats} "),
                pal_style(pal.fg, pal.bg).add_modifier(Modifier::DIM),
            ))
            .alignment(Alignment::Right),
        )
        .style(pal_style(None, pal.bg));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    // 空列表 / 搜索零匹配的提示放在搜索框渲染**之后**（见下方同款判断）：
    // 搜索态下 rows 是过滤结果，零匹配时为空；若在此提前 return，输入框与
    // 「Esc 退出」提示会被顶掉，而按键仍被搜索分支全量吞掉（隐形模态态）。

    // 搜索模式：顶部 1 行搜索输入框，剩余给列表。
    let list_area = if searching {
        let chunks = Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).split(inner);
        let prompt = format!("/ {}█  {}", app.search_query, app.i18n.t("search.esc_exit"));
        frame.render_widget(
            Paragraph::new(Span::styled(
                prompt,
                pal_style(pal.fg, pal.bg).add_modifier(Modifier::BOLD),
            )),
            chunks[0],
        );
        chunks[1]
    } else {
        inner
    };
    app.playlist_list_rect.set(list_area);

    // 无可渲染行 = 列表为空（未搜索）或搜索零匹配——两者 rows 都为空。
    if rows.is_empty() {
        let hint = if searching {
            app.i18n.t("search.esc_exit_search").into_owned()
        } else {
            app.i18n.t("empty.playlist").into_owned()
        };
        let st = pal_style(pal.fg, pal.bg).add_modifier(Modifier::DIM);
        frame.render_widget(
            Paragraph::new(hint).style(st).alignment(Alignment::Center),
            list_area,
        );
        return;
    }

    let w = list_area.width as usize;
    let vis_h = list_area.height as usize;
    // 列宽：▶(1)+空格 + 序号(右对齐+.) + 空格 + 曲名 + 空格 + 艺术家 + 空格 + 时长(右对齐)。
    // 序号随视图切换：平铺 = 大排行（全列表 1..N），分组 = 专辑内排行（每专辑 1..N）。
    // 8 列容纳超 1 小时的 `H:MM:SS`（如 1:23:45），避免截成 `1:23:4`。
    let dur_w = 8usize;
    let icon_w = 2usize;
    // 序号列宽 = 最大序号位数 + 1（尾随 "."）；行数（含组头）≥ 最大序号，用它估位足够。
    let digits = rows.len().to_string().len().max(1);
    let num_w = digits + 1;
    let gaps = 4usize;
    let flexible = w.saturating_sub(icon_w + num_w + gaps + dur_w);
    let artist_w = flexible * 30 / 100;
    let title_w = flexible.saturating_sub(artist_w);

    let current = app.playlist.current_index();
    let sel_track = app.playlist.selected_track();
    let playing = app.engine.as_ref().is_some_and(|e| e.is_playing());

    // 分组视图（rows 含组头）时维护专辑内序号；平铺视图用行位置作大排行。
    let grouped = rows
        .iter()
        .any(|r| matches!(r, PlaylistRow::AlbumHeader { .. }));
    let mut album_seq = 0usize;

    // 预扫描构建 item_index → 专辑内序号映射（滚动无关，序号恒为 1..N）。
    let mut album_track_seq: std::collections::HashMap<usize, usize> =
        std::collections::HashMap::new();
    if grouped {
        let mut seq;
        let mut in_album = false;
        for row in rows.iter() {
            match row {
                PlaylistRow::AlbumHeader { track_indices, .. } => {
                    seq = 0;
                    in_album = true;
                    for &idx in track_indices.iter() {
                        seq += 1;
                        album_track_seq.insert(idx, seq);
                    }
                }
                PlaylistRow::Track { .. } => {
                    if !in_album {
                        // 平铺区域的 Track 行不在此映射中
                    }
                }
            }
        }
    }

    let mut lines: Vec<Line> = Vec::new();
    for (row_idx, row) in rows
        .iter()
        .enumerate()
        .skip(app.playlist.scroll())
        .take(vis_h)
    {
        match row {
            PlaylistRow::AlbumHeader {
                album,
                track_indices,
            } => {
                // 新专辑：专辑内序号从头计。
                album_seq = 0;
                let mark = if app.playlist.is_album_collapsed(album) {
                    "▸"
                } else {
                    "▾"
                };
                // 空专辑名 = 分组哨兵：显示层翻译为「未知专辑」（语言切换不漂移）。
                let album_label = if album.is_empty() {
                    app.i18n.t("group.unknown_album")
                } else {
                    std::borrow::Cow::Borrowed(album.as_str())
                };
                let count_label = app
                    .i18n
                    .t("group.track_count")
                    .replace("{}", &track_indices.len().to_string());
                // 组头格式三产品统一：▾ 专辑 - 歌手 (N首) (总时长)。
                // 歌手与时长的汇总都只基于元数据缓存，而缓存是逐步读齐的
                //（后台预取 + 光标选中）——未读齐时不显示半截结论。
                let durations: Vec<_> = track_indices
                    .iter()
                    .map(|&i| {
                        app.playlist
                            .items()
                            .get(i)
                            .map(|item| {
                                // 文件时长口径：普通曲目与 CUE 末轨（无终点）都要
                                // 用到；有显式终点的 CUE 取区间长度、不依赖它。
                                let file_duration =
                                    app.metadata_cache.get(&item.path).and_then(|m| m.duration);
                                match &item.cue {
                                    Some(cue) => (Some(cue.start_ms), cue.end_ms, file_duration),
                                    None => (None, None, file_duration),
                                }
                            })
                            .unwrap_or((None, None, None))
                    })
                    .collect();
                let summary = tuneux_mediax::album_summary(
                    &durations,
                    // 切片越界即条目缺失。
                    track_indices
                        .iter()
                        .any(|&i| i >= app.playlist.items().len()),
                );
                let artists = tuneux_mediax::album_artists(
                    track_indices.iter().map(|&i| {
                        app.playlist
                            .items()
                            .get(i)
                            .and_then(|item| app.metadata_cache.get(&item.path))
                            .and_then(|m| m.artist.as_deref())
                    }),
                    3,
                );
                // 歌手结论以「元数据读齐」为前提：只读到部分曲目时，歌手
                // 名单是不完整的（4 位歌手只读到 2 位会显示「甲、乙」而非
                // 「群星」）。未读齐一律留空，读齐后再下结论。
                let artist_label = if !summary.complete {
                    String::new()
                } else if artists.is_various {
                    app.i18n.t("group.various").into_owned()
                } else if !artists.names.is_empty() {
                    artists.names.join("、")
                } else {
                    app.i18n.t("group.unknown_artist").into_owned()
                };
                // 未读齐显示占位；预取池补齐后触发重绘。
                let total_label = if summary.complete {
                    fmt_time(summary.total_secs as f64)
                } else {
                    "--:--".to_string()
                };
                let label = format!(
                    "{mark} {album_label} - {artist_label} ({count_label}) ({total_label})"
                );
                let is_sel =
                    matches!(app.playlist.selected(), Some(Selection::Album(a)) if a == album);
                let mut st = pal_style(pal.fg, pal.bg).add_modifier(Modifier::BOLD);
                if is_sel {
                    st = st.add_modifier(Modifier::REVERSED);
                }
                lines.push(Line::from(Span::styled(pad_to_width(&label, w), st)));
            }
            PlaylistRow::Track { item_index } => {
                let item = &app.playlist.items()[*item_index];
                let md = app.metadata_cache.get(&item.path);
                // CUE 分轨优先用 .cue 内的标题/表演者，时长取分轨区间（end-start），
                // 而非整轨元数据（否则所有分轨显示同一整轨标题与总时长）。
                let (title, artist, dur) = if let Some(cue) = &item.cue {
                    let a = cue
                        .performer
                        .clone()
                        .or_else(|| md.and_then(|m| m.artist.clone()))
                        .unwrap_or_default();
                    let start_s = cue.start_ms as f64 / 1000.0;
                    let d = match cue.end_ms {
                        Some(end) => fmt_time((end.saturating_sub(cue.start_ms)) as f64 / 1000.0),
                        None => md
                            .and_then(|m| m.duration)
                            .map(|d| fmt_time((d - start_s).max(0.0)))
                            .unwrap_or_default(),
                    };
                    (cue.title.clone(), a, d)
                } else {
                    let t = md
                        .and_then(|m| m.title.clone())
                        .unwrap_or_else(|| file_stem(&item.path));
                    let a = md.and_then(|m| m.artist.clone()).unwrap_or_default();
                    let d = md
                        .and_then(|m| m.duration)
                        .map(fmt_time)
                        .unwrap_or_default();
                    (t, a, d)
                };
                let is_current = current == Some(*item_index);
                let is_sel = sel_track == Some(*item_index);
                let icon = if is_current {
                    if playing {
                        "▶"
                    } else {
                        "‖"
                    }
                } else {
                    " "
                };
                // 序号：平铺 = 大排行（显示序位置），分组 = 专辑内排行。
                // 专辑内排行用 track_indices 中 item_index 的位置推算，
                // 而非迭代累计——skip(scroll) 使组头滚出后累计从 0 重算，
                // 第 12 首会显示成"1."（与手册"专辑内排行序号 1..N"承诺不符）。
                let num = if grouped {
                    album_track_seq.get(item_index).copied().unwrap_or({
                        album_seq += 1;
                        album_seq
                    })
                } else {
                    row_idx + 1
                };
                let mut text = String::new();
                text.push_str(icon);
                text.push(' ');
                text.push_str(&format!("{num:>digits$}."));
                text.push(' ');
                text.push_str(&pad_to_width(&title, title_w));
                text.push(' ');
                text.push_str(&pad_to_width(&artist, artist_w));
                text.push(' ');
                text.push_str(&pad_left_to_width(&dur, dur_w));
                let mut st = pal_style(pal.fg, pal.bg);
                if is_current {
                    st = st.add_modifier(Modifier::BOLD);
                }
                if is_sel {
                    st = st.add_modifier(Modifier::REVERSED);
                }
                lines.push(Line::from(Span::styled(text, st)));
            }
        }
    }
    frame.render_widget(Paragraph::new(lines), list_area);
}

/// 歌词面板：当前行高亮居中，随播放进度滚动（卡拉 OK 式）。
fn draw_lyrics_panel(
    frame: &mut ratatui::Frame,
    area: Rect,
    position: f64,
    lyrics_opt: Option<&lyrics::Lyrics>,
    pal: &Palette,
    i18n: &tuneux_commonx::I18n,
) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(pal.border_type)
        .border_style(panel_border(pal, false))
        .title(format!(" {} ", i18n.t("panel.lyrics")))
        .style(pal_style(None, pal.bg));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let Some(lyrics) = lyrics_opt.filter(|l| !l.is_empty()) else {
        let msg = Paragraph::new(i18n.t("empty.lyrics").into_owned())
            .style(pal_style(pal.fg, pal.bg).add_modifier(Modifier::DIM))
            .alignment(Alignment::Center);
        frame.render_widget(msg, inner);
        return;
    };

    let current = lyrics.current_line(position);
    let visible = inner.height as usize;
    let start = current.saturating_sub(visible / 2);
    let lines: Vec<Line> = lyrics
        .lines
        .iter()
        .enumerate()
        .skip(start)
        .take(visible)
        .map(|(i, line)| {
            if i == current {
                Line::from(Span::styled(
                    line.text.clone(),
                    pal_style(pal.fg, pal.bg).add_modifier(Modifier::BOLD),
                ))
            } else {
                Line::from(Span::styled(
                    line.text.clone(),
                    pal_style(pal.fg, pal.bg).add_modifier(Modifier::DIM),
                ))
            }
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), inner);
}
/// 专辑封面面板：halfblock 半块字符渲染（1 字符 = 2 垂直像素，近似正方形）。
///
/// 占据左侧面板位置，`c` 键切换。无图时居中提示。
/// 取像素的抽象：当前曲目封面用 `image::RgbaImage`，封面墙缩略图用
/// mediax 的 `CoverImage`（不向渲染层泄露 image 类型）。单态泛型零开销。
trait CoverPixels {
    fn at(&self, x: u32, y: u32) -> [u8; 4];
}

impl CoverPixels for image::RgbaImage {
    fn at(&self, x: u32, y: u32) -> [u8; 4] {
        self.get_pixel(x, y).0
    }
}

impl CoverPixels for tuneux_mediax::CoverImage {
    fn at(&self, x: u32, y: u32) -> [u8; 4] {
        self.pixel(x, y)
    }
}

fn cover_px<T: CoverPixels>(pal: &Palette, rgba: &T, px: u32, py: u32, w: u32, h: u32) -> Color {
    if py >= h || px >= w {
        return cover_pixel(pal, 0, 0, 0, 0);
    }
    let [r, g, b, a] = rgba.at(px, py);
    if a <= 128 {
        return cover_pixel(pal, 0, 0, 0, 0);
    }
    if pal.dim_screen {
        let (mut sr, mut sg, mut sb, mut n) = (0u32, 0u32, 0u32, 0u32);
        for (dx, dy) in [(0i32, 0i32), (1, 0), (-1, 0), (0, 1), (0, -1)] {
            let x = px as i32 + dx;
            let y = py as i32 + dy;
            if x >= 0 && x < w as i32 && y >= 0 && y < h as i32 {
                let [r, g, b, a] = rgba.at(x as u32, y as u32);
                if a > 128 {
                    sr += r as u32;
                    sg += g as u32;
                    sb += b as u32;
                    n += 1;
                }
            }
        }
        if n > 0 {
            return cover_pixel(
                pal,
                sr.checked_div(n).unwrap_or_default() as u8,
                sg.checked_div(n).unwrap_or_default() as u8,
                sb.checked_div(n).unwrap_or_default() as u8,
                255,
            );
        }
        return cover_pixel(pal, 0, 0, 0, 0);
    }
    cover_pixel(pal, r, g, b, a)
}

fn draw_cover_panel(frame: &mut ratatui::Frame, area: Rect, app: &mut App, pal: &Palette) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(pal.border_type)
        .border_style(panel_border(pal, false))
        .title(format!(" {} · c ", app.i18n.t("panel.cover")))
        .style(pal_style(None, pal.bg));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.width < 2 || inner.height < 2 {
        return;
    }

    // 像素区：halfblock 让 1 字符 = 2 垂直像素。
    let pixel_w = inner.width as u32;
    let pixel_h = (inner.height as u32) * 2;

    // 确保缩略图就绪（按路径 + 目标像素区缓存，避免每帧 resize），再取只读借用。
    app.ensure_cover_thumb(pixel_w, pixel_h);
    let Some((dst_w, dst_h, rgba)) = app.cover_thumb() else {
        let msg = Paragraph::new(app.i18n.t("empty.cover").into_owned())
            .style(pal_style(pal.fg, pal.bg).add_modifier(Modifier::DIM))
            .alignment(Alignment::Center);
        frame.render_widget(msg, inner);
        return;
    };

    // 图像居中放进 inner。
    let x_offset = ((inner.width as u32).saturating_sub(dst_w)) / 2;
    let y_offset = (inner.height as u32).saturating_sub(dst_h.div_ceil(2)) / 2;

    // 逐行扫描：每 2 行像素 = 1 行字符（上半前景、下半背景）。
    let lines: Vec<Line> = (0..inner.height as u32)
        .map(|row| {
            let mut spans: Vec<Span> = Vec::new();
            for _ in 0..x_offset {
                spans.push(Span::raw(" "));
            }
            let py_top = row.checked_sub(y_offset).map_or(dst_h, |r| r * 2);
            let py_bot = py_top + 1;
            if py_top < dst_h {
                for px in 0..dst_w {
                    let top_color = cover_px(pal, rgba, px, py_top, dst_w, dst_h);
                    let bot_color = cover_px(pal, rgba, px, py_bot, dst_w, dst_h);
                    // 恒用 ▀：图像奇数高时末行下半越界，仍画 ▀、下半取背景色。
                    let ch = "▀";
                    spans.push(Span::styled(
                        ch.to_string(),
                        Style::default().fg(top_color).bg(bot_color),
                    ));
                }
            }
            let drawn = x_offset + dst_w;
            for _ in drawn..inner.width as u32 {
                spans.push(Span::raw(" "));
            }
            Line::from(spans)
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), inner);
}

/// 封面网格浏览：按专辑去重，每格显示封面缩略图 + 专辑名，选中高亮。
/// Enter 播放选中专辑第一首；↑↓/jk 移动；PageUp/PageDown 翻页。
fn draw_cover_browser(frame: &mut ratatui::Frame, area: Rect, app: &mut App, pal: &Palette) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(pal.border_type)
        .border_style(panel_border(pal, false))
        .title(format!(" {} ", app.i18n.t("panel.cover_browser")))
        .style(pal_style(None, pal.bg));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let albums = app.cover_browser_albums();
    if albums.is_empty() {
        let msg = Paragraph::new(app.i18n.t("empty.playlist_short").into_owned())
            .style(pal_style(pal.fg, pal.bg).add_modifier(Modifier::DIM))
            .alignment(Alignment::Center);
        frame.render_widget(msg, inner);
        return;
    }

    // 网格：每格宽 30 字符（封面 30×15 行 = 30×30 像素 + 专辑名 1 行）。
    // 封面尺寸与 tuneux 一致（三产品统一口径）：30 列 × 15 行。
    // 旧值 14 × 3 面积只有现在的一成；终端字符高宽比约 1:2，15 行 ≈ 正方形。
    const CELL_W: u16 = 30;
    const COVER_H: u16 = 15;
    let cell_h = COVER_H + 1;
    // 面板放不下一个整格（终端过窄 / 过矮）时直接不画：`.max(1)` 会让
    // cell_x + CELL_W 越过 inner 右边界，而 ratatui 只按整块 buffer 裁剪，
    // 于是封面像素覆盖到面板边框甚至状态条上。
    if inner.width < CELL_W || inner.height < cell_h {
        app.cover_browser_visible = 0;
        return;
    }
    let cols = (inner.width / CELL_W) as usize;
    let visible_rows = (inner.height / cell_h) as usize;
    let visible = cols * visible_rows;
    app.cover_browser_visible = visible;
    app.cover_browser_cols = cols;
    // 渲染前兜底（口径统一在 CoverGrid::normalize）：列表变短 / 窗口缩放后
    // 越界的 sel/scroll 钳回，并保证选中项所在行可见。
    let count = albums.len();
    let grid = tuneux_mediax::CoverGrid::new(cols, visible, count);
    (app.cover_browser_sel, app.cover_browser_scroll) =
        grid.normalize(app.cover_browser_sel, app.cover_browser_scroll);
    let start = (app.cover_browser_scroll * cols).min(count);
    let end = (start + visible).min(albums.len());
    let base = pal_style(pal.fg, pal.bg);

    for (i, (album, path)) in albums[start..end].iter().enumerate() {
        let idx = start + i;
        let row = (i / cols) as u16;
        let col = (i % cols) as u16;
        let cell_x = inner.x + col * CELL_W;
        let cell_y = inner.y + row * cell_h;
        let selected = idx == app.cover_browser_sel;

        // 封面缩略图（halfblock）：按路径 + 目标尺寸取缓存缩略图（首帧解码后复用）。
        let thumb = app
            .cover_thumbs
            .thumb(path, CELL_W as u32, (COVER_H as u32) * 2);
        if let Some(rgba) = thumb {
            let (dw, dh) = (rgba.width, rgba.height);
            // 封面水平居中（字符列）；halfblock 让 dh 像素 = dh.div_ceil(2) 字符行，
            // 再在 COVER_H 行内垂直居中。
            let cover_x = (CELL_W as u32).saturating_sub(dw) / 2;
            let cover_rows = dh.div_ceil(2);
            let cover_y = (COVER_H as u32).saturating_sub(cover_rows) / 2;
            for cy in 0..COVER_H {
                let mut spans: Vec<Span> = Vec::new();
                for _ in 0..cover_x {
                    spans.push(Span::raw(" "));
                }
                if (cy as u32) < cover_y {
                    // 顶部留白行：整行空白，不读图（原 saturating_sub 会饱和到 0，
                    // 导致留白行误画封面首两行像素）。
                    for _ in 0..dw {
                        spans.push(Span::raw(" "));
                    }
                } else {
                    let rel = (cy as u32) - cover_y;
                    let py_top = rel * 2;
                    let py_bot = py_top + 1;
                    for px in 0..dw {
                        let top = cover_px(pal, rgba, px, py_top, dw, dh);
                        let bot = cover_px(pal, rgba, px, py_bot, dw, dh);
                        spans.push(Span::styled(
                            "▀".to_string(),
                            Style::default().fg(top).bg(bot),
                        ));
                    }
                }
                let area = Rect {
                    x: cell_x,
                    y: cell_y + cy,
                    width: CELL_W,
                    height: 1,
                };
                frame.render_widget(Paragraph::new(Line::from(spans)), area);
            }
        }

        // 专辑名（截断到 CELL_W，选中反色高亮）。
        let name = truncate_to_width(album, CELL_W as usize);
        let name_area = Rect {
            x: cell_x,
            y: cell_y + COVER_H,
            width: CELL_W,
            height: 1,
        };
        let name_style = if selected {
            pal_style(pal.menu_bg, pal.menu_fg)
        } else {
            base
        };
        frame.render_widget(Paragraph::new(Span::styled(name, name_style)), name_area);
    }
}
/// 纯字符进度条：`━━━●━━━`。已播放段 `━`、游标 `●`、未播放段 `─`。
/// 当前曲目框：曲名 / 演唱者 / 专辑 / 技术参数。
///
/// 曲名加粗醒目；技术参数按直通状态亮/暗着色；未播放时居中提示。
/// 与状态栏分工：曲名/演唱者只在这里显示，状态栏只放进度/时间/音量。
/// 本函数同时承担顶部条三栏划分（与基础版 draw_top_bar 同构）：
/// 左曲目信息（60%）+ 中三桶频段（15%）+ 右实时电平（25%），
/// 三者各自独立带边框与标题，频段 / 电平无曲目时照常画（空桶在位）。
fn draw_now_playing(frame: &mut ratatui::Frame, area: Rect, app: &App, pal: &Palette) {
    // 顶部条三栏独立面板：左曲目信息 + 中三桶频段 + 右实时电平。
    let columns = Layout::horizontal([
        Constraint::Percentage(60),
        Constraint::Percentage(15),
        Constraint::Percentage(25),
    ])
    .split(area);
    draw_band_column(
        frame,
        columns[1],
        &app.engine,
        app.spectrum_tick,
        pal,
        &app.i18n,
    );
    draw_level_meter(
        frame,
        columns[2],
        &app.engine,
        app.spectrum_tick,
        pal,
        &app.i18n,
    );

    // 左栏：曲目信息独立面板。
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(pal.border_type)
        .border_style(panel_border(pal, false))
        .title(format!(" {} ", app.i18n.t("panel.current_track")))
        .style(pal_style(None, pal.bg));
    let inner = block.inner(columns[0]);
    frame.render_widget(block, columns[0]);

    let base = pal_style(pal.fg, pal.bg);
    let Some(md) = app.current_metadata.as_ref() else {
        let hint = Paragraph::new(app.i18n.t("msg.empty").into_owned())
            .style(base)
            .alignment(Alignment::Center);
        frame.render_widget(hint, inner);
        return;
    };

    let title = md
        .title
        .clone()
        .unwrap_or_else(|| app.i18n.t("metadata.unknown_title").into_owned());
    let artist = md
        .artist
        .clone()
        .unwrap_or_else(|| app.i18n.t("metadata.unknown_artist").into_owned());
    let album_line = match (&md.album, md.track_number) {
        (Some(a), Some(n)) => format!("{a} · {} {n}", app.i18n.t("metadata.track_label")),
        (Some(a), None) => a.clone(),
        (None, Some(n)) => format!("{} {n}", app.i18n.t("metadata.track_label")),
        (None, None) => app.i18n.t("metadata.unknown_album").into_owned(),
    };
    let eng_status = app.engine.as_ref().map(|e| e.status());
    let eng_codec = app.engine.as_ref().and_then(|e| e.src_codec());
    // 技术参数行：元数据优先，缺失段回落引擎实测源参数（FFmpeg 长尾
    // 格式文件探测返回兜底记录时仍有真实参数；与基础版 / max 同口径）。
    let tech = md.tech_line_with_engine(
        eng_codec.as_deref(),
        eng_status.and_then(|s| s.src_sample_rate),
        eng_status.and_then(|s| s.src_bits),
        app.i18n.t("msg.unknown_format").as_ref(),
    );
    let bitstream = app.engine.as_ref().is_some_and(|e| e.bitstream());
    // 直通/降级用独立语义色：直通亮（白）、降级暗（深灰），
    // 任何主题下都清晰可辨，不与装饰色联动。
    let tech_style = if bitstream {
        pal_style(Some(pal.passthrough_fg), pal.bg)
    } else {
        pal_style(Some(pal.resample_fg), pal.bg)
    };

    let playing = app.engine.as_ref().is_some_and(|e| e.is_playing());
    let status = if playing {
        format!("{} ", app.i18n.t("status.playing"))
    } else {
        format!("{} ", app.i18n.t("status.stopped"))
    };
    let status_color = if playing {
        Color::Green
    } else {
        Color::DarkGray
    };
    // 按左栏 inner 宽截断，避免超长标题换行撑破固定四行布局。
    let w = inner.width as usize;
    let title_w = w.saturating_sub(UnicodeWidthStr::width(status.as_str()));
    let mut lines = vec![
        Line::from(Span::styled(
            truncate_to_width(&title, title_w),
            base.add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            truncate_to_width(
                &format!("{}: {artist}", app.i18n.t("metadata.artist_label")),
                w,
            ),
            base,
        )),
        Line::from(Span::styled(
            truncate_to_width(
                &format!("{}: {album_line}", app.i18n.t("metadata.album_label")),
                w,
            ),
            base,
        )),
        Line::from(Span::styled(truncate_to_width(&tech, w), tech_style)),
    ];
    if let Some(first) = lines.first_mut() {
        first
            .spans
            .insert(0, Span::styled(status, Style::default().fg(status_color)));
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

/// 状态栏：播放图标 + 进度条 + 时间/音量/循环/随机。
fn draw_status_bar(
    frame: &mut ratatui::Frame,
    area: Rect,
    app: &App,
    config: &Config,
    pal: &Palette,
) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(pal.border_type)
        .border_style(pal_style(pal.border, None))
        .title(format!(" {} ", app.i18n.t("panel.status")))
        .style(pal_style(None, pal.bg));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    // 命令模式：输入框接管状态栏（`: 命令█  Enter 执行  Esc 取消`）。
    if app.command_mode {
        let prompt = format!(": {}█  {}", app.command_query, app.i18n.t("cmd.execute"));
        let st = pal_style(pal.fg, pal.bg).add_modifier(Modifier::BOLD);
        frame.render_widget(
            Paragraph::new(truncate_to_width(&prompt, inner.width as usize)).style(st),
            inner,
        );
        return;
    }

    // 瞬时提示（引擎错误 / 操作反馈）优先显示。
    if let Some(err) = &app.last_error {
        // 错误提示用红色（语义色），与装饰字色解耦。
        let st = pal_style(Some(Color::Red), pal.bg).add_modifier(Modifier::BOLD);
        frame.render_widget(
            Paragraph::new(truncate_to_width(err, inner.width as usize)).style(st),
            inner,
        );
        return;
    }

    let playing = app.engine.as_ref().is_some_and(|e| e.is_playing());
    // 文本状态标记（与 tuneux 一致）：避免 Emoji 宽度在不同终端不一致导致错位。
    let icon = if playing {
        app.i18n.t("status.playing")
    } else {
        app.i18n.t("status.stopped")
    };
    // 分轨内进度（CUE 分轨按区间换算）。duration 口径按场景取用：
    // CUE 分轨必须传文件总时长（metadata）——区间播放下引擎时长已被
    // 覆盖为区间长度，而末轨（end_ms=None）分支按「文件总时长 − 起点」
    // 计算，传区间长度会把时长算成 0；普通曲目传引擎时长（探测缺失时
    // 引擎仍可能从解码器拿到，与文件总时长同源等价）。
    let cue = app
        .playlist
        .current_index()
        .and_then(|i| app.playlist.items().get(i))
        .and_then(|it| it.cue.as_ref());
    let (pos, dur) = match app.engine.as_ref() {
        Some(engine) => {
            let duration = match cue {
                Some(_) => app.current_metadata.as_ref().and_then(|m| m.duration),
                None => Some(engine.duration()),
            };
            track_progress(engine, duration, cue)
        }
        None => (0.0, 0.0),
    };
    let vol = app
        .engine
        .as_ref()
        .map(|e| (e.volume() * 100.0).round() as u32)
        .unwrap_or(0);
    let time_str = if dur > 0.0 {
        format!("{}/{}", fmt_time(pos), fmt_time(dur))
    } else {
        "--:--".to_string()
    };
    let ratio = if dur > 0.0 {
        (pos / dur).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let shuffle_s = if app.playlist.is_shuffle() {
        app.i18n.t("status.shuffle")
    } else {
        "".into()
    };
    // 右段信息序（与基础版同构）：时间 | 音量 百分比 | 循环 随机。
    // 百分数定宽（:>3）防播放中数字跳动拖曳右段宽度。
    let right_main = format!(
        "{time_str}  {} {vol:>3}%  {}{}",
        app.i18n.t("status.volume"),
        app.i18n.t(crate::config::repeat_key(config.repeat)),
        shuffle_s,
    );

    // 三段：图标 | 进度条 | 右段（时间/音量/循环）。
    // 曲名/演唱者已移到顶部"当前曲目"框，状态栏不再重复显示。
    let icon_w = UnicodeWidthStr::width(icon.as_ref()) as u16 + 1;
    // 右段优先分配：音量/时间/循环标签完整显示（不折行不截断），
    // 进度条吃剩余空间（可缩到 0）。窄终端下进度条缩短而非文字掉行。
    let full_right = UnicodeWidthStr::width(right_main.as_str()) as u16;
    let avail = inner.width;
    let right_w = full_right.min(avail.saturating_sub(icon_w)); // 右段不超可用
    let progress_w = avail.saturating_sub(icon_w + right_w); // 进度条吃剩余
    let chunks = Layout::horizontal([
        Constraint::Length(icon_w),
        Constraint::Length(progress_w),
        Constraint::Length(right_w),
    ])
    .split(inner);

    let icon_style = if playing {
        pal_style(Some(Color::Green), pal.bg)
    } else {
        pal_style(Some(Color::DarkGray), pal.bg)
    };
    frame.render_widget(Paragraph::new(Span::styled(icon, icon_style)), chunks[0]);
    let wave_w = chunks[1].width as usize;
    let pos_col = (ratio.clamp(0.0, 1.0) * wave_w as f64) as usize;
    let wave_str = tuneux_displayx::progress_chars(ratio, wave_w, &app.track_envelope);
    let bar_style = pal_style(pal.bar_fg, pal.bg);
    let dim_style = pal_style(pal.grid_fg, pal.bg);

    // dual-row waveform
    let mut spans: Vec<Span> = Vec::new();
    for (col, ch) in wave_str.chars().enumerate() {
        let st = if col <= pos_col { bar_style } else { dim_style };
        spans.push(Span::styled(ch.to_string(), st));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), chunks[1]);
    // 右段（时间 / 音量 / 循环 / 随机）：右对齐，随播放状态着色（与基础版同口径）。
    frame.render_widget(
        Paragraph::new(Span::styled(right_main, icon_style)).alignment(Alignment::Right),
        chunks[2],
    );
}

/// 功能键栏（最底 1 行）：数字菜单 + 功能键提示。
fn draw_fkey_bar(
    frame: &mut ratatui::Frame,
    area: Rect,
    pal: &Palette,
    i18n: &tuneux_commonx::I18n,
) {
    let keys: Vec<(&str, std::borrow::Cow<'_, str>)> = vec![
        ("1-8", i18n.t("fkey.menu")),
        ("e", i18n.t("fkey.eq")),
        ("f", i18n.t("fkey.filter")),
        ("?", i18n.t("fkey.help")),
    ];
    match pal.fkey_num {
        None => {
            let text = format!(" {} ", i18n.t("fkey.bar"));
            frame.render_widget(
                Paragraph::new(text).style(Style::default().add_modifier(Modifier::DIM)),
                area,
            );
        }
        Some(num_color) => {
            let mut spans: Vec<Span> = Vec::new();
            spans.push(Span::styled(" ", pal_style(None, pal.bg)));
            for (k, label) in keys {
                spans.push(Span::styled(
                    (*k).to_string(),
                    pal_style(Some(num_color), pal.bg).add_modifier(Modifier::BOLD),
                ));
                spans.push(Span::styled(
                    (*label).to_string(),
                    pal_style(pal.fg, pal.bg),
                ));
                spans.push(Span::styled("   ", pal_style(None, pal.bg)));
            }
            frame.render_widget(
                Paragraph::new(Line::from(spans)).style(pal_style(None, pal.bg)),
                area,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::app::SearchTarget;

    /// 列表底部统计栏（占面板底边框；三产品统一口径）。
    ///
    /// 离屏渲染真实界面，读底边框那一行：读齐显示「共 N 首 · 总时长」且
    /// 靠右；时长未读齐显示 `--:--`。
    #[test]
    fn playlist_footer_summarizes_count_and_total_duration() {
        use ratatui::{backend::TestBackend, Terminal};
        let mk = |n: &str, t: u32| crate::playlist::PlaylistItem {
            path: std::path::PathBuf::from(format!("/music/{n}.flac")),
            album: Some("Album".into()),
            track_number: Some(t),
            cue: None,
        };
        let config = crate::config::Config::default();
        let mut app = crate::tui::app::App::new_without_audio(&config);
        app.playlist
            .add_many_dedup(vec![mk("a", 1), mk("b", 2), mk("c", 3)]);
        for (n, d) in [("a", 240.0), ("b", 300.0), ("c", 360.0)] {
            app.metadata_cache.insert(
                std::path::PathBuf::from(format!("/music/{n}.flac")),
                tuneux_mediax::metadata::TrackMetadata {
                    duration: Some(d),
                    ..Default::default()
                },
            );
        }
        // 播放列表面板在界面下部；统计占面板底边框，行号随布局变化，
        // 不写死坐标——在全缓冲里找含「共」且带框线的那一行。
        let footer_line = |app: &mut crate::tui::app::App| -> String {
            let backend = TestBackend::new(120, 40);
            let mut terminal = Terminal::new(backend).expect("测试终端");
            let config = crate::config::Config::default();
            let rows = app.playlist.display_rows(tuneux_mediax::PlaylistView::Flat);
            terminal
                .draw(|frame| draw(frame, app, &config, &rows, std::time::Duration::ZERO))
                .expect("绘制");
            let buf = terminal.backend().buffer();
            (0..buf.area.height)
                .map(|y| {
                    (0..buf.area.width)
                        .map(|x| buf[(x, y)].symbol().chars().next().unwrap_or(' '))
                        .collect::<String>()
                })
                .find(|line| line.contains('└') && line.contains('共') && line.contains('首'))
                .expect("缓冲中应有列表底边框统计行")
        };
        let squash = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();

        let full = footer_line(&mut app);
        let flat = squash(&full);
        assert!(
            flat.contains("共3首") && flat.contains("15:00"),
            "实际：{full:?}"
        );
        // 靠右：统计文字出现在该行框线之后。
        let pos = flat.find("共3首").expect("应有统计");
        assert!(pos > 10, "统计应靠右，实际位置 {pos}：{full:?}");

        // 去掉一首的时长：占位，且不是部分和。
        app.metadata_cache
            .remove(&std::path::PathBuf::from("/music/b.flac"));
        let partial = squash(&footer_line(&mut app));
        assert!(partial.contains("--:--"), "实际：{partial:?}");
        assert!(
            !partial.contains("10:00") && !partial.contains("15:00"),
            "实际：{partial:?}"
        );
    }

    /// 组头格式与完整性占位（三产品统一：▾ 专辑 - 歌手 (N首) (总时长)）。
    ///
    /// 回归真实缺陷：元数据缓存按需填充（光标选中才读盘），组头曾只汇总
    /// 「已知部分」——时长随光标移动不断变大、歌手可能被少判。契约：
    /// 组内任一曲目时长未读到即判不完整，时长显示 `--:--`、歌手留空。
    #[test]
    fn album_header_shows_placeholder_until_metadata_complete() {
        use ratatui::{backend::TestBackend, Terminal};

        let mk = |n: &str, t: u32| crate::playlist::PlaylistItem {
            path: std::path::PathBuf::from(format!("/music/{n}.flac")),
            album: Some("Album".into()),
            track_number: Some(t),
            cue: None,
        };
        // 分组视图由 display_rows 的参数决定；App 构造用默认配置即可。
        let config = crate::config::Config::default();
        let mut app = crate::tui::app::App::new_without_audio(&config);
        app.playlist
            .add_many_dedup(vec![mk("a", 1), mk("b", 2), mk("c", 3)]);

        // 读齐：三首都有时长与歌手。
        for (n, d) in [("a", 240.0), ("b", 300.0), ("c", 360.0)] {
            app.metadata_cache.insert(
                std::path::PathBuf::from(format!("/music/{n}.flac")),
                tuneux_mediax::metadata::TrackMetadata {
                    duration: Some(d),
                    artist: Some("Someone".into()),
                    ..Default::default()
                },
            );
        }
        let header_line = |app: &mut crate::tui::app::App| -> String {
            let backend = TestBackend::new(120, 14);
            let mut terminal = Terminal::new(backend).expect("测试终端");
            let config = crate::config::Config::default();
            let rows = app
                .playlist
                .display_rows(tuneux_mediax::PlaylistView::ByAlbum);
            terminal
                .draw(|frame| draw(frame, app, &config, &rows, std::time::Duration::ZERO))
                .expect("绘制");
            let buf = terminal.backend().buffer();
            // 组头所在行随布局（面板开合 / 终端高度）变化，不写死坐标：
            // 取整个缓冲里第一行含专辑名「Album」的文本。
            (0..buf.area.height)
                .map(|y| {
                    (0..buf.area.width)
                        .map(|x| buf[(x, y)].symbol().chars().next().unwrap_or(' '))
                        .collect::<String>()
                })
                .find(|line| line.contains("Album"))
                .expect("缓冲中应有专辑组头行")
        };
        let complete = header_line(&mut app);
        assert!(
            complete.contains("Album - Someone (3") && complete.contains("(15:00)"),
            "读齐应为完整格式，实际：{complete:?}"
        );

        // 去掉一首的元数据（模拟光标从未选中过它）：时长占位、歌手留空。
        app.metadata_cache
            .remove(&std::path::PathBuf::from("/music/b.flac"));
        let partial = header_line(&mut app);
        assert!(
            partial.contains("--:--"),
            "有时长未读到必须显示占位，而非部分和，实际：{partial:?}"
        );
        assert!(
            !partial.contains("Someone"),
            "未读齐时不得显示半截歌手结论，实际：{partial:?}"
        );
        // 关键：不得出现任何「部分和」样式的时间（如 10:00 = 240+360）。
        assert!(
            !partial.contains("(10:00)")
                && !partial.contains("(4:00)")
                && !partial.contains("(6:00)"),
            "不得显示部分和，实际：{partial:?}"
        );
    }

    /// 歌词可见 + 频谱 Plugin 态：插件画面必须整区渲染（曾有 Plugin 落入
    /// 穷尽臂 `_ => {}`、工作区残留上一帧的缺口）。
    #[test]
    fn plugin_visual_draws_when_lyrics_visible() {
        let config = Config::default();
        let mut app = App::new_without_audio(&config);
        app.lyrics_mode = LyricsMode::Visible;
        app.spectrum_mode = SpectrumMode::Plugin;
        app.visual_text = "PLUGIN_CANARY".to_string();
        let m = layout_metrics(
            (80, 24),
            SpectrumMode::Plugin,
            LyricsMode::Visible,
            LeftPanel::Browser,
            false,
            SearchTarget::Playlist,
            0.5,
        );
        let backend = ratatui::backend::TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).expect("建终端");
        terminal
            .draw(|f| {
                super::draw_playlist_or_spectrum(
                    f,
                    f.area(),
                    &app,
                    &Palette::default(),
                    &m,
                    &[],
                    std::time::Duration::ZERO,
                    0.0,
                );
            })
            .expect("绘制");
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(
            text.contains("PLUGIN_CANARY"),
            "插件画面应整区渲染：{text:?}"
        );
    }

    /// 主下拉与子菜单的命中矩形分记互不覆盖——修复前子菜单
    /// 渲染后覆盖 menu_dropdown_rect，鼠标按顶级菜单索引误解析子菜单点击。
    #[test]
    fn menu_dropdown_and_submenu_rects_written_separately() {
        let config = Config::default();
        let mut app = App::new_without_audio(&config);
        app.menu_active = true;
        app.menu_dropdown = true;
        app.menu_top = 4; // 视图
        app.menu_item = 1;
        app.menu_sub = Some(1); // 「频谱」子菜单父项
        app.menu_sub_item = 0;
        let backend = ratatui::backend::TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).expect("建终端");
        terminal
            .draw(|f| super::draw(f, &mut app, &config, &[], std::time::Duration::ZERO))
            .expect("绘制");
        let main = app.menu_dropdown_rect.get();
        let sub = app.menu_sub_rect.get();
        assert_ne!(main, ratatui::layout::Rect::default(), "主下拉矩形应写入");
        assert_ne!(sub, ratatui::layout::Rect::default(), "子菜单矩形应写入");
        assert_ne!(main, sub, "主/子矩形必须分记互不覆盖");
        // 子菜单行对齐父项：父项下标 1 → 子内区起点 = 主内区起点 + 2。
        assert_eq!(sub.y, main.y + 2, "子菜单应与父项同行");
    }

    /// 滤波面板渲染走记账式取参——连续两帧不重复分配槽位。
    #[test]
    #[cfg_attr(windows, ignore = "requires a real audio device")]
    fn filter_panel_render_books_slot_once() {
        let config = Config::default();
        let mut app = App::new(&config);
        if app.engine.is_none() {
            return; // 无音频设备环境跳过
        }
        app.filter_visible = true;
        let backend = ratatui::backend::TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).expect("建终端");
        terminal
            .draw(|f| super::draw(f, &mut app, &config, &[], std::time::Duration::ZERO))
            .expect("绘制");
        let first = app.filter_slot;
        terminal
            .draw(|f| super::draw(f, &mut app, &config, &[], std::time::Duration::ZERO))
            .expect("绘制");
        assert_eq!(app.filter_slot, first, "渲染每帧不得重复分配槽位");
    }

    /// 全屏频谱与 tuneux 的 `Full` 档同义：占满工作区的列表侧。
    /// 左面板收起时频谱从工作区顶行起、占满整个工作区高度；浏览器可见时
    /// 频谱只占右侧列表区；半屏则列表与频谱各占一半。
    #[test]
    fn full_spectrum_takes_over_list_area_like_tuneux() {
        let config = Config::default();
        let mut app = App::new_without_audio(&config);
        let metrics = |panel: LeftPanel, mode: SpectrumMode| {
            layout_metrics(
                (100, 30),
                mode,
                LyricsMode::Hidden,
                panel,
                false,
                SearchTarget::Playlist,
                0.5,
            )
        };
        let workspace_lines = |app: &mut App, panel: LeftPanel, mode: SpectrumMode| {
            app.left_panel = panel;
            app.spectrum_mode = mode;
            app.lyrics_mode = LyricsMode::Hidden;
            let backend = ratatui::backend::TestBackend::new(100, 30);
            let mut terminal = ratatui::Terminal::new(backend).expect("建终端");
            terminal
                .draw(|f| super::draw(f, app, &config, &[], std::time::Duration::ZERO))
                .expect("绘制");
            let buf = terminal.backend().buffer();
            let m = metrics(panel, mode);
            let top = (m.menu_bar_h + m.now_playing_h) as usize;
            (top..top + m.workspace_h as usize)
                .map(|y| {
                    let row = u16::try_from(y).expect("行号在 u16 范围内");
                    (0..buf.area.width)
                        .map(|x| buf[(x, row)].symbol().chars().next().unwrap_or(' '))
                        .collect::<String>()
                })
                // 标题里的汉字之间会补空格对齐终端格宽，比对前去掉空白。
                .map(|line| line.split_whitespace().collect::<String>())
                .collect::<Vec<_>>()
        };

        // 左面板收起：不给播放列表留高度，频谱占满工作区，标题在顶行。
        let m = metrics(LeftPanel::Hidden, SpectrumMode::Full);
        assert_eq!(m.playlist_panel_h, 0, "全屏时不给播放列表留高度");
        assert_eq!(m.spectrum_panel_h, m.workspace_h, "频谱应占满工作区高度");
        let lines = workspace_lines(&mut app, LeftPanel::Hidden, SpectrumMode::Full);
        assert_eq!(lines.len(), m.workspace_h as usize);
        assert!(
            lines[0].contains("频谱"),
            "工作区顶行应是频谱外框：{:?}",
            lines[0]
        );
        assert!(
            !lines.iter().any(|line| line.contains("播放列表")),
            "全屏时工作区不应出现播放列表：{lines:?}"
        );

        // 浏览器可见：频谱只占右侧列表区，顶行左侧仍是浏览器外框。
        let m = metrics(LeftPanel::Browser, SpectrumMode::Full);
        assert_eq!(m.browser_visible_h, m.workspace_h as usize - 2);
        assert_eq!(m.spectrum_panel_h, m.workspace_h);
        let lines = workspace_lines(&mut app, LeftPanel::Browser, SpectrumMode::Full);
        let title_x = lines[0].find("频谱").expect("频谱外框应在工作区顶行");
        assert!(
            title_x > 10,
            "浏览器可见时频谱应从右侧列表区起：{:?}",
            lines[0]
        );

        // 对照：半屏列表与频谱各占一半，工作区顶行是播放列表。
        let m = metrics(LeftPanel::Hidden, SpectrumMode::Half);
        assert_eq!(m.playlist_panel_h, m.workspace_h / 2);
        assert_eq!(m.spectrum_panel_h, m.workspace_h - m.workspace_h / 2);
        let lines = workspace_lines(&mut app, LeftPanel::Hidden, SpectrumMode::Half);
        assert!(
            lines[0].contains("播放列表"),
            "半屏时工作区顶行应是播放列表：{:?}",
            lines[0]
        );
    }
}
