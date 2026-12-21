//! 测量面板：样本峰值、300ms 平均电平与立体声相关性。
//! 默认使用现代石墨样式；深蓝使用 DOS 色板与连续电平条；
//! 灰白/暗彩复用各自 STN 色板、点阵文字和分段电平条。

use eframe::egui::{Align2, Color32, FontId, Pos2, Rect, Stroke, StrokeKind, Ui, Vec2};
use tuneux_corex::MeterSnapshot;

const BG: Color32 = Color32::from_rgb(18, 22, 25);
const PANEL: Color32 = Color32::from_rgb(27, 33, 38);
const FRAME: Color32 = Color32::from_rgb(76, 86, 92);
const DIM: Color32 = Color32::from_rgb(126, 143, 148);
const GREEN: Color32 = Color32::from_rgb(76, 211, 160);
const CYAN: Color32 = Color32::from_rgb(77, 197, 221);
const AMBER: Color32 = Color32::from_rgb(235, 177, 70);
const RED: Color32 = Color32::from_rgb(232, 79, 65);

pub fn next_reference(reference: i32) -> i32 {
    if reference == -18 {
        -20
    } else {
        -18
    }
}

fn db(level: f32) -> f32 {
    if !level.is_finite() || level <= 0.000_001 {
        -60.0
    } else {
        (20.0 * level.log10()).max(-60.0)
    }
}

fn uses_custom_meter_style(skin: &crate::theme::Skin) -> bool {
    crate::theme::uses_stn_rendering(skin) || skin.name == "深蓝"
}

fn custom_palette(ui: &Ui) -> Option<crate::theme::Palette> {
    crate::theme::active_skin()
        .as_ref()
        .is_some_and(uses_custom_meter_style)
        .then(|| crate::theme::Palette::current(ui.ctx()))
}

fn stn_enabled() -> bool {
    crate::theme::active_skin()
        .as_ref()
        .is_some_and(crate::theme::uses_stn_rendering)
}

fn text(
    painter: &eframe::egui::Painter,
    at: Pos2,
    align: Align2,
    value: impl Into<String>,
    size: f32,
    color: Color32,
    mono: bool,
) {
    let value = value.into();
    let is_stn = crate::theme::active_skin()
        .as_ref()
        .is_some_and(crate::theme::uses_stn_rendering);
    if is_stn {
        super::vu::paint_dot_text(painter, at, align, &value, (size / 8.0).max(1.0), color);
        return;
    }
    let font = if mono {
        FontId::monospace(size)
    } else {
        FontId::proportional(size)
    };
    painter.text(at, align, value, font, color);
}

fn frame(ui: &mut Ui, rect: Rect, title: &str) -> Rect {
    let painter = ui.painter();
    let custom = custom_palette(ui);
    let bg = custom.map_or(BG, |palette| palette.bg);
    let frame = custom.map_or(FRAME, |palette| palette.border);
    let dim = custom.map_or(DIM, |palette| palette.dim);
    let corner = if custom.is_some() { 0.0 } else { 4.0 };
    painter.rect_filled(rect, corner, bg);
    painter.rect_stroke(
        rect,
        corner,
        Stroke::new(1.0_f32, frame),
        StrokeKind::Inside,
    );
    text(
        painter,
        rect.left_top() + Vec2::new(10.0, 6.0),
        Align2::LEFT_TOP,
        title,
        12.0,
        dim,
        true,
    );
    for x in [rect.left() + 7.0, rect.right() - 7.0] {
        for y in [rect.top() + 7.0, rect.bottom() - 7.0] {
            if custom.is_some() {
                painter.rect_filled(
                    Rect::from_center_size(Pos2::new(x, y), Vec2::splat(3.0)),
                    0.0,
                    frame,
                );
            } else {
                painter.circle_filled(Pos2::new(x, y), 2.5, frame);
                painter.circle_filled(Pos2::new(x - 0.6, y - 0.6), 0.8, dim);
            }
        }
    }
    rect.shrink2(Vec2::new(12.0, 26.0))
}

