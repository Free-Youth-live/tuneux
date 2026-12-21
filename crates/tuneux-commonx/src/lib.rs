//! # tuneux-commonx —— 发行版通用机制层
//!
//! 与「音频领域」无关、与「UI 呈现」无关、≥2 个发行版共用的应用机制。
//! 三产品（tuneux / tuneux-fx / tuneux-max）共享；max 用 egui 自写呈现，
//! 目录浏览、键位解析、配置路径、原子写与媒体键事件等通用机制直接复用。
//!
//! # 红线（红线以依赖图为事实，不靠文档自觉）
//!
//! - **零 workspace 内部依赖**：不依赖 tuneux-corex / mediax / pinx——
//!   平级叶子，防循环；仅 std + 平台 cfg 依赖（zbus / rdev / dirs /
//!   crossbeam-channel）。
//! - **零 UI 依赖**：ratatui / crossterm / egui / image 严禁引入。
//! - **零网络、零插件**。
//! - **事实与策略构造注入**：MPRIS 服务名与 identity、keymap 合法动作
//!   与保留键集合等由调用方传入；本层只提供机制，不持有产品策略。
//!
//! # 模块
//!
//! - [`keymap`]：键位描述解析（`parse_key_desc` / `canonical_key_name`）
//!   与 keymap 校验（保留键不可重映射的退出底线）；
//! - [`path`]：exe 同目录优先、系统配置目录回退的便携路径 + 可写性探测；
//! - [`float`]：浮点净化助手（NaN / Inf 回退默认，堵住「手写 nan 静音」）；
//! - `media_key`：系统媒体键事件 + Linux MPRIS / Windows rdev 后端
//!   （服务名 / identity 构造注入，macOS 预留形状；仅 media-key feature
//!   启用时编译，故不用链接语法）；
//! - [`fs_browser`]：目录浏览的数据 / 导航内核（`Entry` / `FsBrowser` /
//!   递归收集 / 符号链接环防护 / Windows 盘符与隐藏目录过滤）。
//!   浏览器不按扩展名限制可见条目；播放列表准入由产品与媒体数据层负责。
//! - [`file_picker`]：文件/文件夹选择的目录导航、路径输入与多选状态。
//! - [`recent`]：最近文件/文件夹路径的去重、置顶、限量和失效清理。
//! - [`lcd_text`]：max 使用的 STN 5×7 点阵字形、16 档量化与 120ms 历史状态。

#![deny(missing_docs)]
// 测试代码允许 unwrap：断言失败即测试失败，语义与生产路径不同
//（生产路径零 unwrap 由 workspace lints 强制）。
#![cfg_attr(test, allow(clippy::unwrap_used))]

pub mod config_status;
pub mod confirm;
pub mod file_picker;
pub mod float;
pub mod fs_browser;
pub mod gauge;
pub mod i18n;
pub mod keymap;
pub mod lcd_text;
pub mod list_scroll;
// 媒体键（Linux MPRIS / Windows rdev）默认不启用：rdev 是系统级低层键盘钩子。
// 需要媒体键的产品经 `features = ["media-key"]` 显式启用。
#[cfg(feature = "media-key")]
pub mod media_key;
pub mod path;
pub mod persistence;
pub mod recent;
pub mod save_warning;
pub mod ui;

pub use float::{sanitize_f32, sanitize_f64};
pub use fs_browser::FsBrowser;
pub use gauge::{gauge_cells, GaugeCell, GaugeKind, NeedlePhys, GAUGE_MIN_H, GAUGE_MIN_W};
pub use i18n::{build_i18n, scan_langs, I18n, LangTable};
pub use keymap::{canonical_key_name, parse_key_desc, validate_keymap};
pub use path::{
    atomic_write, cleanup_stale_temp, default_music_dir, is_writable, portable_path,
    startup_cleanup,
};
pub use save_warning::non_utf8_save_message;
pub use ui::{FocusTarget, UiAction, UiMode, UiModel};
