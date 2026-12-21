//! # 主题：终端原生 + 皮肤插件
//!
//! 默认是「终端原生」：固定黑底白字、选中反白；警告与错误保留语义色。
//! 皮肤插件（WASM，theme 能力）注册的调色板文本可切换为显式配色；
//! 两者共用同一套取色令牌 [`Palette`]。
//!
//! 参考共享 UI 骨架的做法：主题**双槽位**写入（Dark/Light 各一套）。

use std::sync::Mutex;

use eframe::egui::{self, Color32, Stroke, Theme, ThemePreference, Visuals};
use tuneux_mediax::BarStyle;

/// 当前生效的皮肤（全局，供渲染层取色；`None` = 终端原生）。
static SKIN: Mutex<Option<Skin>> = Mutex::new(None);

/// 一套皮肤配色（插件文本解析结果；缺省字段沿用默认）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skin {
    /// 显示名（`name=` 键；缺省用插件文件名兜底）。
    pub name: String,
    /// 面板底色。
    pub bg: Option<Color32>,
    /// 正文色。
    pub fg: Option<Color32>,
    /// 边框色。
    pub border: Option<Color32>,
    /// 菜单/浮层底色。
    pub menu_bg: Option<Color32>,
    /// 菜单文字。
    pub menu_fg: Option<Color32>,
    /// 普通弹窗底色；缺省跟随主面板。
    pub dialog_bg: Option<Color32>,
    /// 普通弹窗文字；缺省跟随主前景。
    pub dialog_fg: Option<Color32>,
    /// 快捷键键名色。
    pub key: Option<Color32>,
    /// 直通技术参数色。
    pub passthrough: Option<Color32>,
    /// 次要文字 / 降级参数色。
    pub dim: Option<Color32>,
    /// 频谱柱体色。
    pub bar: Option<Color32>,
    /// 频谱峰值帽色。
    pub peak: Option<Color32>,
    /// 电平低档色。
    pub level_low: Option<Color32>,
    /// 电平中档色。
    pub level_mid: Option<Color32>,
    /// 电平高档色。
    pub level_high: Option<Color32>,
    /// 频段低频桶色。
    pub band_low: Option<Color32>,
    /// 频段中频桶色。
    pub band_mid: Option<Color32>,
    /// 频段高频桶色。
    pub band_high: Option<Color32>,
    /// 频谱基线 / 空位弱色。
    pub grid: Option<Color32>,
    /// 频谱柱字符风格（皮肤键 `bar_style`，非法回落 Matrix）。
    pub bar_style: BarStyle,
    /// 频谱实心色块模式（皮肤键 `block_spectrum`，单色皮肤启用）。
    pub block_spectrum: bool,
    /// 单色封面（皮肤键 `monochrome`）。
    pub monochrome: bool,
    /// 反射屏封面（皮肤键 `dim_screen`）。
    pub dim_screen: bool,
    /// 播放态语义色（暂不接皮肤键；默认绿色，灰白/暗彩使用各自主前景）。
    pub playing: Option<Color32>,
}

/// 内置藏青的显示名，与 fx 配置口径一致。
pub const NAVY_NAME: &str = "藏青";

pub const STN_INK: Color32 = Color32::from_rgb(0x1a, 0x23, 0x18);
pub const STN_DARK: Color32 = Color32::from_rgb(0x4a, 0x5d, 0x43);
pub const STN_LIGHT: Color32 = Color32::from_rgb(0x7d, 0x90, 0x70);
pub const STN_BACKGROUND: Color32 = Color32::from_rgb(0xa8, 0xb8, 0x90);

pub fn is_stn_graywhite(skin: &Skin) -> bool {
    skin.name == "灰白"
}

/// 灰白与暗彩共用点阵 STN 渲染；封面量化和宿主配色仍分别处理。
pub fn uses_stn_rendering(skin: &Skin) -> bool {
    matches!(skin.name.as_str(), "灰白" | "暗彩")
}

/// max 灰白视觉试验的宿主覆盖；不修改签名皮肤资产。
pub fn configure_stn_graywhite(skin: &mut Skin) {
    skin.bg = Some(STN_BACKGROUND);
    skin.fg = Some(STN_INK);
    skin.border = Some(STN_DARK);
    skin.menu_bg = Some(STN_BACKGROUND);
    skin.menu_fg = Some(STN_INK);
    skin.key = Some(STN_DARK);
    skin.passthrough = Some(STN_INK);
    skin.dim = Some(STN_DARK);
    skin.bar = Some(STN_DARK);
    skin.peak = Some(STN_INK);
    skin.level_low = Some(STN_INK);
    skin.level_mid = Some(STN_INK);
    skin.level_high = Some(STN_INK);
    skin.band_low = Some(STN_INK);
    skin.band_mid = Some(STN_INK);
    skin.band_high = Some(STN_INK);
    skin.grid = Some(STN_LIGHT);
    skin.playing = Some(STN_INK);
}

