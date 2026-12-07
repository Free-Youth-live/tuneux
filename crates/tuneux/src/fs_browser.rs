//! 文件浏览器（基础版接线）。
//!
//! 数据 / 导航内核（`Entry` / `FsBrowser` / 递归收集 / 符号链接环防护 /
//! Windows 盘符与隐藏目录过滤）已下沉 `tuneux-commonx`；本模块只复用该内核。
//! 浏览器显示全部普通文件，能否播放由实际解码或专用导入逻辑判定。

use std::path::Path;

pub use tuneux_commonx::fs_browser::{Entry, FsBrowser, FsBrowserConfig};

/// 内核解码能力声明（原生 + FFmpeg），保留给既有产品接线使用。
pub use tuneux_corex::KNOWN_AUDIO_EXTS as SUPPORTED_EXTS;

/// 目录浏览构造配置；扩展名字段仅为兼容保留，不参与文件过滤。
pub fn browser_config() -> FsBrowserConfig {
    FsBrowserConfig {
        audio_exts: SUPPORTED_EXTS,
    }
}

/// 路径是否 `.cue` 分轨索引文件（大小写不敏感）。
pub fn is_cue_file(path: &Path) -> bool {
    tuneux_commonx::fs_browser::is_cue_file(path)
}

/// 递归收集 cwd 下所有目录与普通文件（含子目录），用于浏览器搜索。
/// 结果条目 name 使用相对 cwd 的路径；带符号链接环防护与条目数上限。
pub fn collect_recursive_entries(cwd: &Path) -> (Vec<Entry>, bool) {
    tuneux_commonx::fs_browser::collect_recursive_entries(cwd, browser_config())
}

/// 读取并过滤一个已规范化目录的条目：读目录、UTF-8/隐藏过滤、目录/文件
/// 分类、排序；Windows 盘符根额外列出其他盘符。
pub fn compute_entries(resolved: &Path) -> Result<Vec<Entry>, String> {
    tuneux_commonx::fs_browser::compute_entries(resolved, browser_config())
}
