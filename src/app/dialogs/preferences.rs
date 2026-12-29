//! Preferences: the three tabs of settings, edited on a draft and saved on request.

use cvsdesk::prefs::Prefs;

use super::{Dialog, DialogAction};
use crate::app::i18n::{save_language, tr, trf, Language, Notice};
use crate::app::ui::typography::small_monospace;
use crate::app::ui::wrap;
use crate::app::App;

pub(super) fn show(
    ctx: &egui::Context,
    tab: &mut usize,
    draft: &mut Prefs,
    language: &mut Language,
) -> Option<DialogAction> {
    let mut open = true;
    let mut action = None;
    let lang = *language;
    egui::Window::new(tr(lang, "Preferences", "偏好设置"))
        .open(&mut open)
        .drag_area(egui::WindowDrag::Anywhere)
        .collapsible(false)
        .resizable(true)
        .default_width(560.0)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                for (i, name) in [
                    tr(lang, "Repositories", "仓库"),
                    tr(lang, "Behavior", "行为"),
                    tr(lang, "Defaults", "默认值"),
                ]
                .into_iter()
                .enumerate()
                {
                    if ui.selectable_label(*tab == i, name).clicked() {
                        *tab = i;
                    }
                }
            });
            ui.separator();
            egui::ScrollArea::vertical()
                .max_height(320.0)
                .show(ui, |ui| match tab {
                    0 => {
                        ui.label(tr(
                            lang,
                            "Every folder carries its own CVSROOT in CVS/Root. Commands \
                             running in a folder need no setting; this list only feeds the \
                             Checkout and Import windows.",
                            "每个文件夹都在 CVS/Root 中携带自己的 CVSROOT。在文件夹中运行的命令\
                             不需要此项设置；这个列表只供“检出”和“导入”窗口使用。",
                        ));
                        ui.separator();
                        ui.label(tr(lang, "Repositories used before:", "以前使用过的仓库："));
                        if draft.recent_roots.is_empty() {
                            ui.label(
                                egui::RichText::new(tr(lang, "None used yet.", "尚未使用过。"))
                                    .small()
                                    .weak(),
                            );
                        } else {
                            let mut forget = None;
                            for (index, root) in draft.recent_roots.iter().enumerate() {
                                ui.horizontal(|ui| {
                                    wrap::label_in(ui, root, small_monospace(), false);
                                    if ui.small_button(tr(lang, "Forget", "忘记")).clicked() {
                                        forget = Some(index);
                                    }
                                });
                            }
                            if let Some(index) = forget {
                                draft.recent_roots.remove(index);
                            }
                        }
                    }
                    1 => {
                        ui.horizontal(|ui| {
                            ui.label(tr(lang, "Language:", "界面语言："));
                            for option in [Language::En, Language::ZhHans] {
                                ui.selectable_value(language, option, option.label());
                            }
                        });
                        ui.separator();
                        ui.checkbox(
                            &mut draft.quiet,
                            tr(lang, "Quiet output (-q)", "静默输出 (-q)"),
                        );
                        ui.horizontal(|ui| {
                            ui.checkbox(
                                &mut draft.z9,
                                tr(lang, "Compress traffic (-z)", "压缩传输 (-z)"),
                            );
                            ui.add(egui::DragValue::new(&mut draft.z_level).range(1..=9));
                        });
                        ui.checkbox(
                            &mut draft.prune,
                            tr(lang, "Prune empty folders (-P)", "清理空文件夹 (-P)"),
                        );
                        ui.checkbox(
                            &mut draft.checkout_ro,
                            tr(lang, "Check out read-only", "以只读方式检出"),
                        );
                        ui.separator();
                        ui.checkbox(
                            &mut draft.log_debug,
                            tr(
                                lang,
                                "Write detailed diagnostics to the log (restart required)",
                                "将详细诊断信息写入日志（需要重启）",
                            ),
                        );
                    }
                    _ => {
                        ui.label(tr(lang, "Commit message template:", "提交说明模板："));
                        ui.add(
                            egui::TextEdit::multiline(&mut draft.log_template)
                                .desired_rows(3)
                                .desired_width(f32::INFINITY),
                        );
                    }
                });
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button(tr(lang, "Save", "保存")).clicked() {
                    action = Some(DialogAction::SavePrefs);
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
    let Dialog::Preferences {
        draft, language, ..
    } = d
    else {
        return;
    };
    // The draft already holds the last root used; rebuilding it from the old connection
    // fields would overwrite that with a value the user no longer edits.
    let p = *draft;
    app.prefs = p;
    // The Preferences draft may have been open while the file list's filters changed;
    // keep the list's current view instead of restoring the draft's older one.
    app.sync_view_prefs();
    // The chosen language takes effect for this frame and for every stored notice; the
    // choice is written to disk after the rest of the settings so a legacy text file is
    // converted to TOML first.
    app.lang = language;
    let prefs_result = app.prefs.save();
    let language_result = save_language(language);
    let failure = prefs_result
        .and_then(|_| language_result)
        .err()
        .map(|error| error.to_string());
    match failure {
        None => app.notify_success(Notice::tr("Preferences saved", "偏好设置已保存")),
        Some(error) => {
            // The text in the console is a log line, so it is written once in the language
            // current at the moment of failure. The detailed OS error stays verbatim.
            app.runner.lines.push(trf!(
                app.lang,
                "Could not save the settings: {error}",
                "无法保存设置：{error}",
                error = error
            ));
            app.notify_error_console(Notice::tr(
                "Preferences kept for this session only",
                "偏好设置仅在本次运行中保留",
            ));
        }
    }
}