impl Skin {
    pub(crate) fn named(name: &str) -> Self {
        Self {
            name: name.to_string(),
            bg: None,
            fg: None,
            border: None,
            menu_bg: None,
            menu_fg: None,
            dialog_bg: None,
            dialog_fg: None,
            key: None,
            passthrough: None,
            dim: None,
            bar: None,
            peak: None,
            level_low: None,
            level_mid: None,
            level_high: None,
            band_low: None,
            band_mid: None,
            band_high: None,
            grid: None,
            bar_style: BarStyle::default(),
            block_spectrum: false,
            monochrome: false,
            dim_screen: false,
            playing: None,
        }
    }

    /// 内置藏青：与 fx 的无插件回退配色一致。
    pub fn navy() -> Self {
        Self {
            name: NAVY_NAME.to_string(),
            bg: Some(Color32::from_rgb(16, 22, 58)),
            fg: Some(Color32::from_rgb(170, 170, 170)),
            border: Some(Color32::from_rgb(0, 170, 170)),
            menu_bg: Some(Color32::from_rgb(170, 170, 170)),
            menu_fg: Some(Color32::BLACK),
            key: Some(Color32::from_rgb(255, 255, 85)),
            passthrough: Some(Color32::WHITE),
            dim: Some(Color32::from_rgb(85, 85, 85)),
            ..Self::named(NAVY_NAME)
        }
    }

    /// 解析皮肤插件注册的调色板文本（`key=value` 行）。
    ///
    /// 未知键忽略；`bar_style` 经风格名解析（非法回落 Matrix）、
    /// `block_spectrum` 按布尔解析；一个可识别键都没有时返回 `None`。
    pub fn parse(text: &str, fallback_name: &str) -> Option<Self> {
        let mut skin = Self::named(fallback_name);
        let mut any = false;
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            let value = value.trim();
            let parsed = parse_color(value);
            match key {
                "name" => {
                    if !value.is_empty() {
                        skin.name = value.to_string();
                        any = true;
                    }
                }
                "bg" => {
                    skin.bg = parsed;
                    any = true;
                }
                "fg" => {
                    skin.fg = parsed;
                    any = true;
                }
                "border" => {
                    skin.border = parsed;
                    any = true;
                }
                "menu_bg" => {
                    skin.menu_bg = parsed;
                    any = true;
                }
                "menu_fg" => {
                    skin.menu_fg = parsed;
                    any = true;
                }
                "dialog_bg" => {
                    skin.dialog_bg = parsed;
                    any = true;
                }
                "dialog_fg" => {
                    skin.dialog_fg = parsed;
                    any = true;
                }
                "fkey_num" => {
                    skin.key = parsed;
                    any = true;
                }
                "passthrough" => {
                    skin.passthrough = parsed;
                    any = true;
                }
                "resample" => {
                    skin.dim = parsed;
                    any = true;
                }
                "bar_fg" => {
                    skin.bar = parsed;
                    any = true;
                }
                "peak_fg" => {
                    skin.peak = parsed;
                    any = true;
                }
                "grid_fg" => {
                    skin.grid = parsed;
                    any = true;
                }
                "bar_style" => {
                    skin.bar_style = BarStyle::from_name(value).unwrap_or_default();
                    any = true;
                }
                "block_spectrum" => {
                    skin.block_spectrum = parse_bool(value);
                    any = true;
                }
                "monochrome" => {
                    skin.monochrome = parse_bool(value);
                    any = true;
                }
                "dim_screen" => {
                    skin.dim_screen = parse_bool(value);
                    any = true;
                }
                "level_low" => {
                    skin.level_low = parsed;
                    any = true;
                }
                "level_mid" => {
                    skin.level_mid = parsed;
                    any = true;
                }
                "level_high" => {
                    skin.level_high = parsed;
                    any = true;
                }
                "band_low" => {
                    skin.band_low = parsed;
                    any = true;
                }
                "band_mid" => {
                    skin.band_mid = parsed;
                    any = true;
                }
                "band_high" => {
                    skin.band_high = parsed;
                    any = true;
                }
                _ => {}
            }
        }
        any.then_some(skin)
    }

    /// 由皮肤推导取色令牌（显式缺省基底，供纯函数测试与封面映射使用）。
    pub fn palette(&self) -> Palette {
        self.palette_with_colors(
            self.bg.unwrap_or(Color32::BLACK),
            self.fg.unwrap_or(Color32::WHITE),
        )
    }

    /// 以当前视觉系统补齐 `none` 字段，保留皮肤其余配置。
    pub fn palette_with_base(&self, base: &Visuals) -> Palette {
        self.palette_with_colors(
            self.bg.unwrap_or(base.panel_fill),
            self.fg
                .unwrap_or(base.widgets.noninteractive.fg_stroke.color),
        )
    }

    fn palette_with_colors(&self, bg: Color32, fg: Color32) -> Palette {
        let dim = self.dim.unwrap_or(Color32::DARK_GRAY);
        let bar = self.bar.unwrap_or(Color32::LIGHT_GREEN);
        Palette {
            bg,
            fg,
            dim,
            border: self.border.unwrap_or(fg),
            menu_bg: self.menu_bg.unwrap_or(bg),
            menu_fg: self.menu_fg.unwrap_or(fg),
            dialog_bg: self.dialog_bg.unwrap_or(bg),
            dialog_fg: self.dialog_fg.unwrap_or(fg),
            key: self.key.unwrap_or(dim),
            passthrough: self.passthrough.unwrap_or(Color32::WHITE),
            playing: self.playing.unwrap_or(Color32::GREEN),
            bar,
            peak: self.peak.unwrap_or(Color32::WHITE),
            level_low: self.level_low.unwrap_or(Color32::GREEN),
            level_mid: self.level_mid.unwrap_or(Color32::YELLOW),
            level_high: self.level_high.unwrap_or(Color32::RED),
            band_low: self.band_low.unwrap_or(bar),
            band_mid: self.band_mid.unwrap_or(bar),
            band_high: self.band_high.unwrap_or(bar),
            grid: self.grid.unwrap_or(Color32::DARK_GRAY),
            bar_style: self.bar_style,
            block_spectrum: self.block_spectrum,
            sel_bg: fg,
            sel_fg: bg,
        }
    }
}

