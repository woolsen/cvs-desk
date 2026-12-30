//! The status bar: the counts and the working copy's root.

use egui_remixicon::icons;

use crate::app::dialogs::credentials;
use crate::app::i18n::{state_label, tr, trf, Language};
use crate::app::{App, RemoteState};

use super::{fonts, state_color};

/// The status bar's root label shows the CVSROOT; its tooltip also names the repository
/// folder inside it, which no other part of the window shows.
fn root_hover(root: &str, repository: &str, lang: Language) -> String {
    if repository.trim().is_empty() {
        trf!(lang, "CVSROOT: {root}", "CVSROOT：{root}", root = root)
    } else {
        trf!(
            lang,
            "CVSROOT: {root}\nRepository: {repository}",
            "CVSROOT：{root}\n仓库：{repository}",
            root = root,
            repository = repository
        )
    }
}

impl App {
    pub(super) fn ui_status_bar(&mut self, ui: &mut egui::Ui) {
        let lang = self.lang;
        // The status bar is drawn before the central panel, so it must make the view
        // order current itself; otherwise the first frame after a read shows the old
        // count.
        self.ensure_order();
        self.refresh_credentials();
        let mut stop_remote = false;
        let mut open_credentials = false;
        egui::Panel::bottom("status").show(ui, |ui| {
            if !self.has_folder {
                ui.label(egui::RichText::new(tr(lang, "No folder open", "尚未打开文件夹")).weak());
                return;
            }
            ui.horizontal(|ui| {
                if self.loading.is_some() {
                    ui.label(
                        egui::RichText::new(tr(lang, "Reading folder…", "正在读取文件夹…")).weak(),
                    );
                } else {
                    let shown = self.order.len();
                    let total = self.rows.len();
                    ui.label(
                        egui::RichText::new(trf!(
                            lang,
                            "Showing {shown} of {total}",
                            "显示 {shown} 项，共 {total} 项",
                            shown = shown,
                            total = total
                        ))
                        .weak(),
                    );
                    ui.separator();
                    ui.label(egui::RichText::new(self.remote_status_label(lang)).weak())
                        .on_hover_text(tr(
                            lang,
                            "Repository names are read from the server and kept for reuse. The \
                         open folder's files are read first, then its direct subfolders are \
                         listed. Refresh server list reads both again.",
                            "仓库名称从服务器读取并缓存以便复用。先读取当前文件夹的文件，再列出其\
                         直接子文件夹。“刷新服务器列表”会重新读取这两部分。",
                        ));
                    if self.remote_state == RemoteState::Loading
                        && ui
                            .small_button(tr(lang, "Stop", "停止"))
                            .on_hover_text(tr(
                                lang,
                                "Stop reading the server folder list",
                                "停止读取服务器文件夹列表",
                            ))
                            .clicked()
                    {
                        stop_remote = true;
                    }
                    ui.separator();
                    let counts = &self.counts;
                    if counts.is_empty() {
                        ui.label(
                            egui::RichText::new(tr(lang, "No local changes", "没有本地改动"))
                                .weak(),
                        );
                    } else {
                        for (s, n) in counts {
                            let label = state_label(*s, lang);
                            ui.label(
                                egui::RichText::new(trf!(
                                    lang,
                                    "{label}: {count}",
                                    "{label}：{count}",
                                    label = label,
                                    count = n
                                ))
                                .color(state_color(*s)),
                            );
                        }
                    }
                }
                let hidden = self.filters.filtering(lang);
                if !hidden.is_empty() {
                    ui.separator();
                    let hidden = hidden.join(tr(lang, ", ", "、"));
                    ui.label(
                        egui::RichText::new(trf!(
                            lang,
                            "hidden: {hidden}",
                            "已隐藏：{hidden}",
                            hidden = hidden
                        ))
                        .weak(),
                    )
                    .on_hover_text(tr(
                        lang,
                        "Hidden by the current view, the Show menu or the scope bar.",
                        "因当前视图、“显示”菜单或视图范围栏而被隐藏。",
                    ));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if !self.root.is_empty() {
                        let hover = root_hover(&self.root, &self.repository, lang);
                        ui.add(egui::Label::new(egui::RichText::new(&self.root).weak()).truncate())
                            .on_hover_text(hover);
                        if self.root_is_pserver() {
                            let key = ui
                                .add(
                                    egui::Button::new(
                                        egui::RichText::new(icons::KEY_LINE)
                                            .font(fonts::icon_font(15.0)),
                                    )
                                    .frame(false)
                                    .min_size(egui::vec2(22.0, 20.0)),
                                )
                                .on_hover_text(tr(
                                    lang,
                                    "Credentials for this working copy",
                                    "此工作副本的凭据",
                                ));
                            if !self.credentials_saved {
                                ui.painter().circle_filled(
                                    key.rect.right_top() + egui::vec2(-5.0, 5.0),
                                    2.5,
                                    egui::Color32::from_rgb(196, 122, 10),
                                );
                            }
                            if key.clicked() {
                                open_credentials = true;
                            }
                        }
                    } else if self.loading.is_none() {
                        ui.label(
                            egui::RichText::new(tr(
                                lang,
                                "Not a CVS working copy",
                                "不是 CVS 工作副本",
                            ))
                            .weak(),
                        );
                    }
                });
            });
        });
        if stop_remote {
            self.stop_remote_listing();
        }
        if open_credentials {
            credentials::open_current(self);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::root_hover;
    use crate::app::i18n::Language;
    use crate::app::tests::app_without_folder;
    use crate::app::ui::{fonts, test_run};

    fn texts(output: &egui::FullOutput) -> Vec<String> {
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
        let mut out = Vec::new();
        for clipped in &output.shapes {
            collect(&clipped.shape, &mut out);
        }
        out
    }

    #[test]
    fn the_status_bar_says_no_folder_is_open() {
        let ctx = egui::Context::default();
        fonts::install(&ctx);
        let mut app = app_without_folder();
        let _ = test_run(&ctx, Default::default(), |_| {});
        let output = test_run(&ctx, Default::default(), |ui| app.ui_status_bar(ui));
        let shown = texts(&output);
        assert!(
            shown.iter().any(|text| text == "No folder open"),
            "{shown:?}"
        );
        assert!(
            !shown.iter().any(|text| text == "Not a CVS working copy"),
            "an empty start is not a non-CVS folder: {shown:?}"
        );
    }

    #[test]
    fn the_root_tooltip_names_the_repository_when_there_is_one() {
        assert_eq!(
            root_hover(":pserver:ann@host:/repo", "", Language::En),
            "CVSROOT: :pserver:ann@host:/repo"
        );
        assert_eq!(
            root_hover(
                ":pserver:ann@host:/repo",
                "sampleproj/scripts",
                Language::En
            ),
            "CVSROOT: :pserver:ann@host:/repo\nRepository: sampleproj/scripts"
        );
    }

    #[test]
    fn the_root_tooltip_is_translated_in_chinese() {
        assert_eq!(
            root_hover(
                ":pserver:ann@host:/repo",
                "sampleproj/scripts",
                Language::ZhHans
            ),
            "CVSROOT：:pserver:ann@host:/repo\n仓库：sampleproj/scripts"
        );
    }
}