fn level_bar(
    ui: &mut Ui,
    rect: Rect,
    label: &str,
    value: f32,
    color: Color32,
    number: String,
    secondary: String,
) {
    let painter = ui.painter_at(rect);
    let custom = custom_palette(ui);
    let panel = custom.map_or(PANEL, |palette| palette.bg);
    let frame = custom.map_or(FRAME, |palette| palette.border);
    let dim = custom.map_or(DIM, |palette| palette.dim);
    let corner = if custom.is_some() { 0.0 } else { 3.0 };
    painter.rect_filled(rect, corner, panel);
    painter.rect_stroke(
        rect,
        corner,
        Stroke::new(1.0_f32, frame),
        StrokeKind::Inside,
    );
    text(
        &painter,
        rect.left_top() + Vec2::new(9.0, 6.0),
        Align2::LEFT_TOP,
        label,
        12.0,
        dim,
        true,
    );
    text(
        &painter,
        rect.right_top() + Vec2::new(-9.0, 5.0),
        Align2::RIGHT_TOP,
        number,
        21.0,
        color,
        true,
    );
    text(
        &painter,
        rect.right_bottom() + Vec2::new(-9.0, -6.0),
        Align2::RIGHT_BOTTOM,
        secondary,
        11.0,
        dim,
        true,
    );
    let bar = Rect::from_min_size(
        Pos2::new(rect.left() + 10.0, rect.center().y + 3.0),
        Vec2::new((rect.width() - 20.0).max(1.0), 8.0),
    );
    let fraction = value.clamp(0.0, 1.0);
    if let Some(palette) = custom.filter(|_| stn_enabled()) {
        let cells = (bar.width() / 10.0).floor().max(1.0) as usize;
        let active = (fraction * cells as f32).ceil() as usize;
        for index in 0..cells {
            let is_active = index < active;
            super::vu::paint_dot_text(
                &painter,
                Pos2::new(bar.left() + index as f32 * 10.0, bar.center().y),
                Align2::LEFT_CENTER,
                if is_active { "█" } else { "░" },
                1.2,
                if is_active { color } else { palette.grid },
            );
        }
    } else {
        let track = custom.map_or(Color32::from_rgb(10, 14, 16), |palette| {
            palette.bg.gamma_multiply(0.55)
        });
        painter.rect_filled(bar, 2.0, track);
        if fraction > 0.0 {
            painter.rect_filled(
                Rect::from_min_size(
                    bar.min,
                    Vec2::new((bar.width() * fraction).max(1.0), bar.height()),
                ),
                2.0,
                color,
            );
        }
    }
    for tick in [0.0, 0.25, 0.5, 0.75, 1.0] {
        let x = bar.left() + bar.width() * tick;
        let from = Pos2::new(x, bar.top() - 2.0);
        let to = Pos2::new(x, bar.bottom() + 2.0);
        if stn_enabled() {
            super::vu::paint_dot_line(&painter, from, to, 0.8, frame);
        } else {
            painter.line_segment([from, to], Stroke::new(0.6_f32, frame));
        }
    }
}