/// 当前主题的取色令牌。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    /// 面板底色。
    pub bg: Color32,
    /// 正文/边框主色。
    pub fg: Color32,
    /// 次要文字 / 重采样参数色。
    pub dim: Color32,
    /// 面板边框色。
    pub border: Color32,
    /// 菜单栏底色。
    pub menu_bg: Color32,
    /// 菜单栏文字色。
    pub menu_fg: Color32,
    /// 普通弹窗底色。
    pub dialog_bg: Color32,
    /// 普通弹窗文字色。
    pub dialog_fg: Color32,
    /// 功能键号色。
    pub key: Color32,
    /// 直通技术参数色。
    pub passthrough: Color32,
    /// 播放态语义色（`播` 绿 / `停` 灰的跨产品口径；暂不接皮肤键）。
    pub playing: Color32,
    /// 频谱柱体色。
    pub bar: Color32,
    /// 频谱峰值帽色。
    pub peak: Color32,
    /// 电平低档色。
    pub level_low: Color32,
    /// 电平中档色。
    pub level_mid: Color32,
    /// 电平高档色。
    pub level_high: Color32,
    /// 频段低频桶色。
    pub band_low: Color32,
    /// 频段中频桶色。
    pub band_mid: Color32,
    /// 频段高频桶色。
    pub band_high: Color32,
    /// 频谱基线 / 空位弱色。
    pub grid: Color32,
    /// 频谱柱字符风格。
    pub bar_style: BarStyle,
    /// 频谱实心色块模式。
    pub block_spectrum: bool,
    /// 选中行底色（反白：等于主色）。
    pub sel_bg: Color32,
    /// 选中行文字色（反白：等于底色）。
    pub sel_fg: Color32,
}

impl Palette {
    /// 从一组 `Visuals` 推导令牌（终端原生主题）。
    pub fn from_visuals(visuals: &Visuals) -> Self {
        let fg = visuals.widgets.noninteractive.fg_stroke.color;
        let dim = fg.gamma_multiply(0.6_f32);
        Self {
            bg: visuals.panel_fill,
            fg,
            dim,
            border: fg,
            menu_bg: visuals.panel_fill,
            menu_fg: fg,
            dialog_bg: visuals.panel_fill,
            dialog_fg: fg,
            key: dim,
            passthrough: Color32::WHITE,
            playing: Color32::GREEN,
            bar: dim,
            peak: fg,
            level_low: fg,
            level_mid: fg,
            level_high: fg,
            band_low: fg,
            band_mid: fg,
            band_high: fg,
            grid: dim,
            bar_style: BarStyle::default(),
            block_spectrum: false,
            sel_bg: fg,
            sel_fg: visuals.panel_fill,
        }
    }

    /// 当前上下文的取色令牌（皮肤优先，其次终端原生）。
    pub fn current(ctx: &egui::Context) -> Self {
        match active_skin() {
            Some(skin) => skin.palette_with_base(&ctx.style().visuals),
            None => Self::from_visuals(&ctx.style().visuals),
        }
    }
}

