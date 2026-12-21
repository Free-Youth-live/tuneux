//! 最近记录与播放列表管理弹窗状态；绘制在 render/popup.rs。

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuDialogKind {
    RecentFiles,
    RecentFolders,
    RecentPlaylists,
    RenamePlaylist,
}

#[derive(Debug, PartialEq, Eq)]
pub enum MenuDialogSelection {
    File(PathBuf),
    Folder(PathBuf),
    Playlist(usize),
    Rename(String),
}

pub enum MenuDialogOutcome {
    Pending,
    Closed,
    Selected(MenuDialogSelection),
}

pub struct MenuDialog {
    pub kind: MenuDialogKind,
    pub input: String,
    pub selected: usize,
}

impl MenuDialog {
    pub fn new(kind: MenuDialogKind, input: impl Into<String>) -> Self {
        Self {
            kind,
            input: input.into(),
            selected: 0,
        }
    }

    pub fn handle_key(
        &mut self,
        key: KeyEvent,
        recent_files: &[PathBuf],
        recent_folders: &[PathBuf],
        playlist_count: usize,
    ) -> MenuDialogOutcome {
        if self.kind == MenuDialogKind::RenamePlaylist {
            return match key.code {
                KeyCode::Esc => MenuDialogOutcome::Closed,
                KeyCode::Enter => {
                    let name = self.input.trim();
                    if name.is_empty() {
                        MenuDialogOutcome::Pending
                    } else {
                        MenuDialogOutcome::Selected(MenuDialogSelection::Rename(name.to_string()))
                    }
                }
                KeyCode::Backspace => {
                    self.input.pop();
                    MenuDialogOutcome::Pending
                }
                KeyCode::Char(c)
                    if !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    self.input.push(c);
                    MenuDialogOutcome::Pending
                }
                _ => MenuDialogOutcome::Pending,
            };
        }
        let count = match self.kind {
            MenuDialogKind::RecentFiles => recent_files.len(),
            MenuDialogKind::RecentFolders => recent_folders.len(),
            _ => playlist_count,
        };
        match key.code {
            KeyCode::Esc => MenuDialogOutcome::Closed,
            KeyCode::Up | KeyCode::Char('k') => {
                self.selected = self.selected.saturating_sub(1);
                MenuDialogOutcome::Pending
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.selected = (self.selected + 1).min(count.saturating_sub(1));
                MenuDialogOutcome::Pending
            }
            KeyCode::Enter if count > 0 => {
                let index = self.selected.min(count - 1);
                MenuDialogOutcome::Selected(match self.kind {
                    MenuDialogKind::RecentFiles => {
                        MenuDialogSelection::File(recent_files[index].clone())
                    }
                    MenuDialogKind::RecentFolders => {
                        MenuDialogSelection::Folder(recent_folders[index].clone())
                    }
                    _ => MenuDialogSelection::Playlist(index),
                })
            }
            _ => MenuDialogOutcome::Pending,
        }
    }
}
