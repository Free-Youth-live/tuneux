//! 配置便携路径与可写性探测。
//!
//! 发行版配置文件（`tuneux.toml` / `tuneux-fx.toml` 等）的存储位置遵循
//! 「exe 同目录优先、系统配置目录回退」的便携策略；本模块提供该机制的
//! 通用实现，产品只需传入文件名与系统配置目录下的子目录名。

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// 可写性探测文件的族前缀（可见、非隐藏，带产品族标识便于识别清理）。
const PROBE_PREFIX: &str = "tuneux-write-probe-";

/// 计算「exe 同目录优先、系统配置目录回退」的某文件路径。
///
/// 处理逻辑：
/// 1. 取 exe 所在目录，若该目录下已存在该文件（说明此前用过便携模式），
///    或该目录可写（尝试创建临时探测文件验证），则使用 `exe_dir/文件`。
/// 2. 否则回退到系统配置目录 `config_dir/<app_dir_name>/文件`，
///    并自动创建中间目录。
///
/// # 参数
///
/// - `filename`：文件名（如 `"tuneux.toml"`）；
/// - `app_dir_name`：系统配置目录下的子目录名（如 `"tuneux"` / `"tuneux-fx"`，
///   不同产品隔离，避免互覆盖）。
pub fn portable_path(filename: &str, app_dir_name: &str) -> PathBuf {
    // 尝试路径 1：exe 同目录
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let candidate = dir.join(filename);
            // 文件已存在 → 沿用便携模式（即使目录现变为只读，也尊重既有文件）
            // 文件不存在但目录可写 → 新建便携文件
            if candidate.exists() || is_writable(dir) {
                return candidate;
            }
        }
    }

    // 回退路径 2：系统配置目录
    let mut path = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
    path.push(app_dir_name);
    // 回退目录不存在时自动创建（首次运行），失败忽略——save 时再处理错误
    let _ = std::fs::create_dir_all(&path);
    path.push(filename);
    path
}

/// 探测目录是否可写：尝试创建并删除一个临时探测文件。
///
/// 返回 true 表示可写。任何 IO 错误（权限不足、只读文件系统、路径不存在）
/// 均视为不可写，返回 false。
pub fn is_writable(dir: &Path) -> bool {
    static NEXT_PROBE_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    // 独占创建，避免多进程探测或已有同名文件时截断、误删他人文件。
    for _ in 0..32 {
        let id = NEXT_PROBE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let probe = dir.join(format!("{}{}-{}", PROBE_PREFIX, std::process::id(), id));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&probe)
        {
            Ok(_) => {
                let _ = std::fs::remove_file(&probe);
                return true;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return false,
        }
    }
    false
}