/// 当前生效皮肤（克隆快照）。
pub fn active_skin() -> Option<Skin> {
    SKIN.lock().ok().and_then(|guard| guard.clone())
}

/// 构造指定深浅档位的系统基底（供 `bg=none` 皮肤跟随系统）。
pub fn terminal_visuals(mode: Theme) -> Visuals {
    let mut visuals = match mode {
        Theme::Dark => Visuals::dark(),
        Theme::Light => Visuals::light(),
    };
    let text = visuals.widgets.noninteractive.fg_stroke.color;
    // 选中反白：底色取前景色、描边取面板底色（与终端反白同义）。
    visuals.selection.bg_fill = text;
    visuals.selection.stroke = Stroke::new(1.0_f32, visuals.panel_fill);
    visuals
}

fn terminal_native_visuals() -> Visuals {
    let mut visuals = Visuals::dark();
    let bg = Color32::BLACK;
    let fg = Color32::WHITE;
    visuals.panel_fill = bg;
    visuals.window_fill = bg;
    visuals.extreme_bg_color = bg;
    visuals.faint_bg_color = bg;
    visuals.code_bg_color = bg;
    for widget in [
        &mut visuals.widgets.noninteractive,
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        widget.fg_stroke = Stroke::new(1.0_f32, fg);
        widget.bg_fill = bg;
        widget.weak_bg_fill = bg;
    }
    visuals.selection.bg_fill = fg;
    visuals.selection.stroke = Stroke::new(1.0_f32, bg);
    visuals.hyperlink_color = fg;
    visuals
}

fn apply_typography_to_style(style: &mut egui::Style, stn: bool) {
    let defaults = egui::Style::default();
    for (name, font) in &mut style.text_styles {
        if let Some(default) = defaults.text_styles.get(name) {
            font.size = default.size + if stn { 2.0 } else { 0.0 };
        }
    }
}

fn apply_typography(ctx: &egui::Context, stn: bool) {
    let mut style = ctx.style().as_ref().clone();
    apply_typography_to_style(&mut style, stn);
    ctx.set_style(style);
}

/// 应用终端原生主题：固定黑底白字，选中反白，不跟随系统浅色。
pub fn apply(ctx: &egui::Context) {
    if let Ok(mut guard) = SKIN.lock() {
        *guard = None;
    }
    let visuals = terminal_native_visuals();
    ctx.set_visuals_of(Theme::Dark, visuals.clone());
    ctx.set_visuals_of(Theme::Light, visuals);
    ctx.set_theme(ThemePreference::Dark);
    apply_typography(ctx, false);
}

/// 应用皮肤：显式底色固定配色；`bg=none` 跟随系统深浅色并保留其余皮肤配置。
pub fn apply_skin(ctx: &egui::Context, skin: &Skin) {
    let stn = uses_stn_rendering(skin);
    if let Ok(mut guard) = SKIN.lock() {
        *guard = Some(skin.clone());
    }
    if skin.bg.is_some() {
        let visuals = skin_visuals(skin);
        ctx.set_visuals_of(Theme::Dark, visuals.clone());
        ctx.set_visuals_of(Theme::Light, visuals);
        ctx.set_theme(ThemePreference::Dark);
    } else {
        let dark = skin_visuals_with_base(skin, terminal_visuals(Theme::Dark));
        let light = skin_visuals_with_base(skin, terminal_visuals(Theme::Light));
        ctx.set_visuals_of(Theme::Dark, dark);
        ctx.set_visuals_of(Theme::Light, light);
        ctx.set_theme(ThemePreference::System);
    }
    apply_typography(ctx, stn);
}

/// 由皮肤构造 `Visuals`（显式底色使用对应深 / 浅基底）。
pub fn skin_visuals(skin: &Skin) -> Visuals {
    let bg = skin.bg.unwrap_or(Color32::BLACK);
    let base = if luminance(bg) > 0.5 {
        Visuals::light()
    } else {
        Visuals::dark()
    };
    skin_visuals_with_base(skin, base)
}

