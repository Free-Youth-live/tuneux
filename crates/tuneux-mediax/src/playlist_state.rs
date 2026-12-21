//! # 播放列表持久化状态（多列表格式，三产品共用的规范形态）
//!
//! 从 tuneux-max 下沉（2026-10-02）：max 的多列表标签页格式作为规范格式，
//! tuneux / fx 后续迁移时包装为单列表。旧版单列表字段保留作迁移入口
//! （lists 为空且旧字段有值时，启动迁移为单列表）。
//!
//! 文件路径与加载/保存是产品行为（文件名、目录策略各产品不同），
//! 留在各产品的 config.rs；本模块只定义数据结构，以及不依赖产品行为的
//! 列表操作（取名 / 复制 / 删除，见 `PlaylistState` 的 `*_list` 方法）。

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
    /// 范围随机模式（artist / genre）；空串表示不是范围随机。
    #[serde(default)]
    pub scoped_random: String,
    /// 用户明确加入过的来源文件夹；重新扫描时使用，不因单文件自动扩展。
    #[serde(default)]
    pub source_dirs: Vec<PathBuf>,
}

impl SavedList {
    /// 读取随机模式；旧文件没有该字段（空串）或字段值非法时按布尔开关迁移为 tracks/off。
    ///
    /// 空串 = 旧文件没有该字段；非法值 = 历史脏数据或未来版本回退。
    /// 两种形态都按旧布尔 `shuffle` 迁移（true→tracks / false→off）——
    /// 显式合法值（含 `"off"`）一律以字段为准，避免覆盖用户的显式选择。
    pub fn shuffle_mode(&self) -> crate::ShuffleMode {
        if !self.scoped_random.is_empty() {
            return crate::ShuffleMode::TrueRandom;
        }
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

/// 在现有列表名中找一个不重名的名字：`desired` 没被占用就用它；
/// 否则在去掉尾部「 (N)」的基名上依次试 `(2)`、`(3)`…。
///
/// 复制列表时给副本取名用；用户自建列表重名由各产品另行提示拒绝。
/// 自由函数形态是因为 fx 的 `PlaylistState` 是自带的一份结构（字段同名同类型），
/// max 用本模块的结构体——两边都能直接调用。
pub fn unique_list_name(lists: &[SavedList], desired: &str) -> String {
    let taken = |name: &str| lists.iter().any(|list| list.name == name);
    if !taken(desired) {
        return desired.to_string();
    }
    let base = desired
        .rsplit_once(" (")
        // 只去掉尾部的「 (N)」数字序号；「 (test)」「 (2000)」这类非数字后缀
        // 属于名字本身，副本应在其后追加，而不是把后缀抹掉。
        .and_then(|(head, tail)| {
            tail.strip_suffix(')')
                .filter(|suffix| !suffix.is_empty() && suffix.chars().all(|c| c.is_ascii_digit()))
                .map(|_| head)
        })
        .filter(|head| !head.is_empty())
        .unwrap_or(desired);
    (2..)
        .map(|number| format!("{base} ({number})"))
        .find(|candidate| !taken(candidate))
        .unwrap_or_else(|| format!("{base} ({})", lists.len() + 2))
}

/// 复制列表 `index`：条目与各项设置整体克隆，副本名为
/// `unique_list_name("{原名} (2)")`，插在原列表之后。返回副本下标。
///
/// 不改动活动列表指向（`active` 指向的仍是原列表；副本插在它之前时序号后移）。
/// 切不切换到副本由产品决定。`index` 越界返回 `None`。
pub fn duplicate_list(
    lists: &mut Vec<SavedList>,
    active: &mut usize,
    index: usize,
) -> Option<usize> {
    let mut copy = lists.get(index)?.clone();
    copy.name = unique_list_name(lists, &format!("{} (2)", copy.name));
    let insert_at = index + 1;
    lists.insert(insert_at, copy);
    // 副本插在活动列表之前时，活动列表整体后移一格。
    if *active >= insert_at {
        *active += 1;
    }
    Some(insert_at)
}

/// 删除列表 `index`。**至少保留一个**：只剩一个时返回 `false` 且不改动。
///
/// 活动序号同步修正：删的是活动列表 → 取前一个（原本就是第一个则取新的第一个）；
/// 删的在活动列表之前 → 活动序号减一。返回是否已删除。
/// 删除后切换到哪个列表、是否停止播放由产品决定。
pub fn remove_list(lists: &mut Vec<SavedList>, active: &mut usize, index: usize) -> bool {
    if lists.len() <= 1 || index >= lists.len() {
        return false;
    }
    lists.remove(index);
    if index < *active {
        *active -= 1;
    } else if index == *active {
        *active = active.saturating_sub(1);
    }
    true
}

impl PlaylistState {
    /// 见 [`unique_list_name`]。
    pub fn unique_list_name(&self, desired: &str) -> String {
        unique_list_name(&self.lists, desired)
    }

    /// 见 [`duplicate_list`]。
    pub fn duplicate_list(&mut self, index: usize) -> Option<usize> {
        duplicate_list(&mut self.lists, &mut self.active, index)
    }

    /// 见 [`remove_list`]。
    pub fn remove_list(&mut self, index: usize) -> bool {
        remove_list(&mut self.lists, &mut self.active, index)
    }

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
                scoped_random: String::new(),
                source_dirs: vec![PathBuf::from("/music")],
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
        assert_eq!(back.lists[0].source_dirs, vec![PathBuf::from("/music")]);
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

    #[test]
    fn scoped_random_roundtrip_uses_true_random_without_losing_scope() {
        let state = PlaylistState {
            lists: vec![SavedList {
                name: "歌手随机".into(),
                shuffle_mode: "true_random".into(),
                scoped_random: "artist".into(),
                ..SavedList::default()
            }],
            ..PlaylistState::default()
        };
        let text = toml::to_string_pretty(&state).expect("序列化");
        let back: PlaylistState = toml::from_str(&text).expect("反序列化");
        assert_eq!(back.lists[0].scoped_random, "artist");
        assert_eq!(back.lists[0].shuffle_mode(), crate::ShuffleMode::TrueRandom);
    }
    fn state_with_lists(names: &[&str], active: usize) -> super::PlaylistState {
        let mut state = super::PlaylistState::default();
        for name in names {
            state.lists.push(super::SavedList {
                name: (*name).to_string(),
                ..super::SavedList::default()
            });
        }
        state.active = active;
        state
    }

    /// 副本取名：原名加「 (2)」，占用则 (3)、(4)…；原名自带「 (N)」时在基名上续号。
    #[test]
    fn unique_list_name_appends_counter() {
        let state = state_with_lists(&["甲", "甲 (2)", "其他"], 0);
        assert_eq!(
            state.unique_list_name("新列表"),
            "新列表",
            "没被占用就原样用"
        );
        assert_eq!(
            state.unique_list_name("甲 (2)"),
            "甲 (3)",
            "被占用 → 基名上续号"
        );
        assert_eq!(state.unique_list_name("其他"), "其他 (2)");
        let nested = state_with_lists(&["甲 (2)", "甲 (2) (2)"], 0);
        assert_eq!(
            nested.unique_list_name("甲 (2) (2)"),
            "甲 (2) (3)",
            "只去掉最后一层序号"
        );
    }

    /// 非数字括号后缀不是序号：副本在原名后追加，不抹掉后缀。
    #[test]
    fn unique_list_name_keeps_non_numeric_suffix() {
        let state = state_with_lists(&["Mix (test)", "Mix (test) (2)"], 0);
        assert_eq!(state.unique_list_name("Mix (test) (2)"), "Mix (test) (3)");
        let year = state_with_lists(&["Live (2000)", "Live (2000) (2)"], 0);
        assert_eq!(year.unique_list_name("Live (2000) (2)"), "Live (2000) (3)");
    }

    /// 复制列表：条目与设置整体克隆、插在原列表之后、活动列表不变；
    /// 副本插在活动列表之前时活动序号后移。
    #[test]
    fn duplicate_list_clones_after_source_and_keeps_active() {
        let mut state = state_with_lists(&["甲", "乙", "丙"], 1);
        state.lists[0].items.push(crate::PlaylistItem {
            path: std::path::PathBuf::from("/m/a.flac"),
            album: Some("A".to_string()),
            track_number: Some(1),
            cue: None,
        });
        let copy = state.duplicate_list(0).expect("复制成功");
        assert_eq!(copy, 1);
        assert_eq!(state.lists[copy].name, "甲 (2)");
        assert_eq!(state.lists[copy].items.len(), 1, "条目随副本克隆");
        assert_eq!(state.active, 2, "活动列表仍是「乙」，序号后移");
        assert!(state.duplicate_list(9).is_none(), "越界不改动");
    }

    /// 删除列表：最后一个拒绝；删活动列表取前一个；删前面的列表活动序号减一。
    #[test]
    fn remove_list_keeps_at_least_one_and_fixes_active() {
        let mut state = state_with_lists(&["仅有的"], 0);
        assert!(!state.remove_list(0), "只剩一个时拒绝");
        assert_eq!(state.lists.len(), 1);

        let mut state = state_with_lists(&["甲", "乙", "丙"], 2);
        assert!(state.remove_list(2));
        assert_eq!(state.active, 1, "删活动列表 → 取前一个");

        let mut state = state_with_lists(&["甲", "乙", "丙"], 0);
        assert!(state.remove_list(0));
        assert_eq!(state.active, 0, "删第一个活动列表 → 新的第一个");

        let mut state = state_with_lists(&["甲", "乙", "丙"], 2);
        assert!(state.remove_list(0));
        assert_eq!(state.active, 1, "删活动列表之前的 → 活动序号减一");
        assert!(!state.remove_list(9), "越界不改动");
    }
}
