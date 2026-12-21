//! # tuneux-mediax：tuneux 系列共享媒体数据层
//!
//! 介于音频内核（tuneux-corex）与各产品 UI（tuneux / tuneux-fx / tuneux-max）
//! 之间的音频领域数据层（依赖 corex 探测产出）：m3u 播放列表、书签、歌词
//! 数据、元数据等。供所有产品共享。

// 测试代码允许 unwrap：断言失败即测试失败，语义与生产路径不同
//（生产路径零 unwrap 由 workspace lints 强制）。
#![cfg_attr(test, allow(clippy::unwrap_used))]
#![deny(missing_docs)]

pub mod artwork;
pub mod bar_style;
pub mod bookmark;
mod cover_grid;
pub mod cue;
pub mod lyrics;
pub mod m3u;
pub mod metadata;
pub mod metadata_pool;
pub mod playback_decision;
pub mod playlist;
pub mod playlist_item;
pub mod playlist_state;
pub mod playlist_view;
pub mod repeat;
pub mod scan_pool;
pub mod text_paths;
pub mod time;

pub use artwork::{
    decode as decode_cover, decode_thumb as decode_cover_thumb, CoverImage, CoverThumbPool,
    CoverThumbRequest, CoverThumbResult, CoverThumbStore,
};
pub use bar_style::BarStyle;
pub use cover_grid::CoverGrid;
// 专辑组头汇总（曲目数 / 总时长 / 是否完整）：三产品共用，防止各组头口径漂移。
pub use cue::{
    build_items_for_paths, cue_items_from, cue_items_from_cue_file, decode_cue_bytes, parse_cue,
    parse_cue_sheet, CueExpansion, CueParseError, CueSheet, CueTrack,
};
pub use metadata::{
    album_artists, album_summary, cover_album_list, item_duration_secs, item_duration_triple,
    playlist_summary, playlist_summary_text, property_line, AlbumArtists, AlbumSummary,
    PropertyRow, PropertyRowKind, PROPERTY_ROW_KEYS, PROPERTY_SEPARATOR,
};
pub use playback_decision::{
    advance_failure_count, cache_replay_gain_measurement, replay_gain_for_item,
    replay_gain_measurement_to_cache, resume_secs, single_repeat_decision, toggle_decision,
    PlaybackDecision, CONSECUTIVE_FAILURE_LIMIT,
};
pub use playlist::{PlaylistCore, PlaylistView, ShuffleMode, SplitMix64};
pub use playlist_item::{
    clamp_seek_to_cue, cue_relative_position, CueRef, NavOutcome, PlaylistItem,
};
pub use playlist_state::{duplicate_list, remove_list, unique_list_name, PlaylistState, SavedList};
pub use playlist_view::{
    display_rows, existing_albums, filter_order, flat_rows, row_matches, selection_after_remove,
    selection_of, selection_position, step_in_filter, step_selection, visible_rows, PlaylistRow,
    Selection, SelectionStep,
};
pub use repeat::RepeatMode;
pub use text_paths::retain_utf8_playlist_paths;