/// 在指定基底上叠加皮肤；`none` 字段继承基底，不丢弃其它皮肤键。
pub fn skin_visuals_with_base(skin: &Skin, base: Visuals) -> Visuals {
    let palette = skin.palette_with_base(&base);
    let light = luminance(palette.bg) > 0.5;
    let mut visuals = base;
    visuals.panel_fill = palette.bg;
    visuals.window_fill = palette.bg;
    visuals.extreme_bg_color = shade(palette.bg, if light { -18 } else { 18 });
    visuals.faint_bg_color = palette.dim.gamma_multiply(0.12_f32);
    visuals.override_text_color = Some(palette.fg);
    visuals.widgets.noninteractive.bg_fill = palette.bg;
    visuals.widgets.noninteractive.fg_stroke.color = palette.fg;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, palette.border);
    visuals.widgets.inactive.bg_fill = palette.bg;
    visuals.widgets.inactive.fg_stroke.color = palette.fg;
    visuals.widgets.hovered.fg_stroke.color = palette.fg;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, palette.border);
    visuals.widgets.active.fg_stroke.color = palette.fg;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, palette.border);
    visuals.selection.bg_fill = palette.fg;
    visuals.selection.stroke = Stroke::new(1.0_f32, palette.bg);
    visuals.hyperlink_color = palette.bar;
    visuals
}

/// 同时配置菜单栏与下拉层；未定制菜单的皮肤保留原选中反白。
pub fn apply_menu_style(style: &mut egui::Style, palette: Palette) {
    let custom_colors = palette.menu_bg != palette.bg || palette.menu_fg != palette.fg;
    let visuals = &mut style.visuals;
    visuals.window_fill = palette.menu_bg;
    visuals.override_text_color = Some(palette.menu_fg);
    if !custom_colors {
        return;
    }
    visuals.panel_fill = palette.menu_bg;
    visuals.selection.bg_fill = palette.dialog_bg;
    visuals.selection.stroke = Stroke::new(1.0_f32, palette.dialog_fg);
    for widget in [
        &mut visuals.widgets.noninteractive,
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        widget.bg_fill = palette.menu_bg;
        widget.weak_bg_fill = palette.menu_bg;
        widget.fg_stroke = Stroke::new(1.0_f32, palette.menu_fg);
        widget.bg_stroke = Stroke::new(1.0_f32, palette.border);
    }
}

/// 解析布尔键值（皮肤文本口径：true/1/yes/on 为真，其余为假）。
fn parse_bool(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "true" | "1" | "yes" | "on"
    )
}

/// 解析颜色值：`none` → `None`；`#rrggbb` / 具名色 → RGB；其余 `None`。
fn parse_color(value: &str) -> Option<Color32> {
    let value = value.trim();
    if value.eq_ignore_ascii_case("none") {
        return None;
    }
    if let Some(hex) = value.strip_prefix('#') {
        if hex.len() != 6 || !hex.is_ascii() {
            return None;
        }
        let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
        let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
        let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
        return Some(Color32::from_rgb(r, g, b));
    }
    let rgb = match value {
        "white" => (255, 255, 255),
        "black" => (0, 0, 0),
        "gray" | "grey" => (170, 170, 170),
        "darkgray" | "dark_gray" => (85, 85, 85),
        "red" => (170, 0, 0),
        "green" => (0, 170, 0),
        "blue" => (0, 0, 170),
        "yellow" => (255, 255, 85),
        "cyan" => (0, 170, 170),
        "magenta" => (170, 0, 170),
        _ => return None,
    };
    Some(Color32::from_rgb(rgb.0, rgb.1, rgb.2))
}

/// 颜色亮度（0.0–1.0，用于判定深/浅底）。
fn luminance(color: Color32) -> f32 {
    (0.299 * color.r() as f32 + 0.587 * color.g() as f32 + 0.114 * color.b() as f32) / 255.0
}

/// 明暗微调（用于输入框等最深层底色）。
fn shade(color: Color32, delta: i32) -> Color32 {
    let adjust = |value: u8| (value as i32 + delta).clamp(0, 255) as u8;
    Color32::from_rgb(adjust(color.r()), adjust(color.g()), adjust(color.b()))
}

/// 按 fx 同一公式映射封面像素：单色明暗或反射屏低饱和映射，保留原 alpha。
#[cfg(test)]
pub fn cover_pixel(skin: &Skin, r: u8, g: u8, b: u8, a: u8) -> Color32 {
    cover_pixel_at(skin, [r, g, b, a], 0, 0, 1, 1)
}