fn peak_section(ui: &mut Ui, rect: Rect, left: f32, right: f32, clips: (u64, u64)) {
    let height = (rect.height() - 12.0) / 2.0;
    let top = Rect::from_min_size(rect.min, Vec2::new(rect.width(), height));
    let bottom = Rect::from_min_size(
        Pos2::new(rect.left(), top.bottom() + 12.0),
        Vec2::new(rect.width(), height),
    );
    let left_db = db(left);
    let right_db = db(right);
    let custom = custom_palette(ui);
    let normal = custom.map_or(GREEN, |palette| palette.bar);
    let alert = custom.map_or(RED, |palette| {
        if stn_enabled() {
            palette.peak
        } else {
            palette.level_high
        }
    });
    let left_color = if left_db >= 0.0 { alert } else { normal };
    let right_color = if right_db >= 0.0 { alert } else { normal };
    level_bar(
        ui,
        top,
        "L · SAMPLE PEAK",
        ((left_db + 60.0) / 60.0).clamp(0.0, 1.0),
        left_color,
        format!("{left_db:+.1} dBFS",),
        format!("CLIP {0}", clips.0),
    );
    level_bar(
        ui,
        bottom,
        "R · SAMPLE PEAK",
        ((right_db + 60.0) / 60.0).clamp(0.0, 1.0),
        right_color,
        format!("{right_db:+.1} dBFS"),
        format!("CLIP {0}", clips.1),
    );
}

fn rms_section(ui: &mut Ui, rect: Rect, left: f32, right: f32, reference: i32) {
    let height = (rect.height() - 12.0) / 2.0;
    let top = Rect::from_min_size(rect.min, Vec2::new(rect.width(), height));
    let bottom = Rect::from_min_size(
        Pos2::new(rect.left(), top.bottom() + 12.0),
        Vec2::new(rect.width(), height),
    );
    let left_db = db(left) - reference as f32;
    let right_db = db(right) - reference as f32;
    let color = custom_palette(ui).map_or(CYAN, |palette| palette.bar);
    level_bar(
        ui,
        top,
        "L · 300ms RMS",
        ((left_db + 20.0) / 23.0).clamp(0.0, 1.0),
        color,
        format!("{left_db:+.1} VU"),
        format!("0 VU = {reference} dBFS"),
    );
    level_bar(
        ui,
        bottom,
        "R · 300ms RMS",
        ((right_db + 20.0) / 23.0).clamp(0.0, 1.0),
        color,
        format!("{right_db:+.1} VU"),
        format!("0 VU = {reference} dBFS"),
    );
}

