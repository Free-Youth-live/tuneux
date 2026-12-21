//! 最近记录与播放列表管理弹窗；全部颜色取当前皮肤。

use std::path::PathBuf;

use eframe::egui;
use tuneux_commonx::I18n;

use crate::ui;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogKind {
    RecentFiles,
    RecentFolders,
    RecentPlaylists,
    RenamePlaylist,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Selection {
    File(PathBuf),
    Folder(PathBuf),
    Playlist(usize),
    Rename(String),
}

pub enum Outcome {
    Pending,
    Closed,
    Selected(Selection),
}

pub struct MenuDialog {
    kind: DialogKind,
    input: String,
    selected: usize,
}

impl MenuDialog {
    pub fn new(kind: DialogKind, input: impl Into<String>) -> Self {
        Self {
            kind,
            input: input.into(),
            selected: 0,
        }
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        i18n: &I18n,
        recent_files: &[PathBuf],
        recent_folders: &[PathBuf],
        playlists: &[(String, usize)],
        active_playlist: usize,
    ) -> Outcome {
        let mut outcome = Outcome::Pending;
        let title = i18n.t(match self.kind {
            DialogKind::RecentFiles => "menu.recent_files",
            DialogKind::RecentFolders => "menu.recent_folders",
            DialogKind::RecentPlaylists => "menu.recent_playlists",
            DialogKind::RenamePlaylist => "menu.rename_playlist",
        });
        let palette = crate::theme::Palette::current(ctx);
        let kind = self.kind;
        let shown = ui::dialog::dialog(title)
            .collapsible(false)
            .min_width(480.0)
            .default_width(560.0)
            .show(ctx, |ui| {
                if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
                    outcome = Outcome::Closed;
                }
                if kind == DialogKind::RenamePlaylist {
                    let response = ui.add(
                        egui::TextEdit::singleline(&mut self.input)
                            .desired_width(420.0)
                            .hint_text(i18n.t("playlist.name")),
                    );
                    if response.lost_focus()
                        && ui.input(|input| input.key_pressed(egui::Key::Enter))
                    {
                        outcome = accept_name(&self.input);
                    }
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(
                                !self.input.trim().is_empty(),
                                egui::Button::new(
                                    egui::RichText::new(i18n.t("common.ok")).color(palette.sel_fg),
                                )
                                .fill(palette.sel_bg),
                            )
                            .clicked()
                        {
                            outcome = accept_name(&self.input);
                        }
                        if ui.button(i18n.t("common.cancel")).clicked() {
                            outcome = Outcome::Closed;
                        }
                    });
                } else {
                    let count = match kind {
                        DialogKind::RecentFiles => recent_files.len(),
                        DialogKind::RecentFolders => recent_folders.len(),
                        _ => playlists.len(),
                    };
                    if ctx.input(|input| input.key_pressed(egui::Key::ArrowUp)) {
                        self.selected = self.selected.saturating_sub(1);
                    }
                    if ctx.input(|input| input.key_pressed(egui::Key::ArrowDown)) {
                        self.selected = (self.selected + 1).min(count.saturating_sub(1));
                    }
                    egui::ScrollArea::vertical()
                        .max_height(300.0)
                        .min_scrolled_height(120.0)
                        .show(ui, |ui| {
                            if count == 0 {
                                ui.label(i18n.t("recent.empty"));
                            }
                            for index in 0..count {
                                let (label, enabled) = match kind {
                                    DialogKind::RecentFiles => {
                                        let path = &recent_files[index];
                                        (path.display().to_string(), path.exists())
                                    }
                                    DialogKind::RecentFolders => {
                                        let path = &recent_folders[index];
                                        (path.display().to_string(), path.exists())
                                    }
                                    _ => {
                                        let (name, list_index) = &playlists[index];
                                        let mark = if *list_index == active_playlist {
                                            "√ "
                                        } else {
                                            ""
                                        };
                                        (format!("{mark}{name}"), true)
                                    }
                                };
                                let response = ui.add_enabled(
                                    enabled,
                                    egui::Button::new(label).selected(self.selected == index),
                                );
                                if response.clicked() {
                                    outcome = select(
                                        kind,
                                        index,
                                        recent_files,
                                        recent_folders,
                                        playlists,
                                    );
                                }
                            }
                        });
                    if ctx.input(|input| input.key_pressed(egui::Key::Enter)) && count > 0 {
                        outcome =
                            select(kind, self.selected, recent_files, recent_folders, playlists);
                    }
                    if ui.button(i18n.t("common.cancel")).clicked() {
                        outcome = Outcome::Closed;
                    }
                }
            });
        if shown.is_none() {
            Outcome::Closed
        } else {
            outcome
        }
    }
}

fn accept_name(input: &str) -> Outcome {
    let name = input.trim();
    if name.is_empty() {
        Outcome::Pending
    } else {
        Outcome::Selected(Selection::Rename(name.to_string()))
    }
}

fn select(
    kind: DialogKind,
    index: usize,
    files: &[PathBuf],
    folders: &[PathBuf],
    playlists: &[(String, usize)],
) -> Outcome {
    match kind {
        DialogKind::RecentFiles => files
            .get(index)
            .map(|path| Outcome::Selected(Selection::File(path.clone())))
            .unwrap_or(Outcome::Pending),
        DialogKind::RecentFolders => folders
            .get(index)
            .map(|path| Outcome::Selected(Selection::Folder(path.clone())))
            .unwrap_or(Outcome::Pending),
        _ => playlists
            .get(index)
            .map(|(_, list_index)| Outcome::Selected(Selection::Playlist(*list_index)))
            .unwrap_or(Outcome::Pending),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_dialogs_render_for_every_bundled_skin() {
        let mut skins = vec![crate::theme::Skin::navy()];
        skins.extend(
            crate::plugins::load_skins(None)
                .into_iter()
                .map(|loaded| loaded.skin),
        );
        let file = std::env::current_dir().expect("当前目录");
        for mut skin in skins {
            let ctx = egui::Context::default();
            if skin.name == "终端原生" {
                crate::theme::apply(&ctx);
            } else {
                crate::app::MaxApp::apply_host_skin_overrides(&mut skin);
                crate::theme::apply_skin(&ctx, &skin);
            }
            for kind in [
                DialogKind::RecentFiles,
                DialogKind::RecentPlaylists,
                DialogKind::RenamePlaylist,
            ] {
                let mut dialog = MenuDialog::new(kind, "测试");
                let i18n = crate::i18n::build("zh");
                let output = ctx.run(egui::RawInput::default(), |ctx| {
                    let _ = dialog.show(
                        ctx,
                        &i18n,
                        std::slice::from_ref(&file),
                        &[],
                        &[("测试".to_string(), 0)],
                        0,
                    );
                });
                assert!(
                    !output.shapes.is_empty(),
                    "皮肤 {} 未生成管理弹窗",
                    skin.name
                );
            }
        }
    }
}
