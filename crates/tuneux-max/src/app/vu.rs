//! GUI 指针表：egui 矢量表盘、刻度、过载区与完整指针。

mod mechanical;

use crate::theme::Palette;
use eframe::egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Stroke, StrokeKind, Ui, Vec2};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VuFace {
    Analog,
    Lcd,
    Crt,
    Warm,
    Precision,
    Amber,
}

#[derive(Debug, Clone, Copy)]
pub struct Channel {
    pub level: f32,
    pub frac: f32,
    pub ghost: f32,
    pub peak_level: f32,
    pub peak_frac: f32,
    pub history: [f32; 4],
}

pub(crate) use tuneux_commonx::lcd_text::dot_text_width;
pub use tuneux_commonx::lcd_text::StnHistory;
use tuneux_commonx::lcd_text::{dot_glyph, stn_quantize};
pub fn face_for_skin(skin: Option<&crate::theme::Skin>) -> VuFace {
    let name = skin.map(|skin| skin.name.as_str()).unwrap_or("");
    if name.contains("磷光") || name.to_ascii_lowercase().contains("phosphor") {
        VuFace::Crt
    } else if name.contains("深蓝")
        || name.contains("藏青")
        || name.contains("暗彩")
        || name.contains("灰白")
        || name.to_ascii_lowercase().contains("deepblue")
        || name.to_ascii_lowercase().contains("navy")
        || name.to_ascii_lowercase().contains("dimcolor")
    {
        VuFace::Lcd
    } else {
        VuFace::Analog
    }
}

pub fn face_for_preference(preference: &str, skin: Option<&crate::theme::Skin>) -> VuFace {
    match preference {
        "warm" => VuFace::Warm,
        "precision" => VuFace::Precision,
        "amber" => VuFace::Amber,
        _ => face_for_skin(skin),
    }
}

pub fn next_face_preference(preference: &str) -> &'static str {
    match preference {
        "auto" => "warm",
        "warm" => "precision",
        "precision" => "amber",
        _ => "auto",
    }
}

pub fn face_preference_label_key(preference: &str) -> &'static str {
    match preference {
        "warm" => "vu.face_warm",
        "precision" => "vu.face_precision",
        "amber" => "vu.face_amber",
        _ => "vu.face_auto",
    }
}

#[cfg(test)]
fn level_to_frac(level: f32) -> f32 {
    level_to_frac_with_max_db(level, 3.0)
}

pub fn level_to_frac_for_face(level: f32, face: VuFace) -> f32 {
    let max_db = if matches!(face, VuFace::Warm | VuFace::Amber) {
        5.0
    } else {
        3.0
    };
    level_to_frac_with_max_db(level, max_db)
}

fn level_to_frac_with_max_db(level: f32, max_db: f32) -> f32 {
    if !level.is_finite() || level <= 0.0001 {
        return 0.0;
    }
    ((20.0 * level.log10() + 20.0) / (max_db + 20.0)).clamp(0.0, 1.0)
}

fn level_db(level: f32) -> f32 {
    if !level.is_finite() || level <= 0.0001 {
        -20.0
    } else {
        (20.0 * level.log10()).clamp(-20.0, 3.0)
    }
}

fn level_text(level: f32) -> String {
    if !level.is_finite() || level <= 0.0001 {
        "-∞".to_string()
    } else {
        format!("{:+.1} dB", level_db(level))
    }
}

pub fn needle() -> tuneux_commonx::gauge::NeedlePhys {
    tuneux_commonx::gauge::NeedlePhys::new(0.9, 1.1)
}

pub fn advance_ghost(ghost: &mut f32, current: f32, dt: f32) {
    let alpha = if dt.is_finite() && dt > 0.0 {
        1.0 - (-dt / 0.65).exp()
    } else {
        0.0
    };
    *ghost += (current - *ghost) * alpha.clamp(0.0, 1.0);
}