fn correlation_section(ui: &mut Ui, rect: Rect, correlation: f32) {
    let painter = ui.painter_at(rect);
    let custom = custom_palette(ui);
    let panel = custom.map_or(PANEL, |palette| palette.bg);
    let frame = custom.map_or(FRAME, |palette| palette.border);
    let dim = custom.map_or(DIM, |palette| palette.dim);
    let corner = if custom.is_some() { 0.0 } else { 3.0 };
    painter.rect_filled(rect, corner, panel);
    painter.rect_stroke(
        rect,
        corner,
        Stroke::new(1.0_f32, frame),
        StrokeKind::Inside,
    );
    text(
        &painter,
        rect.left_top() + Vec2::new(10.0, 7.0),
        Align2::LEFT_TOP,
        "STEREO CORRELATION",
        12.0,
        dim,
        true,
    );
    let value = if correlation.is_finite() {
        correlation.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    let color = custom.map_or(if value < 0.0 { AMBER } else { GREEN }, |palette| {
        if value < 0.0 {
            if stn_enabled() {
                palette.peak
            } else {
                palette.level_high
            }
        } else {
            palette.bar
        }
    });
    let compact = rect.height() < 180.0;
    let (value_at, value_align, value_size) = if compact {
        (
            rect.right_top() + Vec2::new(-10.0, 28.0),
            Align2::RIGHT_TOP,
            24.0,
        )
    } else {
        (
            Pos2::new(rect.center().x, rect.top() + 45.0),
            Align2::CENTER_TOP,
            30.0,
        )
    };
    text(
        &painter,
        value_at,
        value_align,
        format!("{value:+.3}",),
        value_size,
        color,
        true,
    );
    let state = if value < 0.0 {
        "PHASE RISK"
    } else {
        "MONO SAFE"
    };
    let state_at = if compact {
        rect.left_top() + Vec2::new(10.0, 38.0)
    } else {
        Pos2::new(rect.center().x, rect.top() + 82.0)
    };
    text(
        &painter,
        state_at,
        if compact {
            Align2::LEFT_TOP
        } else {
            Align2::CENTER_TOP
        },
        state,
        if compact { 11.0 } else { 13.0 },
        color,
        true,
    );
    let bar = Rect::from_min_size(
        Pos2::new(
            rect.left() + 18.0,
            rect.bottom() - if compact { 22.0 } else { 34.0 },
        ),
        Vec2::new((rect.width() - 36.0).max(1.0), 8.0),
    );
    let center = bar.center().x;
    let x = center + value * bar.width() * 0.5;
    if let Some(palette) = custom.filter(|_| stn_enabled()) {
        let cells = (bar.width() / 10.0).floor().max(1.0) as usize;
        for index in 0..cells {
            let cell_value = index as f32 / (cells - 1).max(1) as f32 * 2.0 - 1.0;
            let is_active = if value >= 0.0 {
                cell_value >= 0.0 && cell_value <= value
            } else {
                cell_value <= 0.0 && cell_value >= value
            };
            super::vu::paint_dot_text(
                &painter,
                Pos2::new(bar.left() + index as f32 * 10.0, bar.center().y),
                Align2::LEFT_CENTER,
                if is_active { "█" } else { "░" },
                1.2,
                if is_active { color } else { palette.grid },
            );
        }
        super::vu::paint_dot_line(
            &painter,
            Pos2::new(center, bar.top() - 5.0),
            Pos2::new(center, bar.bottom() + 5.0),
            1.2,
            dim,
        );
        super::vu::paint_dot_line(
            &painter,
            Pos2::new(x, bar.top() - 4.0),
            Pos2::new(x, bar.bottom() + 4.0),
            3.0,
            color,
        );
    } else {
        let track = custom.map_or(Color32::from_rgb(10, 14, 16), |palette| {
            palette.bg.gamma_multiply(0.55)
        });
        painter.rect_filled(bar, 2.0, track);
        painter.line_segment(
            [
                Pos2::new(center, bar.top() - 5.0),
                Pos2::new(center, bar.bottom() + 5.0),
            ],
            Stroke::new(1.0_f32, dim),
        );
        painter.line_segment(
            [
                Pos2::new(x, bar.top() - 4.0),
                Pos2::new(x, bar.bottom() + 4.0),
            ],
            Stroke::new(2.0_f32, color),
        );
    }
    text(
        &painter,
        bar.left_bottom() + Vec2::new(0.0, 5.0),
        Align2::LEFT_TOP,
        "-1",
        10.0,
        dim,
        true,
    );
    text(
        &painter,
        bar.right_bottom() + Vec2::new(0.0, 5.0),
        Align2::RIGHT_TOP,
        "+1",
        10.0,
        dim,
        true,
    );
}

pub fn paint(ui: &mut Ui, rect: Rect, snapshot: MeterSnapshot, peak: (f32, f32), reference: i32) {
    let inner = frame(ui, rect, "TUNEUX / METERING");
    if inner.width() < 240.0 || inner.height() < 150.0 {
        return;
    }
    if inner.width() >= 620.0 {
        let gap = 18.0;
        let right_width = (inner.width() * 0.34).clamp(190.0, 280.0);
        let left_rect = Rect::from_min_size(
            inner.min,
            Vec2::new(inner.width() - right_width - gap, inner.height()),
        );
        let right_rect = Rect::from_min_size(
            Pos2::new(left_rect.right() + gap, inner.top()),
            Vec2::new(right_width, inner.height()),
        );
        let left_height = (inner.height() - gap) / 2.0;
        let peak_rect =
            Rect::from_min_size(left_rect.min, Vec2::new(left_rect.width(), left_height));
        let rms_rect = Rect::from_min_size(
            Pos2::new(left_rect.left(), peak_rect.bottom() + gap),
            Vec2::new(left_rect.width(), left_height),
        );
        peak_section(
            ui,
            peak_rect,
            peak.0,
            peak.1,
            (snapshot.clip_left, snapshot.clip_right),
        );
        rms_section(
            ui,
            rms_rect,
            snapshot.rms_left,
            snapshot.rms_right,
            reference,
        );
        correlation_section(ui, right_rect, snapshot.correlation);
    } else if inner.width() >= 420.0 {
        let gap = 12.0;
        let correlation_height = 100.0;
        let upper_height = inner.height() - correlation_height - gap;
        let column_width = (inner.width() - gap) / 2.0;
        let peak_rect = Rect::from_min_size(inner.min, Vec2::new(column_width, upper_height));
        let rms_rect = Rect::from_min_size(
            Pos2::new(peak_rect.right() + gap, inner.top()),
            Vec2::new(column_width, upper_height),
        );
        let corr_rect = Rect::from_min_size(
            Pos2::new(inner.left(), peak_rect.bottom() + gap),
            Vec2::new(inner.width(), correlation_height),
        );
        peak_section(
            ui,
            peak_rect,
            peak.0,
            peak.1,
            (snapshot.clip_left, snapshot.clip_right),
        );
        rms_section(
            ui,
            rms_rect,
            snapshot.rms_left,
            snapshot.rms_right,
            reference,
        );
        correlation_section(ui, corr_rect, snapshot.correlation);
    } else {
        let mut scroll_ui = ui.new_child(eframe::egui::UiBuilder::new().max_rect(inner));
        eframe::egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .max_height(inner.height())
            .show(&mut scroll_ui, |ui| {
                let gap = 12.0;
                let content_height = 440.0;
                let content = Rect::from_min_size(
                    ui.cursor().min,
                    Vec2::new(ui.available_width(), content_height),
                );
                ui.allocate_rect(content, eframe::egui::Sense::hover());
                let peak_height = content_height * 0.36;
                let rms_height = content_height * 0.36;
                let peak_rect =
                    Rect::from_min_size(content.min, Vec2::new(content.width(), peak_height));
                let rms_rect = Rect::from_min_size(
                    Pos2::new(content.left(), peak_rect.bottom() + gap),
                    Vec2::new(content.width(), rms_height),
                );
                let corr_rect = Rect::from_min_size(
                    Pos2::new(content.left(), rms_rect.bottom() + gap),
                    Vec2::new(
                        content.width(),
                        content_height - peak_height - rms_height - gap * 2.0,
                    ),
                );
                peak_section(
                    ui,
                    peak_rect,
                    peak.0,
                    peak.1,
                    (snapshot.clip_left, snapshot.clip_right),
                );
                rms_section(
                    ui,
                    rms_rect,
                    snapshot.rms_left,
                    snapshot.rms_right,
                    reference,
                );
                correlation_section(ui, corr_rect, snapshot.correlation);
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_toggles_only_between_supported_values() {
        assert_eq!(next_reference(-18), -20);
        assert_eq!(next_reference(-20), -18);
        assert_eq!(next_reference(-19), -18);
    }

    #[test]
    fn deepblue_uses_custom_colors_without_stn_rendering() {
        let deepblue = crate::theme::Skin::named("深蓝");
        assert!(uses_custom_meter_style(&deepblue));
        assert!(!crate::theme::uses_stn_rendering(&deepblue));
        assert!(uses_custom_meter_style(&crate::theme::Skin::named("灰白")));
        assert!(!uses_custom_meter_style(&crate::theme::Skin::named(
            "磷光绿"
        )));
    }

    #[test]
    fn amplitude_db_is_finite_and_clamped() {
        assert_eq!(db(0.0), -60.0);
        assert_eq!(db(f32::NAN), -60.0);
        assert!((db(1.0) - 0.0).abs() < 1e-6);
        assert!((db(0.5) + 6.0206).abs() < 0.001);
    }
}
