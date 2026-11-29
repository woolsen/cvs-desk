//! About: what this tool is, its version and its license.

use super::DialogAction;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const COPYRIGHT: &str = "Copyright (C) 2026 woolsen";
const LICENSE: &str = "GNU AGPL v3.0 only:";
const LICENSE_URL: &str = "https://www.gnu.org/licenses/agpl-3.0.html";

/// How the list decides each state. It lives here because the State column only names a
/// state; these rules are reference material, not something a task view needs.
const STATE_RULES: &[(&str, &str)] = &[
    (
        "Up-to-date",
        "file time equals the time recorded in CVS/Entries",
    ),
    ("Locally Modified", "the two times differ"),
    (
        "Locally Added",
        "revision recorded as 0 (added, never committed)",
    ),
    ("Locally Removed", "revision recorded as -1"),
    (
        "Needs Patch",
        "the recorded date begins with '/' (already patched)",
    ),
    (
        "Unresolved Conflict",
        "the recorded date says 'Result of merge'",
    ),
    (
        "Missing locally",
        "CVS/Entries names a file that is not on disk",
    ),
    ("Untracked", "a file on disk that CVS/Entries does not name"),
];

pub(super) fn show(ctx: &egui::Context) -> Option<DialogAction> {
    let mut open = true;
    let mut action = None;
    egui::Window::new("About")
        .open(&mut open)
        .drag_area(egui::WindowDrag::Anywhere)
        .collapsible(false)
        .resizable(false)
        .default_width(420.0)
        .show(ctx, |ui| {
            ui.label(egui::RichText::new("CVS Desk").strong());
            ui.label(format!("Version {}", VERSION));
            ui.label("A desktop front end for CVS (version control).");
            ui.label(COPYRIGHT);
            ui.horizontal_wrapped(|ui| {
                ui.label(LICENSE);
                ui.hyperlink_to("View license", LICENSE_URL);
            });
            ui.separator();
            ui.label(egui::RichText::new("File states").strong());
            ui.label(
                egui::RichText::new("The list's State column follows these rules:")
                    .small()
                    .weak(),
            );
            for (state, rule) in STATE_RULES {
                ui.label(egui::RichText::new(format!("{state} — {rule}")).small());
            }
            ui.separator();
            if ui.button("Close").clicked() {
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

    #[test]
    fn the_about_box_carries_the_license_notice() {
        assert!(COPYRIGHT.contains("woolsen"));
        assert!(LICENSE.contains("AGPL"));
        assert!(LICENSE_URL.contains("agpl-3.0"));
    }

    #[test]
    fn the_about_box_carries_a_version() {
        assert!(VERSION.split('.').count() >= 2);
    }

    #[test]
    fn the_about_box_explains_each_file_state() {
        assert_eq!(STATE_RULES.len(), 8);
        for (state, rule) in STATE_RULES {
            assert!(!state.is_empty() && !rule.is_empty());
        }
        assert!(STATE_RULES.iter().any(|(state, _)| *state == "Needs Patch"));
    }
}
