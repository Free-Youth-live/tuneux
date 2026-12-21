//! 最近路径的共享规则：去重、置顶、限量与失效清理。

use std::path::PathBuf;

/// 每类最近记录保留的最大条目数。
pub const RECENT_LIMIT: usize = 10;

/// 把路径移到最近列表首位；相同路径只保留一条，超出上限时截断。
pub fn push_recent(paths: &mut Vec<PathBuf>, path: PathBuf) {
    if path.to_str().is_none() {
        return;
    }
    paths.retain(|existing| existing != &path);
    paths.insert(0, path);
    paths.truncate(RECENT_LIMIT);
}

/// 删除已不存在的路径并再次去重、限量。
pub fn prune_recent(paths: &mut Vec<PathBuf>) {
    let mut kept = Vec::with_capacity(paths.len().min(RECENT_LIMIT));
    for path in paths.drain(..) {
        if path.exists() && !kept.contains(&path) {
            kept.push(path);
        }
    }
    kept.truncate(RECENT_LIMIT);
    *paths = kept;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_deduplicates_moves_to_front_and_caps() {
        let mut paths = Vec::new();
        for index in 0..12 {
            paths.push(PathBuf::from(format!("/recent/{index}")));
        }
        push_recent(&mut paths, PathBuf::from("/recent/11"));
        assert_eq!(paths[0], PathBuf::from("/recent/11"));
        assert_eq!(paths.len(), RECENT_LIMIT);
        assert_eq!(paths[1], PathBuf::from("/recent/0"));
        assert!(paths.contains(&PathBuf::from("/recent/0")));
        assert!(!paths.contains(&PathBuf::from("/recent/9")));
        assert!(!paths.contains(&PathBuf::from("/recent/10")));
    }

    #[test]
    fn prune_removes_missing_and_duplicates() {
        let temp = std::env::temp_dir().join(format!("tuneux-recent-{}", std::process::id()));
        std::fs::create_dir_all(&temp).expect("建临时目录");
        let mut paths = vec![temp.clone(), PathBuf::from("/recent/missing"), temp.clone()];
        prune_recent(&mut paths);
        assert_eq!(paths, vec![temp.clone()]);
        std::fs::remove_dir_all(temp).expect("清理临时目录");
    }
}
