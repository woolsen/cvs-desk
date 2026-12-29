//! About: what this tool is, its version and its license.

use cvsdesk::entries::State;

use super::DialogAction;
use crate::app::i18n::{state_label, tr, trf, Language};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const COPYRIGHT: &str = "Copyright (C) 2026 woolsen";
const LICENSE: &str = "GNU AGPL v3.0 only:";
const LICENSE_URL: &str = "https://www.gnu.org/licenses/agpl-3.0.html";

/// How the list decides each state. It lives here because the State column only names a
/// state; these rules are reference material, not something a task view needs.
const STATE_RULES: &[(State, &str, &str)] = &[
    (
        State::Unchanged,
        "file time equals the time recorded in CVS/Entries",
        "文件时间与 CVS/Entries 中记录的时间相同",
    ),
    (State::Modified, "the two times differ", "两个时间不相同"),
    (
        State::Added,
        "revision recorded as 0 (added, never committed)",
        "记录的修订版本为 0（已添加，但尚未提交）",
    ),
    (
        State::Removed,
        "revision recorded as -1",
        "记录的修订版本为 -1",
    ),
    (
        State::NeedsPatch,
        "the recorded date begins with '/' (already patched)",
        "记录的日期以“/”开头（已经打过补丁）",
    ),
    (
        State::Conflict,
        "the recorded date says 'Result of merge'",
        "记录的日期为“Result of merge”",
    ),
    (
        State::Missing,
        "CVS/Entries names a file that is not on disk",
        "CVS/Entries 中有记录，但磁盘上不存在该文件",
    ),
    (
        State::Unknown,
        "a file on disk that CVS/Entries does not name",
        "磁盘上存在该文件，但 CVS/Entries 中没有记录",
    ),
];

pub(super) fn show(ctx: &egui::Context, lang: Language) -> Option<DialogAction> {
    let mut open = true;
    let mut action = None;
    egui::Window::new(tr(lang, "About", "关于"))
        .open(&mut open)
        .drag_area(egui::WindowDrag::Anywhere)
        .collapsible(false)
        .resizable(false)
        .default_width(420.0)
        .show(ctx, |ui| {
            ui.label(egui::RichText::new("CVS Desk").strong());
            ui.label(trf!(
                lang,
                "Version {version}",
                "版本 {version}",
                version = VERSION
            ));
            ui.label(tr(
                lang,
                "A desktop front end for CVS (version control).",
                "CVS（版本控制系统）的桌面客户端。",
            ));
            ui.label(COPYRIGHT);
            ui.horizontal_wrapped(|ui| {
                ui.label(tr(lang, LICENSE, "许可证：仅限 GNU AGPL v3.0："));
                ui.hyperlink_to(tr(lang, "View license", "查看许可证"), LICENSE_URL);
            });
            ui.separator();
            ui.label(egui::RichText::new(tr(lang, "File states", "文件状态")).strong());
            ui.label(
                egui::RichText::new(tr(
                    lang,
                    "The list's State column follows these rules:",
                    "列表中的“状态”列遵循以下规则：",
                ))
                .small()
                .weak(),
            );
            for (state, en, zh) in STATE_RULES {
                let rule = tr(lang, en, zh);
                let state = state_label(*state, lang);
                ui.label(egui::RichText::new(format!("{state} — {rule}")).small());
            }
            ui.separator();
            if ui.button(tr(lang, "Close", "关闭")).clicked() {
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
}
