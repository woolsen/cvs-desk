//! Import: the repository, a vendor branch, a release tag and the message that goes
//! with them.

use cvsdesk::cvs::{Cmd, CommandRequest};
use cvsdesk::prefs::Prefs;

use super::connection::ConnectionForm;
use super::repository;
use super::{Dialog, DialogAction};
use crate::app::i18n::{tr, Language};
use crate::app::{App, OutputKind};

pub(super) fn show(
    ctx: &egui::Context,
    vendor: &mut String,
    release: &mut String,
    message: &mut String,
    module: &mut String,
    connection: &mut ConnectionForm,
    prefs: &Prefs,
    lang: Language,
) -> Option<DialogAction> {
    let mut open = true;
    let mut action = None;
    egui::Window::new(tr(lang, "Import", "导入"))
        .open(&mut open)
        .drag_area(egui::WindowDrag::Anywhere)
        .collapsible(false)
        .resizable(false)
        .default_width(560.0)
        .show(ctx, |ui| {
            repository::show(ui, connection, None, lang);
            if let Some(problem) = connection.problem_for(lang) {
                ui.colored_label(
                    egui::Color32::from_rgb(150, 90, 0),
                    egui::RichText::new(problem).small(),
                );
            }
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(tr(lang, "Repository (module):", "仓库（模块）："));
                ui.text_edit_singleline(module);
                // Modules imported before are offered again (P_ImportModuleNames).
                if !prefs.import_modules.is_empty() {
                    egui::ComboBox::from_id_salt("module_recent")
                        .selected_text(tr(lang, "recent…", "最近…"))
                        .width(80.0)
                        .show_ui(ui, |ui| {
                            for name in prefs.import_modules.clone() {
                                if ui.button(&name).clicked() {
                                    *module = name;
                                }
                            }
                        });
                }
            });
            ui.horizontal(|ui| {
                ui.label(tr(lang, "Vendor tag:", "供应商标签："));
                ui.text_edit_singleline(vendor);
                // Tags used before are offered for reuse (P_VendorNames).
                if !prefs.vendor_names.is_empty() {
                    egui::ComboBox::from_id_salt("vendor_recent")
                        .selected_text(tr(lang, "recent…", "最近…"))
                        .width(80.0)
                        .show_ui(ui, |ui| {
                            for name in prefs.vendor_names.clone() {
                                if ui.button(&name).clicked() {
                                    *vendor = name;
                                }
                            }
                        });
                }
            });
            ui.horizontal(|ui| {
                ui.label(tr(lang, "Release tag:", "发行标签："));
                ui.text_edit_singleline(release);
                // The same for release tags (P_ReleaseNames).
                if !prefs.release_names.is_empty() {
                    egui::ComboBox::from_id_salt("release_recent")
                        .selected_text(tr(lang, "recent…", "最近…"))
                        .width(80.0)
                        .show_ui(ui, |ui| {
                            for name in prefs.release_names.clone() {
                                if ui.button(&name).clicked() {
                                    *release = name;
                                }
                            }
                        });
                }
            });
            // Keep the tags last used here and offer them again
            // (P_VendorNames / P_ReleaseNames).
            let same = vendor.trim() == release.trim() && !vendor.trim().is_empty();
            if same {
                ui.colored_label(
                    egui::Color32::from_rgb(180, 60, 60),
                    tr(
                        lang,
                        "Vendor Tag and Release Tag can't have the same values.",
                        "供应商标签和发行标签不能相同。",
                    ),
                );
            }
            ui.label(tr(lang, "Message:", "说明："));
            ui.add(
                egui::TextEdit::multiline(message)
                    .desired_rows(3)
                    .desired_width(f32::INFINITY),
            );
            ui.separator();
            ui.horizontal(|ui| {
                let connection_ready = connection.root_if_ready().is_some();
                let ok = !same
                    && !vendor.trim().is_empty()
                    && !release.trim().is_empty()
                    && connection_ready;
                let import = ui.add_enabled(ok, egui::Button::new(tr(lang, "Import", "导入")));
                let import = if connection_ready {
                    import
                } else {
                    import.on_disabled_hover_text(tr(
                        lang,
                        "Enter a repository connection",
                        "请输入仓库连接信息",
                    ))
                };
                if import.clicked() {
                    action = Some(DialogAction::Import);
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

/// The command the window's fields describe, without starting cvs.
fn request(vendor: &str, release: &str, message: &str, module: &str, root: &str) -> CommandRequest {
    let mut req = CommandRequest::new(Cmd::Import);
    let mut extra = Vec::new();
    if !message.trim().is_empty() {
        extra.push("-m".to_string());
        extra.push(message.trim().to_string());
    }
    req.extra = extra;
    let mut files = Vec::new();
    if !module.trim().is_empty() {
        files.push(module.trim().to_string());
    }
    if !vendor.trim().is_empty() {
        files.push(vendor.trim().to_string());
    }
    if !release.trim().is_empty() {
        files.push(release.trim().to_string());
    }
    req.files = files;
    let (root, _password) = super::connection::split_root(root);
    req.root = Some(root);
    req
}

pub(super) fn apply(app: &mut App, d: Dialog) {
    let Dialog::Import {
        vendor,
        release,
        message,
        module,
        connection,
    } = d
    else {
        return;
    };
    let root = connection.root();
    app.prefs.remember_root(&root);
    // Remember what was used, so the Import window can offer it again.
    Prefs::remember(&mut app.prefs.import_modules, &module);
    Prefs::remember(&mut app.prefs.vendor_names, &vendor);
    Prefs::remember(&mut app.prefs.release_names, &release);
    app.start(
        request(&vendor, &release, &message, &module, &root),
        OutputKind::Console,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window_texts(ctx: &egui::Context, mut draw: impl FnMut()) -> Vec<String> {
        fn collect(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(text) => out.push(text.galley.text().to_owned()),
                egui::Shape::Vec(shapes) => {
                    for shape in shapes {
                        collect(shape, out);
                    }
                }
                _ => {}
            }
        }

        let mut input = egui::RawInput::default();
        input.screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(900.0, 700.0),
        ));
        let mut texts = Vec::new();
        for _ in 0..2 {
            let output = crate::app::ui::test_run(ctx, input.clone(), |_ui| draw());
            texts.clear();
            for clipped in &output.shapes {
                collect(&clipped.shape, &mut texts);
            }
        }
        texts
    }

    #[test]
    fn the_import_window_says_what_the_connection_is_missing() {
        let ctx = egui::Context::default();
        crate::app::ui::fonts::install(&ctx);
        let mut vendor = String::new();
        let mut release = String::new();
        let mut message = String::new();
        let mut module = String::new();
        let mut connection = ConnectionForm::default();
        let prefs = Prefs::default();
        let texts = window_texts(&ctx, || {
            let _ = show(
                &ctx,
                &mut vendor,
                &mut release,
                &mut message,
                &mut module,
                &mut connection,
                &prefs,
                Language::En,
            );
        });

        assert!(
            texts
                .iter()
                .any(|text| text == "Enter a repository connection."),
            "the missing connection must be visible, not only in a hover tooltip: {texts:?}"
        );
    }

    #[test]
    fn import_runs_against_the_root_in_the_dialog() {
        let req = request("acme", "R1", "", "proj", ":pserver:ann@host:/repo");
        assert_eq!(req.root.as_deref(), Some(":pserver:ann@host:/repo"));
        assert_eq!(req.files, vec!["proj", "acme", "R1"]);
    }

    #[test]
    fn a_password_in_the_root_is_not_put_on_the_command_line() {
        let req = request("acme", "R1", "", "proj", ":pserver:ann:secret@host:/repo");
        assert_eq!(req.root.as_deref(), Some(":pserver:ann@host:/repo"));
    }

    #[test]
    fn the_message_is_one_argument() {
        let req = request(
            "acme",
            "R1",
            " first drop ",
            "proj",
            ":pserver:ann@host:/repo",
        );
        assert_eq!(req.extra, vec!["-m".to_string(), "first drop".to_string()]);
        // The console still shows it quoted, as the old command line did.
        assert_eq!(
            req.to_line("cvs.exe", "", &[]),
            "cvs.exe import -m \"first drop\" proj acme R1"
        );
    }
}
