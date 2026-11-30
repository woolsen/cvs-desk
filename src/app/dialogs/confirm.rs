//! Confirmation for the actions that delete or discard work.

use cvsdesk::cvs::Cmd;

use super::{Dialog, DialogAction};
use crate::app::App;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ConfirmKind {
    Remove,
    Trash,
    Unedit,
}

pub(crate) struct ConfirmState {
    pub(crate) kind: ConfirmKind,
    pub(crate) names: Vec<String>,
}

impl ConfirmState {
    pub(crate) fn new(kind: ConfirmKind, names: Vec<String>) -> Self {
        Self { kind, names }
    }

    fn count(&self) -> String {
        let unit = match self.kind {
            ConfirmKind::Trash => "item",
            _ => "file",
        };
        let count = self.names.len();
        format!("{count} {unit}{}", if count == 1 { "" } else { "s" })
    }

    pub(crate) fn title(&self) -> String {
        match self.kind {
            ConfirmKind::Remove => format!("Remove {}?", self.count()),
            ConfirmKind::Trash => format!("Move {} to the Trash?", self.count()),
            ConfirmKind::Unedit => format!("Discard local edits to {}?", self.count()),
        }
    }

    pub(crate) fn message(&self) -> &'static str {
        match self.kind {
            ConfirmKind::Remove => {
                "cvs will delete these files from the working copy and mark them as removed. Commit the removal to tell the server."
            }
            ConfirmKind::Trash => {
                "These files and folders will be moved to the Windows Trash. You can restore them from there until the Trash is emptied."
            }
            ConfirmKind::Unedit => {
                "Local changes to these files will be discarded and they will stop being marked as edited. This cannot be undone."
            }
        }
    }

    pub(crate) fn confirm_label(&self) -> &'static str {
        match self.kind {
            ConfirmKind::Remove => "Remove",
            ConfirmKind::Trash => "Move to Trash",
            ConfirmKind::Unedit => "Unedit",
        }
    }
}

/// How many names the window lists before it only counts the rest.
const SHOWN_NAMES: usize = 12;

pub(crate) fn show(ctx: &egui::Context, state: &ConfirmState) -> Option<DialogAction> {
    let mut open = true;
    let mut action = None;
    egui::Window::new(state.title())
        .open(&mut open)
        .drag_area(egui::WindowDrag::Anywhere)
        .collapsible(false)
        .resizable(false)
        .default_width(440.0)
        .show(ctx, |ui| {
            ui.label(state.message());
            ui.separator();
            for name in state.names.iter().take(SHOWN_NAMES) {
                ui.label(egui::RichText::new(name).monospace().small());
            }
            if state.names.len() > SHOWN_NAMES {
                ui.label(
                    egui::RichText::new(format!("… and {} more", state.names.len() - SHOWN_NAMES))
                        .small()
                        .weak(),
                );
            }
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() {
                    action = Some(DialogAction::Close);
                }
                let confirm = egui::Button::new(
                    egui::RichText::new(state.confirm_label())
                        .color(egui::Color32::from_rgb(170, 30, 30)),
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

pub(crate) fn apply(app: &mut App, dialog: Dialog) {
    let Dialog::Confirm(state) = dialog else {
        return;
    };
    match state.kind {
        ConfirmKind::Remove => app.cvs_command_names(Cmd::Remove, state.names),
        ConfirmKind::Unedit => app.cvs_command_names(Cmd::Unedit, state.names),
        ConfirmKind::Trash => app.trash_names(state.names),
    }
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

    fn run(
        ctx: &egui::Context,
        state: &ConfirmState,
        events: Vec<egui::Event>,
    ) -> (egui::FullOutput, Option<DialogAction>) {
        let mut action = None;
        let output = test_run(ctx, window_input(events), |_ui| {
            action = show(ctx, state);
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
        state: &ConfirmState,
        first: &egui::FullOutput,
        label: &str,
    ) -> Option<DialogAction> {
        let at = text_pos(first, label).expect("the button is on screen") + egui::vec2(6.0, 6.0);
        let _ = run(ctx, state, vec![egui::Event::PointerMoved(at)]);
        let _ = run(
            ctx,
            state,
            vec![egui::Event::PointerMoved(at), primary(at, true)],
        );
        let (_, action) = run(
            ctx,
            state,
            vec![egui::Event::PointerMoved(at), primary(at, false)],
        );
        action
    }

    #[test]
    fn the_window_names_every_file_and_confirms() {
        let ctx = test_ctx();
        let state = ConfirmState::new(
            ConfirmKind::Trash,
            vec!["gone.txt".into(), "old-folder".into()],
        );

        // A window measures its content on the first pass and paints it on the next.
        let _ = run(&ctx, &state, Vec::new());
        let (first, action) = run(&ctx, &state, Vec::new());
        assert!(action.is_none(), "nothing happens before a click");
        let texts: Vec<String> = output_texts(&first)
            .into_iter()
            .map(|(text, _)| text)
            .collect();
        assert!(texts.iter().any(|text| text == "gone.txt"), "{texts:?}");
        assert!(texts.iter().any(|text| text == "old-folder"), "{texts:?}");
        assert!(
            texts.iter().any(|text| text == "Move to Trash"),
            "{texts:?}"
        );

        assert_eq!(
            click(&ctx, &state, &first, "Move to Trash"),
            Some(DialogAction::ConfirmRun)
        );
    }

    #[test]
    fn cancel_closes_without_running() {
        let ctx = test_ctx();
        let state = ConfirmState::new(ConfirmKind::Remove, vec!["alpha.txt".into()]);

        let _ = run(&ctx, &state, Vec::new());
        let (first, _) = run(&ctx, &state, Vec::new());

        assert_eq!(
            click(&ctx, &state, &first, "Cancel"),
            Some(DialogAction::Close)
        );
    }

    #[test]
    fn each_kind_names_the_work_and_its_consequence() {
        let remove = ConfirmState::new(ConfirmKind::Remove, vec!["a".into(), "b".into()]);
        assert_eq!(remove.title(), "Remove 2 files?");
        assert!(remove.message().contains("removed"));
        assert_eq!(remove.confirm_label(), "Remove");

        let trash = ConfirmState::new(ConfirmKind::Trash, vec!["a".into()]);
        assert_eq!(trash.title(), "Move 1 item to the Trash?");
        assert!(trash.message().contains("Trash"));
        assert_eq!(trash.confirm_label(), "Move to Trash");

        let unedit = ConfirmState::new(ConfirmKind::Unedit, vec!["a".into()]);
        assert_eq!(unedit.title(), "Discard local edits to 1 file?");
        assert!(unedit.message().contains("discarded"));
        assert_eq!(unedit.confirm_label(), "Unedit");
    }
}
