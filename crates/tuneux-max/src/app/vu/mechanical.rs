//! 机械 VU 表盘：暖黄、瓷白与琥珀的矢量绘制。

use super::{Channel, VuFace};
use eframe::egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Stroke, StrokeKind, Ui, Vec2};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MechanicalFace {
    Warm,
    Precision,
    Amber,
}

impl MechanicalFace {
    pub fn from_face(face: VuFace) -> Option<Self> {
        match face {
            VuFace::Warm => Some(Self::Warm),
            VuFace::Precision => Some(Self::Precision),
            VuFace::Amber => Some(Self::Amber),
            _ => None,
        }
    }

    fn max_db(self) -> f32 {
        if self == Self::Precision {
            3.0
        } else {
            5.0
        }
    }
}

#[derive(Clone, Copy)]
struct Style {
    top: Color32,
    bottom: Color32,
    ink: Color32,
    muted: Color32,
    alert: Color32,
    metal: Color32,
}

fn style(face: MechanicalFace) -> Style {
    match face {
        MechanicalFace::Warm => Style {
            top: Color32::from_rgb(229, 220, 172),
            bottom: Color32::from_rgb(190, 174, 107),
            ink: Color32::from_rgb(39, 37, 25),
            muted: Color32::from_rgb(83, 75, 44),
            alert: Color32::from_rgb(195, 48, 40),
            metal: Color32::from_rgb(135, 132, 108),
        },
        MechanicalFace::Precision => Style {
            top: Color32::from_rgb(247, 246, 238),
            bottom: Color32::from_rgb(205, 207, 197),
            ink: Color32::from_rgb(35, 37, 33),
            muted: Color32::from_rgb(105, 107, 98),
            alert: Color32::from_rgb(191, 52, 55),
            metal: Color32::from_rgb(133, 137, 132),
        },
        MechanicalFace::Amber => Style {
            top: Color32::from_rgb(103, 83, 38),
            bottom: Color32::from_rgb(48, 37, 15),
            ink: Color32::from_rgb(31, 24, 12),
            muted: Color32::from_rgb(72, 55, 24),
            alert: Color32::from_rgb(158, 45, 35),
            metal: Color32::from_rgb(99, 90, 69),
        },
    }
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let channel = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
    Color32::from_rgb(
        channel(a.r(), b.r()),
        channel(a.g(), b.g()),
        channel(a.b(), b.b()),
    )
}

fn translucent(color: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
}

fn vertical_gradient(painter: &Painter, rect: Rect, top: Color32, bottom: Color32) {
    const STRIPS: usize = 48;
    for index in 0..STRIPS {
        let t0 = index as f32 / STRIPS as f32;
        let t1 = (index + 1) as f32 / STRIPS as f32;
        let strip = Rect::from_min_max(
            Pos2::new(rect.left(), rect.top() + rect.height() * t0),
            Pos2::new(rect.right(), rect.top() + rect.height() * t1 + 0.5),
        );
        painter.rect_filled(strip, 0.0, mix(top, bottom, t0));
    }
}

fn db(level: f32, max_db: f32) -> f32 {
    if !level.is_finite() || level <= 0.0001 {
        -20.0
    } else {
        (20.0 * level.log10()).clamp(-20.0, max_db)
    }
}

fn angle(db: f32, max_db: f32) -> f32 {
    (220.0 + ((db + 20.0) / (max_db + 20.0)).clamp(0.0, 1.0) * 100.0).to_radians()
}

fn point(center: Pos2, radius: f32, angle: f32, scale: f32) -> Pos2 {
    center + Vec2::new(angle.cos() * radius * scale, angle.sin() * radius * scale)
}

fn arc(
    painter: &Painter,
    center: Pos2,
    radius: f32,
    from: f32,
    to: f32,
    max_db: f32,
    stroke: Stroke,
) {
    let segments = 64;
    for index in 0..segments {
        let a = from + (to - from) * index as f32 / segments as f32;
        let b = from + (to - from) * (index + 1) as f32 / segments as f32;
        painter.line_segment(
            [
                point(center, radius, angle(a, max_db), 1.0),
                point(center, radius, angle(b, max_db), 1.0),
            ],
            stroke,
        );
    }
}

