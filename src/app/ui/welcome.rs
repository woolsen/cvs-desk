//! The start page shown when no folder is open yet. It offers the two ways to get a
//! working copy on screen: open an existing folder, or check one out from a repository.

use crate::app::i18n::{tr, Language};
use crate::app::App;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WelcomeAction {
    OpenFolder,
    Checkout,
}

impl App {
    pub(super) fn ui_welcome(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame) {
        match welcome_controls(ui, self.lang) {
            Some(WelcomeAction::OpenFolder) => self.open_folder(frame),
            Some(WelcomeAction::Checkout) => self.open_checkout_dialog(),
            None => {}
        }
    }
}

/// Draw the start page's text and buttons; the caller performs the chosen action.
fn welcome_controls(ui: &mut egui::Ui, lang: Language) -> Option<WelcomeAction> {
    let mut action = None;
    let top = (ui.available_height() * 0.22).clamp(24.0, 160.0);
    ui.add_space(top);
    ui.vertical_centered(|ui| {
        ui.heading(tr(lang, "No folder open", "尚未打开文件夹"));
        ui.add_space(10.0);
        ui.label(tr(
            lang,
            "Open a CVS working copy, or check out a module from a repository.",
            "打开一个 CVS 工作副本，或从仓库检出模块。",
        ));
        ui.add_space(20.0);
        if ui
            .add_sized(
                [220.0, 30.0],
                egui::Button::new(tr(lang, "Open folder…", "打开文件夹…")),
            )
            .clicked()
        {
            action = Some(WelcomeAction::OpenFolder);
        }
        ui.add_space(8.0);
        if ui
            .add_sized(
                [220.0, 30.0],
                egui::Button::new(tr(lang, "Checkout…", "检出…")),
            )
            .clicked()
        {
            action = Some(WelcomeAction::Checkout);
        }
    });
    action
}

#[cfg(test)]
mod tests {
    use super::*;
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
    fn the_start_page_offers_open_and_checkout_in_both_languages() {
        for (lang, title, open, checkout) in [
            (Language::En, "No folder open", "Open folder…", "Checkout…"),
            (Language::ZhHans, "尚未打开文件夹", "打开文件夹…", "检出…"),
        ] {
            let ctx = egui::Context::default();
            fonts::install(&ctx);
            let mut input = egui::RawInput::default();
            input.screen_rect = Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1020.0, 680.0),
            ));
            let _ = test_run(&ctx, input.clone(), |_ui| {});
            let output = test_run(&ctx, input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let _ = welcome_controls(ui, lang);
                });
            });
            let shown = texts(&output);
            assert!(
                shown.iter().any(|text| text == title),
                "missing title {title:?}: {shown:?}"
            );
            assert!(
                shown.iter().any(|text| text == open),
                "missing open action {open:?}: {shown:?}"
            );
            assert!(
                shown.iter().any(|text| text == checkout),
                "missing checkout action {checkout:?}: {shown:?}"
            );
        }
    }
}
