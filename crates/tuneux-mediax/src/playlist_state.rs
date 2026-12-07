//! # 播放列表持久化状态（多列表格式，三产品共用的规范形态）
//!
//! 从 tuneux-max 下沉（2026-10-02）：max 的多列表标签页格式作为规范格式，
//! tuneux / fx 后续迁移时包装为单列表。旧版单列表字段保留作迁移入口
//! （lists 为空且旧字段有值时，启动迁移为单列表）。
//!
//! 文件路径与加载/保存是产品行为（文件名、目录策略各产品不同），
//! 留在各产品的 config.rs；本模块只定义数据结构。

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::PlaylistItem;

/// 单个播放列表的持久化形态（多列表：标签页口径）。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SavedList {
    /// 列表名（用户可重命名；数据快照，不随语言回溯翻译）。
    pub name: String,
    /// 条目（插入序 / 用户排序后序）。
    pub items: Vec<PlaylistItem>,
    /// 上次退出时的当前曲路径（启动自动选中，不自动播放）。
    pub current: Option<PathBuf>,
    /// 当前 CUE 分轨号（None = 普通曲目或旧格式状态）。
    pub current_cue: Option<u32>,
    /// 旧版随机开关（true 等价于 tracks）。
    pub shuffle: bool,
    /// 随机模式（off / tracks / true_random / albums）。
    #[serde(default)]
    pub shuffle_mode: String,
}

impl SavedList {
    /// 读取随机模式；旧文件没有该字段（空串）或字段值非法时按布尔开关迁移为 tracks/off。
    ///
    /// 空串 = 旧文件没有该字段；非法值 = 历史脏数据或未来版本回退。
    /// 两种形态都按旧布尔 `shuffle` 迁移（true→tracks / false→off）——
    /// 显式合法值（含 `"off"`）一律以字段为准，避免覆盖用户的显式选择。
    pub fn shuffle_mode(&self) -> crate::ShuffleMode {
        let recognized = matches!(
            self.shuffle_mode.as_str(),
            "off" | "tracks" | "true_random" | "albums"
        );
        if !recognized {
            if self.shuffle {
                crate::ShuffleMode::Tracks
            } else {
                crate::ShuffleMode::Off
            }
        } else {
            crate::ShuffleMode::parse(&self.shuffle_mode)
        }
    }
}

/// 播放状态（多播放列表 + 每曲进度）。
///
/// 与配置分离：体积较大且频繁变化，不与偏好混存。
/// 旧版单列表字段（items/current/shuffle）保留作迁移入口：
/// lists 为空且旧字段有值时，启动迁移为单列表。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PlaylistState {
    /// 多播放列表（标签页序）。
    pub lists: Vec<SavedList>,
    /// 活跃列表索引（越界启动时钳制）。
    pub active: usize,
    /// 每曲播放进度（路径 → 秒，跨列表共享）；≤0.5s 清旧记录。
    pub positions: BTreeMap<PathBuf, f64>,
    /// ReplayGain 实测增益缓存（路径 → dB）：播完一首归档测量值，
    /// 下次播放直接应用，免重测（与 fx 的 replay_gain 状态同口径）。
    #[serde(default)]
    pub replay_gain: BTreeMap<PathBuf, f64>,
    /// 旧版：上次退出时正在播放的路径（迁移入口，保存时清空）。
    pub current: Option<PathBuf>,
    /// 旧版：单列表条目（迁移入口，保存时清空）。
    pub items: Vec<PlaylistItem>,
    /// 旧版：随机开关（迁移入口，保存时清空）。
    pub shuffle: bool,
    /// 整轨与 CUE 分轨书签；旧文件缺字段时为空，空集合不写入。
    #[serde(
        default,
        skip_serializing_if = "crate::bookmark::BookmarkList::is_empty"
    )]
    pub bookmarks: crate::bookmark::BookmarkList,
}