/// 带坐标的封面映射；灰白试验额外使用四级 STN 量化、抖动、网格与暗角。
pub fn cover_pixel_at(
    skin: &Skin,
    pixel: [u8; 4],
    x: usize,
    y: usize,
    width: usize,
    height: usize,
) -> Color32 {
    let [r, g, b, a] = pixel;
    if is_stn_graywhite(skin) {
        return stn_cover_pixel(pixel, x, y, width, height);
    }
    let palette = skin.palette();
    let luminance = (0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32) / 255.0;
    let (red, green, blue) = if skin.monochrome {
        if a <= 128 {
            (palette.bg.r(), palette.bg.g(), palette.bg.b())
        } else {
            let (dr, dg, db) = (palette.fg.r(), palette.fg.g(), palette.fg.b());
            let (lr, lg, lb) = (palette.bg.r(), palette.bg.g(), palette.bg.b());
            (
                (dr as f32 + (lr as f32 - dr as f32) * luminance).round() as u8,
                (dg as f32 + (lg as f32 - dg as f32) * luminance).round() as u8,
                (db as f32 + (lb as f32 - db as f32) * luminance).round() as u8,
            )
        }
    } else if a <= 128 {
        if skin.dim_screen {
            (palette.bg.r(), palette.bg.g(), palette.bg.b())
        } else {
            (0, 0, 0)
        }
    } else if skin.dim_screen {
        let shade = 0.22 + 0.68 * luminance;
        let lifted = |value: u8, dark: u8, light: u8| {
            (dark as f32
                + f32::from(light - dark) * shade
                + (value as f32 / 255.0 - luminance) * 0.5)
                .round()
                .clamp(0.0, 255.0) as u8
        };
        (lifted(r, 45, 202), lifted(g, 45, 202), lifted(b, 43, 190))
    } else {
        (r, g, b)
    };
    Color32::from_rgba_unmultiplied(red, green, blue, a)
}