pub(crate) fn paint_dot_text(
    painter: &Painter,
    at: Pos2,
    anchor: Align2,
    text: &str,
    dot_px: f32,
    color: Color32,
) {
    let chars = text.chars().count();
    if chars == 0 || !dot_px.is_finite() || dot_px <= 0.0 {
        return;
    }
    let width = dot_text_width(text, dot_px);
    let height = 7.0 * dot_px;
    let x = match anchor {
        Align2::RIGHT_TOP | Align2::RIGHT_CENTER | Align2::RIGHT_BOTTOM => at.x - width,
        Align2::CENTER_TOP | Align2::CENTER_CENTER | Align2::CENTER_BOTTOM => at.x - width * 0.5,
        _ => at.x,
    };
    let y = match anchor {
        Align2::LEFT_CENTER | Align2::CENTER_CENTER | Align2::RIGHT_CENTER => at.y - height * 0.5,
        Align2::LEFT_BOTTOM | Align2::CENTER_BOTTOM | Align2::RIGHT_BOTTOM => at.y - height,
        _ => at.y,
    };
    for (index, ch) in text.chars().enumerate() {
        let glyph = dot_glyph(ch).unwrap_or([0; 7]);
        for (row, bits) in glyph.into_iter().enumerate() {
            for col in 0..5 {
                if bits & (1_u8 << (4 - col)) == 0 {
                    continue;
                }
                let position = Pos2::new(
                    x + (index * 6 + col) as f32 * dot_px,
                    y + row as f32 * dot_px,
                );
                painter.rect_filled(
                    Rect::from_min_size(position, Vec2::splat(dot_px * 0.72)),
                    0.2,
                    color,
                );
            }
        }
    }
}

pub(crate) fn paint_dot_line(
    painter: &Painter,
    start: Pos2,
    end: Pos2,
    width: f32,
    color: Color32,
) {
    let delta = end - start;
    let length = delta.length();
    if !length.is_finite() || length <= 0.0 || !width.is_finite() || width <= 0.0 {
        return;
    }
    let side = (width * 0.55).max(1.0);
    let spacing = side + 1.2;
    let steps = (length / spacing).ceil().max(1.0) as usize;
    for index in 0..=steps {
        let position = start + delta * (index as f32 / steps as f32);
        painter.rect_filled(
            Rect::from_center_size(position, Vec2::splat(side)),
            0.2,
            color,
        );
    }
}

fn paint_stn_segmented(
    painter: &Painter,
    point: &impl Fn(f32, f32) -> Pos2,
    value: f32,
    color: Color32,
    alpha: u8,
    show_off: bool,
) {
    let angle = (220.0 + stn_quantize(value) * 100.0).to_radians();
    if show_off {
        let off = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 12);
        for index in 0..16 {
            let from = -0.16 + index as f32 * 1.02 / 16.0;
            paint_dot_line(
                painter,
                point(angle, from),
                point(angle, from + 0.052),
                2.6,
                off,
            );
        }
    }
    let active = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha);
    for index in 0..16 {
        let from = -0.16 + index as f32 * 1.02 / 16.0;
        paint_dot_line(
            painter,
            point(angle, from),
            point(angle, from + 0.052),
            if show_off { 5.8 } else { 3.2 },
            active,
        );
    }
}

fn paint_stn_needles(
    painter: &Painter,
    point: &impl Fn(f32, f32) -> Pos2,
    center: Pos2,
    channel: Channel,
    palette: Palette,
) {
    for (index, value) in channel.history.iter().rev().enumerate() {
        if stn_quantize(*value) == stn_quantize(channel.frac) {
            continue;
        }
        paint_stn_segmented(
            painter,
            point,
            *value,
            palette.fg,
            12 + index as u8 * 8,
            false,
        );
    }
    paint_stn_segmented(painter, point, channel.frac, palette.fg, 255, true);
    let pivot = Rect::from_center_size(center, Vec2::splat(7.0));
    painter.rect_filled(pivot, 0.0, palette.fg);
    let pivot_inner = Rect::from_center_size(center, Vec2::splat(3.0));
    painter.rect_filled(pivot_inner, 0.0, palette.bg);
}

fn paint_dos_line(painter: &Painter, start: Pos2, end: Pos2, width: f32, color: Color32) {
    let round = |point: Pos2| Pos2::new(point.x.round(), point.y.round());
    painter.line_segment([round(start), round(end)], Stroke::new(width, color));
}

fn dos_tick_color(db: f32, palette: Palette) -> Color32 {
    if db > 0.0 {
        palette.level_high
    } else if db == 0.0 {
        palette.key
    } else {
        palette.fg
    }
}

fn paint_dos_segmented(
    painter: &Painter,
    point: &impl Fn(f32, f32) -> Pos2,
    value: f32,
    color: Color32,
    width: f32,
) {
    let angle = (220.0 + stn_quantize(value) * 100.0).to_radians();
    for index in 0..16 {
        let from = -0.16 + index as f32 * 1.02 / 16.0;
        paint_dos_line(
            painter,
            point(angle, from),
            point(angle, from + 0.052),
            width,
            color,
        );
    }
}

