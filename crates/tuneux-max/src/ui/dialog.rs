//! # 居中弹窗建造者
//!
//! 不用 `Window::anchor`：anchor 每帧把窗口钉回锚点，拖动会被逐帧抵消
//! （表现「弹窗拖不动」）。改用 `default_pos`——仅无记忆状态时生效，
//! 首帧居中，之后位置进 egui 记忆、可拖动。

use eframe::egui;

/// 居中弹窗建造者。
pub struct Dialog {
    title: String,
    collapsible: bool,
    min_width: Option<f32>,
    max_height: Option<f32>,
    default_width: Option<f32>,
    recenter: bool,
}

/// 新建居中弹窗。
pub fn dialog(title: impl Into<String>) -> Dialog {
    Dialog {
        title: title.into(),
        collapsible: true,
        min_width: None,
        max_height: None,
        default_width: None,
        recenter: false,
    }
}

impl Dialog {
    /// 是否可折叠（默认 true；信息弹窗通常关闭）。
    pub fn collapsible(mut self, value: bool) -> Self {
        self.collapsible = value;
        self
    }

    /// 最小宽度（窄文案不被压缩换行）。
    pub fn min_width(mut self, width: f32) -> Self {
        self.min_width = Some(width);
        self
    }

    /// 最大高度（超出滚动；后续弹窗使用）。
    #[allow(dead_code)]
    pub fn max_height(mut self, height: f32) -> Self {
        self.max_height = Some(height);
        self
    }

    /// 默认宽度。
    pub fn default_width(mut self, width: f32) -> Self {
        self.default_width = Some(width);
        self
    }

    /// 本次打开时重新居中；打开后仍可拖动，不影响下次打开。
    pub fn recenter(mut self, value: bool) -> Self {
        self.recenter = value;
        self
    }

    /// 显示弹窗，返回内容闭包的结果（窗口被关闭时 None）。
    pub fn show<R>(
        self,
        ctx: &egui::Context,
        add_contents: impl FnOnce(&mut egui::Ui) -> R,
    ) -> Option<R> {
        let center = ctx.input(|input| input.screen_rect().center());
        let palette = crate::theme::Palette::current(ctx);
        let custom_colors = palette.dialog_bg != palette.bg || palette.dialog_fg != palette.fg;
        let title = egui::RichText::new(self.title);
        let title = if custom_colors {
            title.color(palette.dialog_fg)
        } else {
            title
        };
        // default_pos 只影响无记忆状态的首帧；recenter 用中心锚点强制
        // 本次打开居中，后续帧仍允许拖动，不把左上角误放在中心。
        let mut window = egui::Window::new(title).pivot(egui::Align2::CENTER_CENTER);
        if self.recenter {
            window = window.anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO);
        } else {
            window = window.default_pos(center);
        }
        let mut window = window.collapsible(self.collapsible);
        if let Some(width) = self.min_width {
            window = window.min_width(width);
        }
        if let Some(height) = self.max_height {
            window = window.max_height(height);
        }
        if let Some(width) = self.default_width {
            window = window.default_width(width);
        }
        if custom_colors {
            window = window.frame(
                egui::Frame::window(&ctx.style())
                    .fill(palette.dialog_bg)
                    .stroke(egui::Stroke::new(1.0_f32, palette.border)),
            );
        }
        window
            .show(ctx, |ui| {
                if custom_colors {
                    let visuals = &mut ui.style_mut().visuals;
                    visuals.panel_fill = palette.dialog_bg;
                    visuals.window_fill = palette.dialog_bg;
                    visuals.extreme_bg_color = palette.dialog_bg;
                    visuals.override_text_color = Some(palette.dialog_fg);
                    visuals.selection.bg_fill = palette.border;
                    visuals.selection.stroke = egui::Stroke::new(1.0_f32, palette.dialog_fg);
                    for widget in [
                        &mut visuals.widgets.noninteractive,
                        &mut visuals.widgets.inactive,
                        &mut visuals.widgets.hovered,
                        &mut visuals.widgets.active,
                        &mut visuals.widgets.open,
                    ] {
                        widget.bg_fill = palette.dialog_bg;
                        widget.weak_bg_fill = palette.dialog_bg;
                        widget.fg_stroke = egui::Stroke::new(1.0_f32, palette.dialog_fg);
                        widget.bg_stroke = egui::Stroke::new(1.0_f32, palette.border);
                    }
                }
                add_contents(ui)
            })
            .and_then(|response| response.inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builder_chains() {
        let dialog = dialog("测试")
            .collapsible(false)
            .min_width(320.0)
            .max_height(480.0)
            .default_width(400.0)
            .recenter(true);
        assert_eq!(dialog.title, "测试");
        assert!(!dialog.collapsible);
        assert_eq!(dialog.min_width, Some(320.0));
        assert_eq!(dialog.max_height, Some(480.0));
        assert_eq!(dialog.default_width, Some(400.0));
        assert!(dialog.recenter);
    }

    #[test]
    fn recentered_dialog_has_screen_centered_rect() {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            ..Default::default()
        };
        for _ in 0..3 {
            // 离屏逐帧驱动：只关心弹窗矩形，不消费本帧的绘制输出与平台事件。
            let _ = ctx.run(input.clone(), |ctx| {
                let _ = dialog("关于")
                    .default_width(560.0)
                    .recenter(true)
                    .show(ctx, |_| {});
            });
        }
        let rect = ctx
            .memory(|mem| mem.area_rect(egui::Id::new("关于")))
            .expect("关于弹窗矩形");
        assert!((rect.center().x - 600.0).abs() < 1.0, "rect={rect:?}");
        assert!((rect.center().y - 400.0).abs() < 1.0, "rect={rect:?}");
    }
}