/// 原子写文件：同目录同文件系统写**唯一命名**临时件后 `rename` 替换。
///
/// 临时件名为 `<原名>.tuneux-atomic-<pid>-<纳秒>.tmp`：可见、非隐藏、带族前缀、
/// 含 pid 与纳秒故**唯一**（同目录不同扩展名的文件不再互撞，多实例不互覆盖）。
/// 采用 `create_new` 独占创建，绝不截断他人文件。任一步失败都会删除临时件，
/// 崩溃/断电残留由 [`cleanup_stale_temp`] 在下次启动时清理。
pub fn atomic_write(path: &Path, content: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file_name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let tmp = path.with_file_name(format!(
        "{file_name}.{}{}-{}.tmp",
        ATOMIC_MARKER,
        std::process::id(),
        now_nanos()
    ));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)?;
    if let Err(e) = std::io::Write::write_all(&mut file, content.as_bytes()) {
        drop(file);
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    drop(file);
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// 原子写临时件的识别标记（文件名中段）。
const ATOMIC_MARKER: &str = "tuneux-atomic-";

/// 残留判定阈值：早于该时长的本族临时件/探测件视为崩溃残留。
/// 正常实例的临时件仅存活微秒级，1 小时阈值不会误删活跃实例的文件。
const STALE_MAX_AGE: Duration = Duration::from_secs(3600);

/// 清理目录内本族产生的陈旧临时件与探测件（崩溃残留）。
///
/// 只删除文件名同时满足「本族标记 + `.tmp` 后缀」或「探测件前缀」的**普通文件**，
/// 且 mtime 早于 `STALE_MAX_AGE`；其余一律不动。删除失败静默忽略（尽力而为）。
/// 返回实际删除个数。
pub fn cleanup_stale_temp(dir: &Path) -> usize {
    let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else {
        return 0;
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_family_temp(&name) {
            continue;
        }
        let Ok(mtime) = meta.modified() else { continue };
        let Ok(mage) = mtime.duration_since(UNIX_EPOCH) else {
            continue;
        };
        // mtime 在未来（时钟回拨）时 age 为负，不删，保守处理。
        if now < mage {
            continue;
        }
        if now - mage >= STALE_MAX_AGE && std::fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// 判断文件名是否为本族原子写临时件或可写性探测件。
fn is_family_temp(name: &str) -> bool {
    (name.ends_with(".tmp") && name.contains(ATOMIC_MARKER)) || name.starts_with(PROBE_PREFIX)
}

/// 启动时清理程序目录与系统配置回退目录内的本族残留。
///
/// `app_dir_name` 与 [`portable_path`] 同义。返回清理个数之和；任何失败均不报错。
pub fn startup_cleanup(app_dir_name: &str) -> usize {
    let mut total = 0usize;
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            total += cleanup_stale_temp(dir);
        }
    }
    if let Some(mut cfg) = dirs::config_dir() {
        cfg.push(app_dir_name);
        total += cleanup_stale_temp(&cfg);
    }
    total
}

/// 当前 unix epoch 纳秒（用于临时件唯一命名）。
fn now_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

/// 首次启动的默认浏览目录：各系统的「音乐」文件夹。
///
/// Windows 走已知文件夹接口（FOLDERID_Music，用户在文件夹属性里改过位置会跟随，
/// 不是写死的 `C:\Users\<用户>\Music`）；Linux 读 `XDG_MUSIC_DIR`，macOS 为 `~/Music`。
/// 系统给不出音乐目录时退到主目录下的 `Music`，再退主目录，最后当前目录兜底。
/// 目录是否存在不由本函数判断：`FsBrowser::open` 进不去会逐级回退到主目录 / 当前目录。
pub fn default_music_dir() -> PathBuf {
    dirs::audio_dir()
        .or_else(|| dirs::home_dir().map(|home| home.join("Music")))
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_writable_on_temp_dir() {
        let dir = std::env::temp_dir();
        assert!(is_writable(&dir), "临时目录应可写");
    }

    #[test]
    fn is_writable_preserves_existing_probe_file() {
        let dir = std::env::temp_dir().join(format!(
            "tuneux_commonx_writable_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let existing = dir.join(".foreign_decoy_do_not_touch");
        std::fs::write(&existing, b"do not touch").unwrap();
        assert!(is_writable(&dir));
        assert_eq!(std::fs::read(&existing).unwrap(), b"do not touch");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn is_writable_on_nonexistent_dir() {
        let dir = std::env::temp_dir().join("tuneux_commonx_no_such_dir_12345");
        assert!(!is_writable(&dir), "不存在的目录应判定为不可写");
    }

    /// 默认浏览目录：优先系统登记的音乐目录（用户改过位置也跟随），
    /// 系统给不出时退主目录下的 Music，再退主目录。
    #[test]
    fn default_music_dir_prefers_system_music_folder() {
        let dir = super::default_music_dir();
        if let Some(audio) = dirs::audio_dir() {
            assert_eq!(dir, audio, "有系统音乐目录时必须原样采用");
        } else if let Some(home) = dirs::home_dir() {
            assert!(dir == home.join("Music") || dir == home);
        } else {
            assert_eq!(dir, std::path::PathBuf::from("."));
        }
    }

    #[test]
    fn portable_path_appends_app_dir() {
        // 仅验证：函数不 panic，且返回路径的最后一个组件是文件名。
        let p = portable_path("demo.toml", "demo-app");
        assert_eq!(p.file_name().and_then(|s| s.to_str()), Some("demo.toml"));
    }

    /// 原子写成功后：目标内容正确、目录内不留任何 `.tmp`。
    #[test]
    fn atomic_write_leaves_no_tmp_on_success() {
        let dir = std::env::temp_dir().join(format!("tuneux_commonx_aw_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("tuneux.toml");
        atomic_write(&target, "hello").unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "hello");
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "成功路径不应留临时件：{leftovers:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 同目录、同主名、不同扩展名的两个目标，临时件名不得互撞。
    #[test]
    fn atomic_write_unique_tmp_per_target() {
        let dir = std::env::temp_dir().join(format!("tuneux_commonx_aw2_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.toml");
        let b = dir.join("a.json");
        // 并发写两个目标；若临时件同名，create_new 会有一方失败。
        atomic_write(&a, "A").unwrap();
        atomic_write(&b, "B").unwrap();
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "A");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "B");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 清理只删本族陈旧件：老的族内 tmp/探测件被删，用户自己的 .tmp 与新鲜族内件保留。
    #[test]
    fn cleanup_stale_temp_only_family_and_only_old() {
        let dir = std::env::temp_dir().join(format!("tuneux_commonx_cl_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let old_family = dir.join("x.toml.tuneux-atomic-1-1.tmp");
        let old_probe = dir.join("tuneux-write-probe-1-1");
        let old_user = dir.join("user.tmp");
        let fresh_family = dir.join("y.toml.tuneux-atomic-2-2.tmp");
        for f in [&old_family, &old_probe, &old_user, &fresh_family] {
            std::fs::write(f, b"t").unwrap();
        }
        let two_hours_ago = SystemTime::now() - Duration::from_secs(7200);
        let times = std::fs::FileTimes::new().set_modified(two_hours_ago);
        for f in [&old_family, &old_probe, &old_user] {
            std::fs::File::options()
                .write(true)
                .open(f)
                .unwrap()
                .set_times(times)
                .unwrap();
        }
        let removed = cleanup_stale_temp(&dir);
        assert_eq!(removed, 2, "应只删两个陈旧族内件");
        assert!(!old_family.exists());
        assert!(!old_probe.exists());
        assert!(old_user.exists(), "用户自己的 .tmp 不得被删");
        assert!(fresh_family.exists(), "新鲜族内件不得被删");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