fn paint_dos_needles(
    painter: &Painter,
    point: &impl Fn(f32, f32) -> Pos2,
    center: Pos2,
    channel: Channel,
    palette: Palette,
) {
    if (channel.ghost - channel.frac).abs() > 0.0001 {
        paint_dos_segmented(
            painter,
            point,
            channel.ghost,
            palette.border.gamma_multiply(0.4),
            2.4,
        );
    }
    paint_dos_segmented(painter, point, channel.frac, palette.peak, 4.5);
    let pivot = Rect::from_center_size(center, Vec2::splat(10.0));
    painter.rect_filled(pivot, 0.0, palette.peak);
    let pivot_inner = Rect::from_center_size(center, Vec2::splat(4.0));
    painter.rect_filled(pivot_inner, 0.0, palette.bg);
}

pub fn paint_panel(
    ui: &mut Ui,
    rect: Rect,
    left: Channel,
    right: Channel,
    face: VuFace,
    palette: Palette,
) {
    let gap = 32.0;
    if rect.width() >= 480.0 {
        let width = (rect.width() - gap) / 2.0;
        let left_rect = Rect::from_min_size(rect.min, Vec2::new(width, rect.height()));
        let right_rect = Rect::from_min_size(
            Pos2::new(rect.left() + width + gap, rect.top()),
            Vec2::new(width, rect.height()),
        );
        paint_gauge(ui, left_rect, "L", left, face, palette);
        paint_gauge(ui, right_rect, "R", right, face, palette);
    } else {
        let height = (rect.height() - gap) / 2.0;
        let left_rect = Rect::from_min_size(rect.min, Vec2::new(rect.width(), height));
        let right_rect = Rect::from_min_size(
            Pos2::new(rect.left(), rect.top() + height + gap),
            Vec2::new(rect.width(), height),
        );
        paint_gauge(ui, left_rect, "L", left, face, palette);
        paint_gauge(ui, right_rect, "R", right, face, palette);
    }
}