fn stn_cover_pixel(pixel: [u8; 4], x: usize, y: usize, width: usize, height: usize) -> Color32 {
    const BAYER_4: [u8; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
    const LEVELS: [Color32; 4] = [STN_INK, STN_DARK, STN_LIGHT, STN_BACKGROUND];
    let [r, g, b, a] = pixel;
    if a <= 128 {
        return Color32::from_rgba_unmultiplied(
            STN_BACKGROUND.r(),
            STN_BACKGROUND.g(),
            STN_BACKGROUND.b(),
            a,
        );
    }
    let mut luminance = (0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32) / 255.0;
    let nx = (x as f32 + 0.5) / width.max(1) as f32 * 2.0 - 1.0;
    let ny = (y as f32 + 0.5) / height.max(1) as f32 * 2.0 - 1.0;
    let edge = (nx * nx + ny * ny).sqrt().clamp(0.0, 1.0);
    luminance *= 1.0 - 0.12 * edge * edge;
    if x.is_multiple_of(3) || y.is_multiple_of(3) {
        luminance *= 0.96;
    }
    let threshold = BAYER_4[(y % 4) * 4 + x % 4] as f32 / 16.0;
    let level = (luminance * 3.0 + (threshold - 0.5) * 0.8)
        .round()
        .clamp(0.0, 3.0) as usize;
    let color = LEVELS[level];
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), a)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_is_inverted_in_both_modes() {
        for mode in [Theme::Dark, Theme::Light] {
            let visuals = terminal_visuals(mode);
            let text = visuals.widgets.noninteractive.fg_stroke.color;
            assert_eq!(visuals.selection.bg_fill, text, "选中底应取前景色");
            assert_eq!(
                visuals.selection.stroke.color, visuals.panel_fill,
                "选中描边应取底色"
            );
        }
    }

    #[test]
    fn terminal_native_is_fixed_black_and_white() {
        let visuals = terminal_native_visuals();
        assert_eq!(visuals.panel_fill, Color32::BLACK);
        assert_eq!(visuals.window_fill, Color32::BLACK);
        assert_eq!(
            visuals.widgets.noninteractive.fg_stroke.color,
            Color32::WHITE
        );
        assert_eq!(visuals.selection.bg_fill, Color32::WHITE);
        assert_eq!(visuals.selection.stroke.color, Color32::BLACK);
        let palette = Palette::from_visuals(&visuals);
        assert_eq!(palette.peak, Color32::WHITE);
        assert_eq!(palette.bar, palette.dim);
        assert_ne!(palette.bar, palette.peak);
    }

    #[test]
    fn stn_typography_enlarges_and_resets_standard_sizes() {
        let mut style = egui::Style::default();
        let body = style.text_styles[&egui::TextStyle::Body].size;
        apply_typography_to_style(&mut style, true);
        assert_eq!(style.text_styles[&egui::TextStyle::Body].size, body + 2.0);
        apply_typography_to_style(&mut style, false);
        assert_eq!(style.text_styles[&egui::TextStyle::Body].size, body);
        assert!(uses_stn_rendering(&Skin::named("灰白")));
        assert!(uses_stn_rendering(&Skin::named("暗彩")));
        assert!(!uses_stn_rendering(&Skin::named("深蓝")));
    }

    #[test]
    fn palette_maps_inverted_selection() {
        let visuals = terminal_visuals(Theme::Dark);
        let palette = Palette::from_visuals(&visuals);
        assert_eq!(
            palette.sel_bg,
            visuals.widgets.noninteractive.fg_stroke.color
        );
        assert_eq!(palette.sel_fg, visuals.panel_fill);
        assert_eq!(palette.bg, visuals.panel_fill);
    }

    #[test]
    fn parse_skin_reads_name_and_colors() {
        let skin = Skin::parse(
            "name=磷光绿\nbg=#000000\nfg=#55ff55\nborder=#55ff55\nbar_fg=#55ff55\nlevel_mid=#ffff00\nblock_spectrum=true",
            "fallback",
        )
        .expect("应解析成功");
        assert_eq!(skin.name, "磷光绿");
        assert_eq!(skin.bg, Some(Color32::BLACK));
        assert_eq!(skin.fg, Some(Color32::from_rgb(0x55, 0xff, 0x55)));
        assert_eq!(skin.level_mid, Some(Color32::YELLOW));
        let palette = skin.palette();
        assert_eq!(palette.bg, Color32::BLACK);
        assert_eq!(palette.sel_bg, palette.fg, "皮肤同样选中反白");
        assert_eq!(palette.dialog_bg, palette.bg);
        assert_eq!(palette.dialog_fg, palette.fg);
    }

    #[test]
    fn parse_skin_reads_dialog_colors() {
        let skin = Skin::parse("dialog_bg=#aaaaaa\ndialog_fg=black", "x").expect("应解析成功");
        assert_eq!(skin.dialog_bg, Some(Color32::from_rgb(0xaa, 0xaa, 0xaa)));
        assert_eq!(skin.dialog_fg, Some(Color32::BLACK));
    }

    #[test]
    fn parse_skin_reads_band_colors_and_falls_back_to_bar() {
        let skin = Skin::parse(
            "name=x\nbar_fg=#55ff55\nband_low=#00aa00\nband_high=#ffff55",
            "x",
        )
        .expect("应解析成功");
        let palette = skin.palette();
        assert_eq!(palette.band_low, Color32::from_rgb(0x00, 0xaa, 0x00));
        assert_eq!(palette.band_mid, palette.bar, "缺省桶回落柱体色");
        assert_eq!(palette.band_high, Color32::from_rgb(0xff, 0xff, 0x55));
        // 无 bar_fg 时与 fx 一样回落内置亮绿，再由此决定缺省频段色。
        let bare = Skin::parse("name=x\nfg=#112233", "x").expect("应解析成功");
        let palette = bare.palette();
        assert_eq!(palette.band_low, Color32::LIGHT_GREEN);
        assert_eq!(palette.band_mid, Color32::LIGHT_GREEN);
        assert_eq!(palette.band_high, Color32::LIGHT_GREEN);
    }

    #[test]
    fn parse_skin_rejects_empty_or_unknown() {
        assert!(Skin::parse("", "x").is_none());
        assert!(Skin::parse("# 只有注释\nunknown_key=true", "x").is_none());
    }

    #[test]
    fn parse_skin_reads_bar_style_block_and_grid() {
        let skin = Skin::parse(
            "name=x\nbar_style=blocks\nblock_spectrum=true\ngrid_fg=#808080",
            "x",
        )
        .expect("应解析成功");
        assert_eq!(skin.bar_style, BarStyle::Blocks);
        assert!(skin.block_spectrum);
        let palette = skin.palette();
        assert_eq!(palette.bar_style, BarStyle::Blocks);
        assert!(palette.block_spectrum);
        assert_eq!(palette.grid, Color32::from_rgb(0x80, 0x80, 0x80));
        // 非法风格名回落 Matrix；布尔假值 / 缺省键保持默认。
        let bogus = Skin::parse("name=x\nbar_style=bogus", "x").expect("应解析成功");
        assert_eq!(bogus.bar_style, BarStyle::Matrix);
        let bare = Skin::parse("name=x\nfg=#112233", "x").expect("应解析成功");
        assert!(!bare.block_spectrum);
        assert_eq!(
            bare.palette().grid,
            bare.palette().dim,
            "grid 缺省回落次要色"
        );
        assert!(
            Skin::parse("name=x\nblock_spectrum=yes", "x")
                .expect("应解析成功")
                .block_spectrum
        );
    }

    #[test]
    fn non_ascii_color_is_ignored_without_panic() {
        let skin = Skin::parse("name=x\nbg=#😀é", "x").expect("非法颜色应被忽略");
        assert_eq!(skin.bg, None);
    }

    #[test]
    fn skin_visuals_use_explicit_colors() {
        let skin = Skin {
            name: "test".to_string(),
            bg: Some(Color32::from_rgb(10, 20, 30)),
            fg: Some(Color32::from_rgb(200, 210, 220)),
            border: Some(Color32::from_rgb(100, 110, 120)),
            ..Skin::parse("name=x", "x").unwrap()
        };
        let visuals = skin_visuals(&skin);
        assert_eq!(visuals.panel_fill, Color32::from_rgb(10, 20, 30));
        assert_eq!(
            visuals.override_text_color,
            Some(Color32::from_rgb(200, 210, 220))
        );
        assert_eq!(visuals.selection.bg_fill, Color32::from_rgb(200, 210, 220));
    }

    #[test]
    fn none_colors_preserve_other_skin_keys_and_named_colors() {
        let skin = Skin::parse(
            "name=经典青\nbg=none\nfg=none\nborder=cyan\nbar_fg=#55ff55\nmonochrome=TRUE",
            "x",
        )
        .expect("应解析成功");
        assert_eq!(skin.border, Some(Color32::from_rgb(0, 170, 170)));
        assert!(skin.monochrome);
        let base = terminal_visuals(Theme::Light);
        let palette = skin.palette_with_base(&base);
        assert_eq!(palette.bg, base.panel_fill);
        assert_eq!(palette.fg, base.widgets.noninteractive.fg_stroke.color);
        assert_eq!(palette.bar, Color32::from_rgb(0x55, 0xff, 0x55));
        let visuals = skin_visuals_with_base(&skin, base);
        assert_eq!(
            visuals.widgets.noninteractive.bg_stroke.color,
            Color32::from_rgb(0, 170, 170)
        );
    }

    #[test]
    fn navy_matches_fx_fallback_palette() {
        let palette = Skin::navy().palette();
        assert_eq!(palette.bg, Color32::from_rgb(16, 22, 58));
        assert_eq!(palette.menu_fg, Color32::BLACK);
        assert_eq!(palette.key, Color32::from_rgb(255, 255, 85));
        assert_eq!(palette.bar, Color32::LIGHT_GREEN);
        assert_eq!(palette.peak, Color32::WHITE);
        assert_eq!(palette.level_low, Color32::GREEN);
        assert_eq!(palette.level_mid, Color32::YELLOW);
        assert_eq!(palette.level_high, Color32::RED);
        let visuals = skin_visuals(&Skin::navy());
        assert_eq!(visuals.window_fill, palette.bg, "中央面板不能用菜单灰底");
        assert_eq!(
            visuals.widgets.inactive.bg_fill, palette.bg,
            "拖放区不能用默认灰底"
        );
    }

    #[test]
    fn monochrome_cover_matches_fx_formula() {
        let skin = Skin::parse("name=黑白\nbg=#ffffff\nfg=#000000\nmonochrome=true", "黑白")
            .expect("应解析成功");
        assert_eq!(cover_pixel(&skin, 0, 0, 0, 255), Color32::BLACK);
        assert_eq!(cover_pixel(&skin, 255, 255, 255, 255), Color32::WHITE);
        let gray = Color32::from_rgb(128, 128, 128);
        assert_eq!(cover_pixel(&skin, 128, 128, 128, 255), gray);
        assert_eq!(
            cover_pixel(&skin, 0, 0, 0, 0),
            Color32::from_rgba_unmultiplied(255, 255, 255, 0)
        );
    }

    #[test]
    fn stn_graywhite_uses_four_level_dithered_cover() {
        let mut skin = Skin::parse("name=灰白\nmonochrome=true", "灰白").expect("应解析成功");
        configure_stn_graywhite(&mut skin);
        assert!(is_stn_graywhite(&skin));
        assert_eq!(skin.palette().bg, STN_BACKGROUND);
        assert_eq!(skin.palette().fg, STN_INK);
        assert_eq!(skin.palette().peak, STN_INK);
        assert!(luminance(skin.palette().peak) < luminance(skin.palette().bar));
        assert_eq!(stn_cover_pixel([0, 0, 0, 255], 1, 1, 3, 3), STN_INK);
        assert_eq!(
            stn_cover_pixel([255, 255, 255, 255], 1, 1, 3, 3),
            STN_BACKGROUND
        );
        assert_eq!(stn_cover_pixel([255, 255, 255, 0], 1, 1, 3, 3).a(), 0);
        let first = stn_cover_pixel([128, 128, 128, 255], 1, 1, 9, 9);
        let second = stn_cover_pixel([128, 128, 128, 255], 2, 1, 9, 9);
        assert_ne!(first, second, "Bayer 相邻像素应产生不同灰阶");
    }

    #[test]
    fn dim_screen_cover_matches_fx_formula() {
        let skin = Skin::parse("name=暗彩\ndim_screen=true", "暗彩").expect("应解析成功");
        assert_eq!(
            cover_pixel(&skin, 0, 0, 0, 255),
            Color32::from_rgb(80, 80, 75)
        );
        assert_eq!(
            cover_pixel(&skin, 255, 255, 255, 255),
            Color32::from_rgb(186, 186, 175)
        );
    }
}
