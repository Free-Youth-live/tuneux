//! # 文本持久化路径清理
//!
//! 单个路径无法表示为 UTF-8 时，仅跳过对应记录，保留其它可保存的播放状态。

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::bookmark::BookmarkList;
use crate::PlaylistItem;

/// 剔除播放状态中的非 UTF-8 路径并返回跳过条数；当前曲被剔除时同步清除其 CUE 分轨号。
pub fn retain_utf8_playlist_paths(
    items: &mut Vec<PlaylistItem>,
    current: &mut Option<PathBuf>,
    current_cue: &mut Option<u32>,
    positions: &mut BTreeMap<PathBuf, f64>,
    replay_gain: &mut BTreeMap<PathBuf, f64>,
    bookmarks: Option<&mut BookmarkList>,
) -> usize {
    let mut skipped = 0;
    let original_items = items.len();
    items.retain(|item| item.path.to_str().is_some());
    skipped += original_items - items.len();
    if current.as_ref().is_some_and(|path| path.to_str().is_none()) {
        *current = None;
        skipped += 1;
    }
    if current.is_none() {
        *current_cue = None;
    }
    for paths in [positions, replay_gain] {
        let original = paths.len();
        paths.retain(|path, _| path.to_str().is_some());
        skipped += original - paths.len();
    }
    if let Some(bookmarks) = bookmarks {
        let original = bookmarks.items.len();
        bookmarks.items.retain(|item| item.path.to_str().is_some());
        skipped += original - bookmarks.items.len();
    }
    skipped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn invalid_utf8_path() -> PathBuf {
        use std::os::unix::ffi::OsStrExt;
        PathBuf::from(std::ffi::OsStr::from_bytes(b"/music/\xFF.mp3"))
    }

    #[cfg(windows)]
    fn invalid_utf8_path() -> PathBuf {
        use std::os::windows::ffi::OsStringExt;
        PathBuf::from(std::ffi::OsString::from_wide(&[0xD800]))
    }

    fn item(path: PathBuf) -> PlaylistItem {
        PlaylistItem {
            path,
            album: None,
            track_number: None,
            cue: None,
        }
    }

    #[test]
    fn removes_only_invalid_paths_across_all_state_sections() {
        let normal = PathBuf::from("/music/normal.mp3");
        let invalid = invalid_utf8_path();
        let mut items = vec![item(normal.clone()), item(invalid.clone())];
        let mut current = Some(invalid.clone());
        let mut current_cue = Some(2);
        let mut positions = BTreeMap::from([(normal.clone(), 10.0), (invalid.clone(), 20.0)]);
        let mut replay_gain = BTreeMap::from([(normal.clone(), -3.0), (invalid.clone(), -6.0)]);
        let mut bookmarks = BookmarkList::default();
        bookmarks.add(&normal, None, 1.0, "normal");
        bookmarks.add(&invalid, None, 2.0, "invalid");

        let skipped = retain_utf8_playlist_paths(
            &mut items,
            &mut current,
            &mut current_cue,
            &mut positions,
            &mut replay_gain,
            Some(&mut bookmarks),
        );

        assert_eq!(skipped, 5);
        assert_eq!(items.len(), 1);
        assert_eq!(current, None);
        assert_eq!(current_cue, None);
        assert_eq!(positions.len(), 1);
        assert!(positions.contains_key(&normal));
        assert_eq!(replay_gain.len(), 1);
        assert!(replay_gain.contains_key(&normal));
        assert_eq!(bookmarks.items.len(), 1);
        assert_eq!(bookmarks.items[0].path, normal);
    }
}
