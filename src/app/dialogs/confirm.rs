//! The confirmation window shared by the actions that delete or discard work.

use cvsdesk::cvs::Cmd;

use super::DialogAction;
use crate::app::i18n::{tr, trf, Language};

/// What a confirmed window runs. The window itself only draws the fields it was given.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum ConfirmAction {
    /// Run this cvs command with the names the window showed.
    Command(Cmd),
    /// Move the names the window showed to the trash.
    Trash,
}

/// How many names the window lists before it only counts the rest.
const SHOWN_NAMES: usize = 12;

/// `counted(1, "file")` is "1 file", `counted(2, "item")` is "2 items".
#[cfg(test)]
pub(crate) fn counted(count: usize, unit: &str) -> String {
    format!("{count} {unit}{}", if count == 1 { "" } else { "s" })
}

pub(crate) fn show(
    ctx: &egui::Context,
    title: &str,
    message: &str,
    confirm_label: &str,
    names: &[String],
    lang: Language,
) -> Option<DialogAction> {
    let mut open = true;
    let mut action = None;
    egui::Window::new(title)
        .open(&mut open)
        .drag_area(egui::WindowDrag::Anywhere)
        .collapsible(false)
        .resizable(false)
        .default_width(440.0)
        .show(ctx, |ui| {
            ui.label(message);
            ui.separator();
            for name in names.iter().take(SHOWN_NAMES) {
                ui.label(egui::RichText::new(name).monospace().small());
            }
            if names.len() > SHOWN_NAMES {
                let more = names.len() - SHOWN_NAMES;
                ui.label(
                    egui::RichText::new(trf!(
                        lang,
                        "… and {more} more",
                        "……以及另外 {more} 项",
                        more = more
                    ))
                    .small()
                    .weak(),
                );
            }
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button(tr(lang, "Cancel", "取消")).clicked() {
                    action = Some(DialogAction::Close);
                }
                let confirm = egui::Button::new(
                    egui::RichText::new(confirm_label).color(egui::Color32::from_rgb(170, 30, 30)),
                );
                if ui.add(confirm).clicked() {
                    action = Some(DialogAction::ConfirmRun);
                }
            });
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                action = Some(DialogAction::Close);
            }
        });
    if !open {
        action = Some(DialogAction::Close);
    }
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::ui::{fonts, test_run};

    fn test_ctx() -> egui::Context {
        let ctx = egui::Context::default();
        fonts::install(&ctx);
        ctx
    }

    fn window_input(events: Vec<egui::Event>) -> egui::RawInput {
        let mut input = egui::RawInput::default();
        input.screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(800.0, 600.0),
        ));
        input.events = events;
        input
    }

    struct View<'a> {
        title: &'a str,
        message: &'a str,
        confirm_label: &'a str,
        names: &'a [String],
    }

    fn run(
        ctx: &egui::Context,
        view: &View<'_>,
        events: Vec<egui::Event>,
    ) -> (egui::FullOutput, Option<DialogAction>) {
        let mut action = None;
        let output = test_run(ctx, window_input(events), |_ui| {
            action = show(
                ctx,
                view.title,
                view.message,
                view.confirm_label,
                view.names,
                Language::En,
            );
        });
        (output, action)
    }

    fn primary(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        }
    }

    fn collect_text_shapes(shape: &egui::Shape, out: &mut Vec<(String, egui::Pos2)>) {
        match shape {
            egui::Shape::Text(text) => out.push((text.galley.text().to_owned(), text.pos)),
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect_text_shapes(shape, out);
                }
            }
            _ => {}
        }
    }

    fn output_texts(output: &egui::FullOutput) -> Vec<(String, egui::Pos2)> {
        let mut found = Vec::new();
        for clipped in &output.shapes {
            collect_text_shapes(&clipped.shape, &mut found);
        }
        found
    }

    fn text_pos(output: &egui::FullOutput, needle: &str) -> Option<egui::Pos2> {
        output_texts(output)
            .into_iter()
            .rev()
            .find(|(text, _)| text == needle)
            .map(|(_, pos)| pos)
    }

    fn click(
        ctx: &egui::Context,
        view: &View<'_>,
        first: &egui::FullOutput,
        label: &str,
    ) -> Option<DialogAction> {
        let at = text_pos(first, label).expect("the button is on screen") + egui::vec2(6.0, 6.0);
        let _ = run(ctx, view, vec![egui::Event::PointerMoved(at)]);
        let _ = run(
            ctx,
            view,
            vec![egui::Event::PointerMoved(at), primary(at, true)],
        );
        let (_, action) = run(
            ctx,
            view,
            vec![egui::Event::PointerMoved(at), primary(at, false)],
        );
        action
    }

    #[test]
    fn the_window_names_every_file_and_confirms() {
        let ctx = test_ctx();
        let names = vec!["gone.txt".to_string(), "old-folder".to_string()];
        let view = View {
            title: "Move 2 items to the Trash?",
            message: "These files and folders will be moved to the Windows Trash.",
            confirm_label: "Move to Trash",
            names: &names,
        };

        // A window measures its content on the first pass and paints it on the next.
        let _ = run(&ctx, &view, Vec::new());
        let (first, action) = run(&ctx, &view, Vec::new());
        assert!(action.is_none(), "nothing happens before a click");
        let texts: Vec<String> = output_texts(&first)
            .into_iter()
            .map(|(text, _)| text)
            .collect();
        assert!(
            texts
                .iter()
                .any(|text| text == "Move 2 items to the Trash?"),
            "{texts:?}"
        );
        assert!(texts.iter().any(|text| text == "gone.txt"), "{texts:?}");
        assert!(texts.iter().any(|text| text == "old-folder"), "{texts:?}");
        assert!(
            texts.iter().any(|text| text == "Move to Trash"),
            "{texts:?}"
        );

        assert_eq!(
            click(&ctx, &view, &first, "Move to Trash"),
            Some(DialogAction::ConfirmRun)
        );
    }

    #[test]
    fn cancel_closes_without_running() {
        let ctx = test_ctx();
        let names = vec!["alpha.txt".to_string()];
        let view = View {
            title: "Remove 1 file?",
            message: "cvs will delete these files.",
            confirm_label: "Remove",
            names: &names,
        };

        let _ = run(&ctx, &view, Vec::new());
        let (first, _) = run(&ctx, &view, Vec::new());

        assert_eq!(
            click(&ctx, &view, &first, "Cancel"),
            Some(DialogAction::Close)
        );
    }

    #[test]
    fn a_counted_label_uses_the_plural_only_above_one() {
        assert_eq!(counted(1, "file"), "1 file");
        assert_eq!(counted(2, "file"), "2 files");
        assert_eq!(counted(1, "item"), "1 item");
        assert_eq!(counted(3, "item"), "3 items");
    }
}
