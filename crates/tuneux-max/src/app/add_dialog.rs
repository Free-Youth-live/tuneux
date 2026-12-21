//! 内置文件/文件夹选择弹窗；颜色全部取当前皮肤令牌。

use eframe::egui;
use tuneux_commonx::file_picker::{FilePicker, FilePickerMode, FilePickerSelection};
use tuneux_commonx::I18n;

use crate::ui;

pub enum Outcome {
    Pending,
    Closed,
    Selected(FilePickerSelection),
}

pub struct AddDialog {
    picker: FilePicker,
    scroll_pending: bool,
}

impl AddDialog {
    pub fn open(initial_dir: &std::path::Path, mode: FilePickerMode) -> Self {
        Self {
            picker: FilePicker::open(
                initial_dir,
                mode,
                tuneux_commonx::fs_browser::FsBrowserConfig {
                    audio_exts: tuneux_corex::KNOWN_AUDIO_EXTS,
                },
            ),
            scroll_pending: false,
        }
    }

    pub fn show(&mut self, ctx: &egui::Context, i18n: &I18n) -> Outcome {
        let mut outcome = Outcome::Pending;
        let title = match self.picker.mode() {
            FilePickerMode::Files => i18n.t("menu.add_files"),
            FilePickerMode::Folder => i18n.t("menu.add_folder"),
        };
        let palette = crate::theme::Palette::current(ctx);
        let shown = ui::dialog::dialog(title)
            .collapsible(false)
            .min_width(520.0)
            .default_width(680.0)
            .show(ctx, |ui| {
                let mut path = self.picker.path_input().to_string();
                let path_response = ui.add(
                    egui::TextEdit::singleline(&mut path)
                        .desired_width((ui.available_width() - 150.0).max(180.0))
                        .hint_text(i18n.t("picker.path")),
                );
                if path_response.changed() {
                    self.picker.set_path_input(&path);
                }
                if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
                    outcome = Outcome::Closed;
                }
                if !path_response.has_focus() && !path_response.lost_focus() {
                    let count = self.picker.entries().len();
                    if ctx.input(|input| input.key_pressed(egui::Key::ArrowUp)) {
                        self.picker.select(self.picker.selected().saturating_sub(1));
                        self.picker.center_on_selected(12);
                        self.scroll_pending = true;
                    }
                    if ctx.input(|input| input.key_pressed(egui::Key::ArrowDown)) {
                        self.picker
                            .select((self.picker.selected() + 1).min(count.saturating_sub(1)));
                        self.picker.center_on_selected(12);
                        self.scroll_pending = true;
                    }
                    if ctx.input(|input| input.key_pressed(egui::Key::PageUp)) {
                        self.picker
                            .select(self.picker.selected().saturating_sub(10));
                        self.picker.center_on_selected(12);
                        self.scroll_pending = true;
                    }
                    if ctx.input(|input| input.key_pressed(egui::Key::PageDown)) {
                        self.picker
                            .select((self.picker.selected() + 10).min(count.saturating_sub(1)));
                        self.picker.center_on_selected(12);
                        self.scroll_pending = true;
                    }
                    if ctx.input(|input| input.key_pressed(egui::Key::Backspace)) {
                        self.picker.go_up();
                        self.scroll_pending = true;
                    }
                    if ctx.input(|input| {
                        input.key_pressed(egui::Key::A)
                            && (input.modifiers.ctrl || input.modifiers.command)
                    }) {
                        self.picker.select_all_files();
                    }
                    if ctx.input(|input| input.key_pressed(egui::Key::Space))
                        && self.picker.mode() != FilePickerMode::Folder
                    {
                        self.picker.toggle_entry(self.picker.selected());
                    }
                    if ctx.input(|input| input.key_pressed(egui::Key::Enter)) {
                        if self.picker.enter_entry(self.picker.selected()) {
                            self.scroll_pending = true;
                        } else {
                            if self.picker.confirm().is_none() {
                                self.picker.toggle_entry(self.picker.selected());
                            }
                            if let Some(selection) = self.picker.confirm() {
                                outcome = Outcome::Selected(selection);
                            }
                        }
                    }
                }
                if ui.button(i18n.t("picker.go")).clicked()
                    || (path_response.lost_focus()
                        && ui.input(|input| input.key_pressed(egui::Key::Enter)))
                {
                    self.picker.submit_path();
                    self.scroll_pending = true;
                }
                if ui.button(i18n.t("browser.up")).clicked() {
                    self.picker.go_up();
                    self.scroll_pending = true;
                }

                if let Some(error) = self.picker.last_error() {
                    ui.colored_label(palette.level_high, error);
                }
                ui.separator();
                let folder_mode = self.picker.mode() == FilePickerMode::Folder;
                let cursor = self.picker.selected();
                let scroll_pending = self.scroll_pending;
                egui::ScrollArea::vertical()
                    .max_height(340.0)
                    .min_scrolled_height(180.0)
                    .show(ui, |ui| {
                        if self.picker.entries().is_empty() {
                            ui.label(i18n.t("empty.browser"));
                        }
                        for index in 0..self.picker.entries().len() {
                            let Some(entry) = self.picker.entries().get(index).cloned() else {
                                continue;
                            };
                            let checked = !folder_mode && self.picker.is_selected(entry.path());
                            let mark = if entry.is_dir() {
                                i18n.t("picker.dir").into_owned()
                            } else if checked {
                                "[√]".to_string()
                            } else {
                                "[ ]".to_string()
                            };
                            let response = ui.add(
                                egui::Button::new(format!("{mark} {}", entry.name()))
                                    .selected(checked || index == cursor),
                            );
                            if scroll_pending && index == cursor {
                                response.scroll_to_me(Some(egui::Align::Center));
                            }
                            if response.clicked() {
                                self.picker.select(index);
                                if !entry.is_dir() && !folder_mode {
                                    self.picker.toggle_entry(index);
                                }
                            }
                            if response.double_clicked() && entry.is_dir() {
                                self.picker.enter_entry(index);
                                self.scroll_pending = true;
                            }
                        }
                    });
                self.scroll_pending = false;
                ui.separator();
                ui.horizontal(|ui| {
                    if !folder_mode {
                        ui.label(format!(
                            "{}：{}",
                            i18n.t("picker.selected_count"),
                            self.picker.selection_count()
                        ));
                        if ui.button(i18n.t("picker.select_all")).clicked() {
                            self.picker.select_all_files();
                        }
                        if ui.button(i18n.t("picker.clear_selection")).clicked() {
                            self.picker.clear_selection();
                        }
                    }
                    let confirm_label = if folder_mode {
                        i18n.t("picker.add_this_folder")
                    } else {
                        i18n.t("menu.add_files")
                    };
                    let enabled = self.picker.confirm().is_some();
                    if ui
                        .add_enabled(
                            enabled,
                            egui::Button::new(
                                egui::RichText::new(confirm_label).color(palette.sel_fg),
                            )
                            .fill(palette.sel_bg),
                        )
                        .on_disabled_hover_text(i18n.t("picker.select_first"))
                        .clicked()
                    {
                        if let Some(selection) = self.picker.confirm() {
                            outcome = Outcome::Selected(selection);
                        }
                    }
                    if ui.button(i18n.t("common.cancel")).clicked() {
                        outcome = Outcome::Closed;
                    }
                });
                ui.label(
                    egui::RichText::new(i18n.t(if folder_mode {
                        "picker.folder_hint"
                    } else {
                        "picker.files_hint"
                    }))
                    .color(palette.dim),
                );
            });
        if shown.is_none() {
            Outcome::Closed
        } else {
            outcome
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialog_renders_for_every_bundled_skin() {
        let mut skins = vec![crate::theme::Skin::navy()];
        skins.extend(
            crate::plugins::load_skins(None)
                .into_iter()
                .map(|loaded| loaded.skin),
        );
        assert!(skins.len() >= 8);
        for mut skin in skins {
            let ctx = egui::Context::default();
            if skin.name == "终端原生" {
                crate::theme::apply(&ctx);
            } else {
                crate::app::MaxApp::apply_host_skin_overrides(&mut skin);
                crate::theme::apply_skin(&ctx, &skin);
            }
            let mut dialog = AddDialog::open(std::path::Path::new("."), FilePickerMode::Files);
            let i18n = crate::i18n::build("zh");
            let output = ctx.run(egui::RawInput::default(), |ctx| {
                assert!(matches!(dialog.show(ctx, &i18n), Outcome::Pending));
            });
            assert!(
                !output.shapes.is_empty(),
                "皮肤 {} 未生成弹窗绘制数据",
                skin.name
            );
        }
    }
}