fn text(
    painter: &Painter,
    at: Pos2,
    align: Align2,
    text: impl Into<String>,
    size: f32,
    color: Color32,
) {
    painter.text(
        at,
        align,
        text.into(),
        FontId::proportional(size.max(7.0)),
        color,
    );
}

fn frame(ui: &mut Ui, rect: Rect, face: MechanicalFace, style: Style) -> Rect {
    let painter = ui.painter();
    let outer = rect.shrink(2.0);
    match face {
        MechanicalFace::Warm => {
            painter.rect_filled(outer, 8.0, style.ink);
            painter.rect_filled(outer.shrink(4.0), 5.0, style.metal);
            painter.rect_filled(outer.shrink(8.0), 3.0, style.ink);
        }
        MechanicalFace::Precision => {
            painter.rect_filled(outer, 7.0, style.ink);
            painter.rect_filled(outer.shrink(3.0), 5.0, style.metal);
            painter.rect_filled(outer.shrink(6.0), 3.0, style.ink);
        }
        MechanicalFace::Amber => {
            painter.rect_filled(outer, 4.0, Color32::from_rgb(19, 16, 11));
            painter.rect_stroke(
                outer,
                4.0,
                Stroke::new(2.0_f32, style.metal),
                StrokeKind::Inside,
            );
            painter.rect_filled(outer.shrink(5.0), 2.0, style.ink);
        }
    }
    let inner = outer.shrink(if face == MechanicalFace::Warm {
        13.0
    } else {
        10.0
    });
    let painter = ui.painter_at(inner);
    vertical_gradient(&painter, inner, style.top, style.bottom);
    if face == MechanicalFace::Amber {
        let glow = Color32::from_rgb(238, 205, 120);
        let glow_center = Pos2::new(inner.center().x, inner.bottom() + inner.height() * 0.08);
        for index in (1..=64).rev() {
            let radius = inner.height() * 1.15 * index as f32 / 64.0;
            painter.circle_filled(glow_center, radius, translucent(glow, 6));
        }
    }
    painter.rect_stroke(
        inner,
        1.0,
        Stroke::new(1.0_f32, style.muted),
        StrokeKind::Inside,
    );
    inner
}

