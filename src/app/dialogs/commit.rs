//! Commit: the log message.

use cvsdesk::cvs::{Cmd, CommandRequest};

use super::{Dialog, DialogAction};
use crate::app::i18n::{tr, trf, Language};
use crate::app::{App, OutputKind};

pub(super) fn show(
    ctx: &egui::Context,
    text: &mut String,
    force: &mut bool,
    sel_names: &[String],
    lang: Language,
) -> Option<DialogAction> {
    let mut open = true;
    let mut action = None;
    egui::Window::new(tr(lang, "Commit", "提交"))
        .open(&mut open)
        .drag_area(egui::WindowDrag::Anywhere)
        .collapsible(false)
        .resizable(true)
        .default_width(520.0)
        .show(ctx, |ui| {
            let names = sel_names;
            if names.is_empty() {
                ui.label(
                    egui::RichText::new(tr(
                        lang,
                        "No files selected: the whole folder will be committed.",
                        "未选择文件：将提交整个文件夹。",
                    ))
                    .weak(),
                );
            } else {
                let count = names.len();
                ui.label(if count == 1 {
                    trf!(lang, "1 file selected:", "已选择 1 个文件：")
                } else {
                    trf!(
                        lang,
                        "{count} files selected:",
                        "已选择 {count} 个文件：",
                        count = count
                    )
                });
                ui.label(egui::RichText::new(names.join(", ")).small().weak());
            }
            ui.separator();
            ui.label(tr(lang, "Log message:", "提交说明："));
            ui.add(
                egui::TextEdit::multiline(text)
                    .desired_rows(6)
                    .desired_width(f32::INFINITY),
            );
            ui.checkbox(
                force,
                tr(
                    lang,
                    "Commit even if the file has not changed",
                    "即使文件没有变化也提交",
                ),
            );
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button(tr(lang, "Commit", "提交")).clicked() {
                    action = Some(DialogAction::Commit);
                }
                if ui.button(tr(lang, "Cancel", "取消")).clicked() {
                    action = Some(DialogAction::Close);
                }
            });
        });
    if !open {
        action = Some(DialogAction::Close);
    }
    action
}

pub(super) fn apply(app: &mut App, d: Dialog) {
    let Dialog::Commit { text, force } = d else {
        return;
    };
    let mut req = CommandRequest::new(Cmd::Commit);
    req.files = app.selected_local_names();
    req.message = text;
    req.force = force;
    app.start(req, OutputKind::Console);
}