impl PlaylistState {
    /// 记录进度：>0.5s 记录；≤0.5s 清除该曲旧记录（与双 TUI 同口径）。
    pub fn save_position(&mut self, path: &std::path::Path, secs: f64) {
        if secs > 0.5 {
            self.positions.insert(path.to_path_buf(), secs);
        } else {
            self.positions.remove(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 序列化往返：字段不丢失、不重命名（serde 契约冻结）。
    #[test]
    fn toml_roundtrip() {
        let mut bookmarks = crate::bookmark::BookmarkList::default();
        bookmarks.add(
            std::path::Path::new("/music/a.flac"),
            Some(60_000),
            12.5,
            "分轨",
        );
        let state = PlaylistState {
            lists: vec![SavedList {
                name: "默认".to_string(),
                items: vec![PlaylistItem {
                    path: PathBuf::from("/music/a.flac"),
                    album: None,
                    track_number: None,
                    cue: None,
                }],
                current: Some(PathBuf::from("/music/a.flac")),
                current_cue: Some(2),
                shuffle: true,
                shuffle_mode: "albums".into(),
            }],
            active: 0,
            positions: BTreeMap::from([(PathBuf::from("/music/a.flac"), 123.45)]),
            replay_gain: BTreeMap::from([(PathBuf::from("/music/a.flac"), -6.2)]),
            current: None,
            items: Vec::new(),
            shuffle: false,
            bookmarks,
        };
        let text = toml::to_string_pretty(&state).expect("序列化");
        let back: PlaylistState = toml::from_str(&text).expect("反序列化");
        assert_eq!(back.lists.len(), 1);
        assert_eq!(back.lists[0].name, "默认");
        assert_eq!(back.lists[0].shuffle_mode(), crate::ShuffleMode::Albums);
        assert_eq!(back.lists[0].current_cue, Some(2));
        assert_eq!(back.active, 0);
        assert!(back.positions.contains_key(&PathBuf::from("/music/a.flac")));
        assert!((back.replay_gain[&PathBuf::from("/music/a.flac")] + 6.2).abs() < 1e-9);
        assert_eq!(back.bookmarks.items[0].position_secs, 12.5);
        assert_eq!(back.bookmarks.items[0].cue_start_ms, Some(60_000));
    }

    /// 旧版单列表字段可独立加载（迁移入口：lists 为空 + items 有值）。
    #[test]
    fn legacy_single_list_fields_loadable() {
        let text = r#"
current = "/music/song.flac"
shuffle = true
[[items]]
path = "/music/song.flac"
"#;
        let state: PlaylistState = toml::from_str(text).expect("旧格式应可加载");
        assert_eq!(state.current, Some(PathBuf::from("/music/song.flac")));
        assert_eq!(state.items.len(), 1);
        assert!(state.shuffle);
        assert!(state.lists.is_empty(), "lists 应为空（待迁移）");
    }

    #[test]
    fn legacy_list_shuffle_bool_defaults_to_tracks() {
        let state: PlaylistState = toml::from_str("[[lists]]\nshuffle = true\n").expect("旧列表");
        assert_eq!(state.lists[0].shuffle_mode(), crate::ShuffleMode::Tracks);
    }

    /// 非法 shuffle_mode（历史脏数据 / 未来版本回退）同样按旧布尔迁移；
    /// 显式合法值（含 "off"）以字段为准，不被旧布尔覆盖。
    #[test]
    fn invalid_shuffle_mode_falls_back_to_legacy_bool() {
        let dirty_on: PlaylistState =
            toml::from_str("[[lists]]\nshuffle = true\nshuffle_mode = \"random\"\n").expect("脏值");
        assert_eq!(dirty_on.lists[0].shuffle_mode(), crate::ShuffleMode::Tracks);

        let dirty_off: PlaylistState =
            toml::from_str("[[lists]]\nshuffle = false\nshuffle_mode = \"random\"\n")
                .expect("脏值");
        assert_eq!(dirty_off.lists[0].shuffle_mode(), crate::ShuffleMode::Off);

        let explicit_off: PlaylistState =
            toml::from_str("[[lists]]\nshuffle = true\nshuffle_mode = \"off\"\n").expect("显式关");
        assert_eq!(
            explicit_off.lists[0].shuffle_mode(),
            crate::ShuffleMode::Off
        );
    }

    /// save_position：>0.5s 记录，≤0.5s 清除。
    #[test]
    fn save_position_threshold() {
        let mut st = PlaylistState::default();
        let p = PathBuf::from("/a.flac");
        st.save_position(&p, 1.0);
        assert_eq!(st.positions.get(&p), Some(&1.0));
        st.save_position(&p, 0.3);
        assert!(!st.positions.contains_key(&p), "≤0.5s 应清除");
    }
}