fn paint_gauge(
    ui: &mut Ui,
    rect: Rect,
    label: &str,
    channel: Channel,
    face: VuFace,
    palette: Palette,
) {
    if let Some(mechanical) = mechanical::MechanicalFace::from_face(face) {
        mechanical::paint(ui, rect, label, channel, mechanical);
        return;
    }
    let active_skin = crate::theme::active_skin();
    let is_stn = active_skin
        .as_ref()
        .is_some_and(crate::theme::uses_stn_rendering);
    let is_dos = active_skin.as_ref().is_some_and(|skin| skin.name == "深蓝");
    let painter = ui.painter();
    let corner = if is_dos { 0.0 } else { 4.0 };
    painter.rect_filled(rect, corner, palette.bg);
    painter.rect_stroke(
        rect,
        corner,
        Stroke::new(if is_dos { 2.0_f32 } else { 1.0_f32 }, palette.grid),
        StrokeKind::Inside,
    );
    if is_dos {
        painter.rect_stroke(
            rect.shrink(4.0),
            0.0,
            Stroke::new(1.0_f32, palette.border),
            StrokeKind::Inside,
        );
    }

    let center = Pos2::new(
        rect.center().x,
        rect.bottom() - if is_stn { 32.0 } else { 20.0 },
    );
    let radius = if is_stn {
        (rect.width() * 0.44).min(rect.height() * 0.72)
    } else {
        (rect.width() * 0.38).min(rect.height() * 0.62)
    };
    // 灰白与暗彩使用扁平椭圆刻度，与圆形表盘的其他皮肤区分。
    let arc_y_scale = if is_stn { 0.72 } else { 1.0 };
    let point = |angle: f32, scale: f32| {
        center
            + Vec2::new(
                angle.cos() * radius * scale,
                angle.sin() * radius * scale * arc_y_scale,
            )
    };
    let angle_for = |db: f32| (220.0 + ((db + 20.0) / 23.0).clamp(0.0, 1.0) * 100.0).to_radians();
    let tick = |db: f32, from: f32, to: f32, color: Color32, width: f32| {
        let angle = angle_for(db);
        if is_stn {
            paint_dot_line(painter, point(angle, from), point(angle, to), width, color);
        } else if is_dos {
            paint_dos_line(painter, point(angle, from), point(angle, to), width, color);
        } else {
            painter.line_segment(
                [point(angle, from), point(angle, to)],
                Stroke::new(width, color),
            );
        }
    };

    for index in 0..=64 {
        let db = -20.0 + index as f32 * 23.0 / 64.0;
        tick(db, 1.0, 1.012, palette.grid, 1.0);
    }
    for index in 0..=8 {
        let db = index as f32 * 3.0 / 8.0;
        tick(
            db,
            1.0,
            1.012,
            palette.level_high,
            if is_stn { 2.4 } else { 1.5 },
        );
    }

    for db in [
        -20.0, -17.5, -15.0, -12.5, -10.0, -7.5, -5.0, -2.5, 0.0, 1.0, 2.0, 3.0,
    ] {
        let major = matches!(db, -20.0 | -15.0 | -10.0 | -5.0 | 0.0 | 3.0);
        tick(
            db,
            if is_stn && major {
                0.78
            } else if major {
                0.82
            } else {
                0.88
            },
            0.96,
            if is_dos {
                dos_tick_color(db, palette)
            } else if major {
                palette.fg
            } else {
                palette.grid
            },
            if is_dos && major {
                2.6
            } else if is_dos {
                1.2
            } else if is_stn && major {
                2.4
            } else if is_stn {
                1.4
            } else if major {
                1.6
            } else {
                1.0
            },
        );
        if major {
            let text = if db > 0.0 {
                format!("+{db}")
            } else {
                format!("{db}")
            };
            let at = point(angle_for(db), if is_stn { 1.12 } else { 1.08 });
            if is_stn {
                paint_dot_text(painter, at, Align2::CENTER_CENTER, &text, 2.4, palette.dim);
            } else {
                painter.text(
                    at,
                    Align2::CENTER_CENTER,
                    text,
                    FontId::monospace(if is_dos { 14.0 } else { 11.0 }),
                    if is_dos {
                        dos_tick_color(db, palette)
                    } else {
                        palette.dim
                    },
                );
            }
        }
    }

    let vu_at = Pos2::new(center.x, center.y - radius * 0.42);
    if is_stn {
        paint_dot_text(
            painter,
            vu_at,
            Align2::CENTER_CENTER,
            "VU",
            4.2,
            palette.dim,
        );
    } else {
        painter.text(
            vu_at,
            Align2::CENTER_CENTER,
            "VU",
            FontId::monospace(if is_dos { 20.0 } else { 11.0 }),
            if is_dos { palette.border } else { palette.dim },
        );
    }

    if is_stn {
        paint_stn_needles(painter, &point, center, channel, palette);
    } else if is_dos {
        paint_dos_needles(painter, &point, center, channel, palette);
    } else {
        let angle = (220.0 + channel.frac.clamp(0.0, 1.0) * 100.0).to_radians();
        if face != VuFace::Analog && (channel.ghost - channel.frac).abs() > 0.0001 {
            let ghost_angle = (220.0 + channel.ghost.clamp(0.0, 1.0) * 100.0).to_radians();
            painter.line_segment(
                [point(ghost_angle, -0.16), point(ghost_angle, 0.86)],
                Stroke::new(1.4_f32, palette.fg.gamma_multiply(0.18)),
            );
        }
        if face == VuFace::Lcd {
            for index in 0..12 {
                let from = -0.16 + index as f32 * 1.02 / 12.0;
                painter.line_segment(
                    [point(angle, from), point(angle, from + 0.065)],
                    Stroke::new(2.2_f32, palette.fg),
                );
            }
            let pivot = Rect::from_center_size(center, Vec2::splat(7.0));
            painter.rect_filled(pivot, 0.0, palette.fg);
            let pivot_inner = Rect::from_center_size(center, Vec2::splat(3.0));
            painter.rect_filled(pivot_inner, 0.0, palette.bg);
        } else {
            painter.line_segment(
                [point(angle, -0.16), point(angle, 0.86)],
                Stroke::new(2.2_f32, palette.fg),
            );
            painter.circle_filled(center, 5.0, palette.fg);
            painter.circle_filled(center, 2.0, palette.bg);
        }
    }

    let inset_x = if is_stn { 22.0 } else { 6.0 };
    let inset_y = if is_stn { 16.0 } else { 6.0 };
    let level = level_text(channel.level);
    if is_stn {
        paint_dot_text(
            painter,
            Pos2::new(rect.left() + inset_x, rect.top() + inset_y),
            Align2::LEFT_TOP,
            label,
            3.0,
            palette.fg,
        );
        paint_dot_text(
            painter,
            Pos2::new(rect.right() - inset_x, rect.top() + inset_y),
            Align2::RIGHT_TOP,
            &level,
            3.0,
            palette.fg,
        );
    } else if is_dos {
        painter.text(
            Pos2::new(rect.left() + inset_x, rect.top() + inset_y),
            Align2::LEFT_TOP,
            label,
            FontId::monospace(18.0),
            palette.border,
        );
        painter.text(
            Pos2::new(rect.right() - inset_x, rect.top() + inset_y),
            Align2::RIGHT_TOP,
            level,
            FontId::monospace(18.0),
            palette.peak,
        );
    } else {
        painter.text(
            Pos2::new(rect.left() + inset_x, rect.top() + inset_y),
            Align2::LEFT_TOP,
            label,
            FontId::monospace(11.0),
            palette.fg,
        );
        painter.text(
            Pos2::new(rect.right() - inset_x, rect.top() + inset_y),
            Align2::RIGHT_TOP,
            level,
            FontId::monospace(11.0),
            palette.fg,
        );
    }
}