pub fn paint(ui: &mut Ui, rect: Rect, label: &str, channel: Channel, face: MechanicalFace) {
    let style = style(face);
    let inner = frame(ui, rect, face, style);
    if inner.width() < 80.0 || inner.height() < 60.0 {
        return;
    }
    let painter = ui.painter_at(inner);
    let unit = (inner.width() / 520.0).min(inner.height() / 320.0).max(0.3);
    let center = Pos2::new(inner.center().x, inner.bottom() - 8.0 * unit);
    let radius = (inner.width() * 0.38).min(inner.height() * 0.69);
    let max_db = face.max_db();
    let tick_values: &[f32] = if face == MechanicalFace::Precision {
        &[
            -20.0, -10.0, -7.0, -5.0, -3.0, -2.0, -1.0, 0.0, 1.0, 2.0, 3.0,
        ]
    } else {
        &[-20.0, -10.0, -7.0, -5.0, -3.0, -1.0, 0.0, 3.0, 5.0]
    };
    let dark_width = if face == MechanicalFace::Precision {
        1.4 * unit
    } else {
        radius * 0.045
    };
    let alert_width = if face == MechanicalFace::Precision {
        radius * 0.07
    } else {
        dark_width
    };
    arc(
        &painter,
        center,
        radius,
        -20.0,
        0.0,
        max_db,
        Stroke::new(dark_width, style.ink),
    );
    arc(
        &painter,
        center,
        radius,
        0.0,
        max_db,
        max_db,
        Stroke::new(alert_width, style.alert),
    );

    for &value in tick_values {
        let theta = angle(value, max_db);
        let major =
            value == -20.0 || value == -10.0 || value == -5.0 || value == 0.0 || value == max_db;
        let from = if face == MechanicalFace::Precision || major {
            0.87
        } else {
            0.91
        };
        painter.line_segment(
            [
                point(center, radius, theta, from),
                point(center, radius, theta, 1.07),
            ],
            Stroke::new(
                if major { 1.8 * unit } else { 1.2 * unit },
                if value > 0.0 { style.alert } else { style.ink },
            ),
        );
        let label = if value == -20.0 {
            "-20".to_string()
        } else if value > 0.0 {
            format!("+{}", value as i32)
        } else {
            format!("{}", value as i32)
        };
        text(
            &painter,
            point(center, radius, theta, 1.23),
            Align2::CENTER_CENTER,
            label,
            if face == MechanicalFace::Precision {
                12.0 * unit
            } else {
                14.0 * unit
            },
            if value > 0.0 { style.alert } else { style.ink },
        );
    }

    if face == MechanicalFace::Precision {
        for percent in [0, 20, 40, 60, 80, 100] {
            let value = -20.0 + percent as f32 * 0.2;
            text(
                &painter,
                point(center, radius, angle(value, max_db), 0.77),
                Align2::CENTER_CENTER,
                percent.to_string(),
                10.0 * unit,
                style.muted,
            );
        }
    } else {
        for (value, percent) in [
            (-10.0, "0"),
            (-7.0, "30"),
            (-5.0, "50"),
            (-3.0, "70"),
            (0.0, "100"),
        ] {
            let theta = angle(value, max_db);
            painter.circle_filled(point(center, radius, theta, 0.82), 2.2 * unit, style.ink);
            text(
                &painter,
                point(center, radius, theta, 0.69),
                Align2::CENTER_CENTER,
                percent,
                13.0 * unit,
                style.ink,
            );
        }
        text(
            &painter,
            point(center, radius, angle(-20.0, max_db), 0.62),
            Align2::CENTER_CENTER,
            "%",
            13.0 * unit,
            style.ink,
        );
        text(
            &painter,
            point(center, radius, angle(-20.0, max_db), 1.12),
            Align2::CENTER_CENTER,
            "−",
            20.0 * unit,
            style.ink,
        );
        text(
            &painter,
            point(center, radius, angle(max_db, max_db), 1.12),
            Align2::CENTER_CENTER,
            "+",
            20.0 * unit,
            style.alert,
        );
        painter.circle_filled(
            point(center, radius, angle(0.0, max_db), 0.65),
            5.0 * unit,
            style.alert,
        );
    }

    text(
        &painter,
        Pos2::new(center.x, center.y - radius * 0.38),
        Align2::CENTER_CENTER,
        "VU",
        42.0 * unit,
        style.ink,
    );

    let needle_angle = 220.0 + channel.frac.clamp(0.0, 1.0) * 100.0;
    let needle_angle = needle_angle.to_radians();
    if face == MechanicalFace::Precision {
        let peak_angle = (220.0 + channel.peak_frac.clamp(0.0, 1.0) * 100.0).to_radians();
        painter.line_segment(
            [
                point(center, radius, peak_angle, -0.02),
                point(center, radius, peak_angle, 0.96),
            ],
            Stroke::new(1.0 * unit, translucent(style.alert, 105)),
        );
    }
    if face != MechanicalFace::Precision {
        painter.line_segment(
            [
                point(center, radius, needle_angle, -0.02) + Vec2::splat(1.2 * unit),
                point(center, radius, needle_angle, 0.96) + Vec2::splat(1.2 * unit),
            ],
            Stroke::new(1.1 * unit, translucent(style.ink, 55)),
        );
    }
    painter.line_segment(
        [
            point(center, radius, needle_angle, -0.02),
            point(center, radius, needle_angle, 0.96),
        ],
        Stroke::new(
            if face == MechanicalFace::Precision {
                1.7 * unit
            } else {
                1.4 * unit
            },
            style.ink,
        ),
    );

    match face {
        MechanicalFace::Precision => {
            painter.circle_filled(center, 27.0 * unit, style.ink);
            painter.circle_filled(center, 19.0 * unit, style.metal);
            painter.circle_filled(center, 13.0 * unit, Color32::from_rgb(55, 58, 53));
            painter.circle_filled(
                Pos2::new(center.x - 4.0 * unit, center.y - 5.0 * unit),
                3.0 * unit,
                Color32::from_rgb(196, 199, 188),
            );
        }
        MechanicalFace::Amber => {
            painter.circle_filled(center, 5.0 * unit, style.ink);
            painter.circle_filled(center, 2.0 * unit, style.metal);
        }
        MechanicalFace::Warm => {}
    }

    text(
        &painter,
        inner.left_top() + Vec2::new(8.0 * unit, 5.0 * unit),
        Align2::LEFT_TOP,
        label,
        14.0 * unit,
        style.ink,
    );
    text(
        &painter,
        inner.right_top() + Vec2::new(-8.0 * unit, 5.0 * unit),
        Align2::RIGHT_TOP,
        format!("{:+.1} dB", db(channel.level, max_db)),
        14.0 * unit,
        style.ink,
    );
    if face == MechanicalFace::Precision {
        let left = inner.left_bottom() + Vec2::new(12.0 * unit, -47.0 * unit);
        let right = inner.right_bottom() + Vec2::new(-12.0 * unit, -47.0 * unit);
        text(
            &painter,
            left,
            Align2::LEFT_TOP,
            "CURRENT",
            10.0 * unit,
            style.muted,
        );
        text(
            &painter,
            left + Vec2::new(0.0, 13.0 * unit),
            Align2::LEFT_TOP,
            format!("{:.1}", db(channel.level, max_db)),
            22.0 * unit,
            style.alert,
        );
        text(
            &painter,
            right,
            Align2::RIGHT_TOP,
            "PEAK",
            10.0 * unit,
            style.muted,
        );
        text(
            &painter,
            right + Vec2::new(0.0, 13.0 * unit),
            Align2::RIGHT_TOP,
            format!("{:.1}", db(channel.peak_level, max_db)),
            22.0 * unit,
            style.alert,
        );
        painter.circle_filled(
            inner.right_top() + Vec2::new(-24.0 * unit, 32.0 * unit),
            4.0 * unit,
            style.alert,
        );
    }
    if face == MechanicalFace::Amber {
        let lamp = Pos2::new(inner.center().x, inner.bottom() + 5.0 * unit);
        let frame_painter = ui.painter();
        frame_painter.circle_filled(lamp, 6.0 * unit, style.ink);
        frame_painter.circle_filled(lamp, 4.0 * unit, Color32::from_rgb(222, 153, 54));
        frame_painter.circle_filled(
            lamp + Vec2::new(-unit, -unit),
            1.5 * unit,
            Color32::from_rgb(255, 230, 160),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mechanical_scales_match_the_reference_ranges() {
        assert_eq!(MechanicalFace::Warm.max_db(), 5.0);
        assert_eq!(MechanicalFace::Amber.max_db(), 5.0);
        assert_eq!(MechanicalFace::Precision.max_db(), 3.0);
        assert_eq!(angle(5.0, 5.0).to_degrees(), 320.0);
        assert_eq!(angle(3.0, 3.0).to_degrees(), 320.0);
        assert_eq!(angle(-20.0, 5.0).to_degrees(), 220.0);
    }

    #[test]
    fn gradient_endpoints_and_non_finite_levels_are_stable() {
        let a = Color32::from_rgb(10, 20, 30);
        let b = Color32::from_rgb(110, 120, 130);
        assert_eq!(mix(a, b, 0.0), a);
        assert_eq!(mix(a, b, 1.0), b);
        assert_eq!(db(f32::NAN, 5.0), -20.0);
        assert_eq!(db(f32::INFINITY, 5.0), -20.0);
    }
}