/// 灰白与暗彩的全局 STN 网格和边缘暗化；其它皮肤不增加绘制开销。
pub fn paint_stn_overlay(ui: &Ui, rect: Rect, palette: Palette) {
    let is_stn = crate::theme::active_skin()
        .as_ref()
        .is_some_and(crate::theme::uses_stn_rendering);
    if !is_stn || rect.width() < 8.0 || rect.height() < 8.0 {
        return;
    }
    let painter = ui.painter_at(rect);
    let grid = Color32::from_rgba_unmultiplied(palette.fg.r(), palette.fg.g(), palette.fg.b(), 8);
    let spacing = 4.0;
    let mut x = rect.left() + spacing;
    while x < rect.right() {
        painter.line_segment(
            [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
            Stroke::new(0.5_f32, grid),
        );
        x += spacing;
    }
    let mut y = rect.top() + spacing;
    while y < rect.bottom() {
        painter.line_segment(
            [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
            Stroke::new(0.5_f32, grid),
        );
        y += spacing;
    }
    for step in 0..12 {
        let alpha = 18 - step as u8;
        let color =
            Color32::from_rgba_unmultiplied(palette.fg.r(), palette.fg.g(), palette.fg.b(), alpha);
        painter.rect_stroke(
            rect.shrink(step as f32 * 2.0),
            0.0,
            Stroke::new(1.0_f32, color),
            StrokeKind::Inside,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_mapping_is_bounded_and_preserves_right_scale() {
        assert_eq!(level_to_frac(0.0), 0.0);
        assert_eq!(level_to_frac(f32::NAN), 0.0);
        assert!((level_to_frac(1.0) - 20.0 / 23.0).abs() < 1e-6);
        let quiet = level_to_frac(0.5);
        assert!(quiet > 0.0 && quiet < 1.0);
        assert!((level_db(0.5) + 6.0206).abs() < 0.001);
    }

    #[test]
    fn dos_scale_uses_yellow_zero_and_bright_red_overload() {
        let mut skin = crate::theme::Skin::named("深蓝");
        skin.key = Some(Color32::from_rgb(0xff, 0xff, 0x55));
        skin.level_high = Some(Color32::from_rgb(0xff, 0x55, 0x55));
        let palette = skin.palette();
        assert_eq!(dos_tick_color(0.0, palette), palette.key);
        assert_eq!(dos_tick_color(1.0, palette), palette.level_high);
        assert_eq!(dos_tick_color(-1.0, palette), palette.fg);
    }

    #[test]
    fn silence_has_infinite_db_label() {
        assert_eq!(level_text(0.0), "-∞");
        assert_eq!(level_text(f32::NAN), "-∞");
    }

    #[test]
    fn dot_font_covers_all_stn_vu_text() {
        for ch in "0123456789+-. %#@ABCDEFGHIJKLMNOPQRSTUVWXYZd∞".chars() {
            assert!(dot_glyph(ch).is_some(), "缺少 VU 点阵字形：{ch}");
        }
        for ch in tuneux_mediax::BarStyle::Matrix
            .pool()
            .iter()
            .flat_map(|text| text.chars())
        {
            assert!(dot_glyph(ch).is_some(), "缺少频谱点阵字形：{ch}");
        }
        assert!(dot_glyph('中').is_none());
        assert_ne!(dot_glyph('0'), dot_glyph('8'));
        assert!(dot_glyph('0')
            .expect("0 字形")
            .iter()
            .any(|bits| *bits != 0));
        assert_eq!(dot_text_width("L 100% ", 2.0), 82.0);
        assert_eq!(dot_text_width("", 2.0), 0.0);
        assert_eq!(dot_text_width("L", f32::NAN), 0.0);
    }

    #[test]
    fn stn_history_keeps_real_ordered_samples() {
        let mut history = StnHistory::default();
        history.push(0.25, 0.1);
        assert_eq!(history.history(), [0.0; 4]);
        history.push(0.5, 0.03);
        assert_eq!(history.history(), [0.5, 0.0, 0.0, 0.0]);
        history.push(0.75, 0.12);
        assert_eq!(history.history(), [0.75, 0.5, 0.0, 0.0]);
        history.push(f32::NAN, 0.12);
        assert_eq!(history.history(), [0.75, 0.5, 0.0, 0.0]);
    }

    #[test]
    fn stn_needle_is_quantized_to_sixteen_steps() {
        assert_eq!(stn_quantize(0.26), 0.25);
        assert_eq!(stn_quantize(0.30), 0.3125);
        assert_eq!(stn_quantize(f32::NAN), 0.0);
        assert_eq!(stn_quantize(2.0), 1.0);
    }

    #[test]
    fn gui_needle_is_slower_and_does_not_overshoot() {
        let mut gui = needle();
        let mut tui = tuneux_commonx::gauge::NeedlePhys::default();
        gui.update(0.0, 0.016);
        tui.update(0.0, 0.016);
        for _ in 0..12 {
            gui.update(1.0, 0.016);
            tui.update(1.0, 0.016);
        }
        assert!(gui.value() < tui.value());
        assert!((0.0..=1.0).contains(&gui.value()));

        let mut frame = needle();
        frame.update(0.0, 0.1);
        for _ in 0..20 {
            let value = frame.update(1.0, 0.1);
            assert!((0.0..=1.0).contains(&value));
        }
        assert!((frame.value() - 1.0).abs() < 0.02);
    }

    #[test]
    fn ghost_uses_elapsed_time_and_rejects_invalid_steps() {
        let mut ghost = 0.0;
        advance_ghost(&mut ghost, 1.0, 0.1);
        assert!((ghost - 0.142_596).abs() < 0.000_01);
        let settled = ghost;
        advance_ghost(&mut ghost, 0.0, 0.0);
        advance_ghost(&mut ghost, 0.0, f32::NAN);
        assert_eq!(ghost, settled);
    }

    #[test]
    fn face_mapping_uses_skin_identity_not_color_guesses() {
        let phosphor = crate::theme::Skin::parse("name=磷光绿", "").expect("皮肤");
        let navy = crate::theme::Skin::parse("name=藏青", "").expect("皮肤");
        let terminal = crate::theme::Skin::parse("name=终端原生", "").expect("皮肤");
        let graywhite = crate::theme::Skin::parse("name=灰白", "").expect("皮肤");
        assert_eq!(face_for_skin(Some(&phosphor)), VuFace::Crt);
        assert_eq!(face_for_skin(Some(&navy)), VuFace::Lcd);
        assert_eq!(face_for_skin(Some(&terminal)), VuFace::Analog);
        assert_eq!(face_for_skin(Some(&graywhite)), VuFace::Lcd);
        assert_eq!(face_for_skin(None), VuFace::Analog);
    }

    #[test]
    fn mechanical_face_preferences_and_ranges_are_deterministic() {
        assert_eq!(face_for_preference("warm", None), VuFace::Warm);
        assert_eq!(face_for_preference("precision", None), VuFace::Precision);
        assert_eq!(face_for_preference("amber", None), VuFace::Amber);
        assert_eq!(face_for_preference("wood", None), VuFace::Analog);
        assert_eq!(face_for_preference("auto", None), VuFace::Analog);
        assert_eq!(next_face_preference("auto"), "warm");
        assert_eq!(next_face_preference("warm"), "precision");
        assert_eq!(next_face_preference("precision"), "amber");
        assert_eq!(next_face_preference("amber"), "auto");
        assert_eq!(next_face_preference("wood"), "auto");
        assert!((level_to_frac_for_face(1.0, VuFace::Warm) - 20.0 / 25.0).abs() < 1e-6);
        assert!((level_to_frac_for_face(1.0, VuFace::Precision) - 20.0 / 23.0).abs() < 1e-6);
        let plus_five = 10.0_f32.powf(0.25);
        assert_eq!(level_to_frac_for_face(plus_five, VuFace::Amber), 1.0);
    }
}
