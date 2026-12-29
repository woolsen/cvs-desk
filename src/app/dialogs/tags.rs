//! The Tags window: the tags of the selected files or the current folder, with one place
//! to create one and one place to delete one. The CVS switches stay behind the buttons.
//! Picking a tag reads only that tag's log, enough to show the revision, its author, its
//! time and its message under the list.

use cvsdesk::cvs::{Cmd, CommandRequest};
use cvsdesk::tags::{self, TagDetail, TagInfo};

use super::{Dialog, DialogAction};
use crate::app::i18n::{tr, trf, Language};
use crate::app::ui::files::{
    HEADER_BG, HEADER_LINE, HEADER_RULE, HEADER_TEXT, ROW_HOVER_BG, ROW_SELECTED_BG,
};
use crate::app::ui::{typography, wrap};
use crate::app::{App, OutputKind, TagWait};

const ERROR: egui::Color32 = egui::Color32::from_rgb(180, 60, 60);

/// How tall the tag list grows before it scrolls.
const LIST_H: f32 = 230.0;
/// The two fixed columns after the name. The name takes whatever is left.
const TYPE_W: f32 = 70.0;
const REVISION_W: f32 = 96.0;
/// How far a cell's text sits from its column boundary, clear of the heading's rule.
const COLUMN_GAP: f32 = 8.0;
const NAME_INSET: f32 = 6.0;
/// The name keeps at least this much room, so the fixed columns never squeeze it out.
const MIN_NAME_W: f32 = 80.0;

const NAME_TEXT: egui::Color32 = egui::Color32::from_gray(38);
const REVISION_TEXT: egui::Color32 = egui::Color32::from_gray(60);
const DATE_TEXT: egui::Color32 = egui::Color32::from_gray(74);
const MUTED: egui::Color32 = egui::Color32::from_gray(110);
const DOT: egui::Color32 = egui::Color32::from_gray(150);
/// Branch rows carry the same muted indigo as the file list's sticky-tag glyph.
const BRANCH: egui::Color32 = egui::Color32::from_rgb(90, 90, 120);

/// What the window is showing and what the user has typed or selected.
pub(crate) struct TagsState {
    /// The files or folders the window acts on; empty means the current folder.
    pub(crate) scope: Vec<String>,
    pub(crate) scope_label: String,
    pub(crate) tags: Vec<TagInfo>,
    pub(crate) name: String,
    pub(crate) branch: bool,
    pub(crate) selected: Option<String>,
    /// The tag waiting for the inline "Delete?" confirmation.
    pub(crate) confirm: Option<String>,
    /// The change the selected tag points at, read from its `cvs log -r<tag>` reply.
    pub(crate) detail: Option<TagDetail>,
    pub(crate) detail_loading: bool,
    /// Why the selected tag's details could not be read; empty when there is no error.
    pub(crate) detail_error: String,
    pub(crate) loading: bool,
    /// True until the name field has been given the keyboard on the first frame.
    pub(crate) focus_name: bool,
    pub(crate) error: String,
}

impl TagsState {
    pub(crate) fn loading(scope: Vec<String>, scope_label: String) -> Self {
        Self {
            scope,
            scope_label,
            tags: Vec::new(),
            name: String::new(),
            branch: false,
            selected: None,
            confirm: None,
            detail: None,
            detail_loading: false,
            detail_error: String::new(),
            loading: true,
            focus_name: true,
            error: String::new(),
        }
    }
}

pub(super) fn show(
    ctx: &egui::Context,
    state: &mut TagsState,
    busy: bool,
    has_cvs: bool,
    lang: Language,
) -> Option<DialogAction> {
    let mut open = true;
    let mut action = None;
    egui::Window::new(tr(lang, "Tags", "标签"))
        .open(&mut open)
        .drag_area(egui::WindowDrag::Anywhere)
        .collapsible(false)
        .resizable(true)
        .default_width(580.0)
        .show(ctx, |ui| {
            let scope = trf!(
                lang,
                "Scope: {scope}",
                "范围：{scope}",
                scope = state.scope_label
            );
            wrap::label_in(ui, &scope, typography::small(), true);
            ui.add_space(4.0);

            // The name can be typed while the list is still being read; only the button
            // that starts a second cvs command waits for the query to finish.
            let form_enabled = has_cvs;
            ui.add_enabled_ui(form_enabled, |ui| {
                ui.horizontal(|ui| {
                    ui.label(tr(lang, "Tag name:", "标签名称："));
                    let response = ui.add(
                        egui::TextEdit::singleline(&mut state.name)
                            .hint_text("Release_1_0")
                            .desired_width(260.0),
                    );
                    if form_enabled && state.focus_name {
                        state.focus_name = false;
                        ui.memory_mut(|m| m.request_focus(response.id));
                    }
                    let name = state.name.trim();
                    let problem = if name.is_empty() {
                        None
                    } else {
                        tag_name_problem(name, lang)
                    };
                    let exists = !name.is_empty() && state.tags.iter().any(|tag| tag.name == name);
                    let can_create = !busy && !name.is_empty() && problem.is_none() && !exists;
                    if ui
                        .add_enabled(
                            can_create,
                            egui::Button::new(tr(lang, "Create tag", "创建标签")),
                        )
                        .clicked()
                    {
                        action = Some(DialogAction::TagsCreate);
                    }
                });
                ui.checkbox(
                    &mut state.branch,
                    tr(lang, "Create as branch", "创建为分支"),
                );
                if let Some(problem) =
                    tag_name_problem(&state.name, lang).filter(|_| !state.name.trim().is_empty())
                {
                    ui.colored_label(ERROR, problem);
                } else if !state.name.trim().is_empty()
                    && state.tags.iter().any(|tag| tag.name == state.name.trim())
                {
                    ui.colored_label(
                        ERROR,
                        tr(
                            lang,
                            "A tag with this name already exists",
                            "已存在同名标签",
                        ),
                    );
                }
            });
            if !has_cvs {
                ui.colored_label(
                    ERROR,
                    tr(
                        lang,
                        "This folder is not a CVS working copy.",
                        "此文件夹不是 CVS 工作副本。",
                    ),
                );
            }

            ui.separator();
            if state.loading {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(tr(lang, "Reading tags…", "正在读取标签…"));
                });
            } else if !state.error.is_empty() {
                ui.colored_label(ERROR, &state.error);
                if ui
                    .add_enabled(!busy, egui::Button::new(tr(lang, "Retry", "重试")))
                    .clicked()
                {
                    action = Some(DialogAction::TagsRetry);
                }
            }

            let mut picked = None;
            if !state.tags.is_empty() {
                picked = list(ui, state, lang);
                details(ui, state, lang);
            } else if !state.loading && state.error.is_empty() {
                ui.label(
                    egui::RichText::new(tr(
                        lang,
                        "No tags in this scope yet.",
                        "此范围内还没有标签。",
                    ))
                    .weak(),
                );
            }
            if let Some(name) = picked {
                if select(state, name) && action.is_none() {
                    action = Some(DialogAction::TagsDetail);
                }
            }

            ui.separator();
            ui.horizontal(|ui| {
                if let Some(name) = state.confirm.clone() {
                    ui.label(trf!(
                        lang,
                        "Delete tag {name}?",
                        "要删除标签 {name} 吗？",
                        name = name
                    ));
                    if ui
                        .add_enabled(
                            !busy && has_cvs,
                            egui::Button::new(tr(lang, "Delete", "删除")),
                        )
                        .clicked()
                    {
                        action = Some(DialogAction::TagsDelete);
                    }
                    if ui.button(tr(lang, "Cancel", "取消")).clicked() {
                        state.confirm = None;
                    }
                } else {
                    let can_delete = state.selected.is_some() && !busy && has_cvs;
                    if ui
                        .add_enabled(
                            can_delete,
                            egui::Button::new(tr(lang, "Delete tag…", "删除标签…")),
                        )
                        .clicked()
                    {
                        state.confirm = state.selected.clone();
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(tr(lang, "Close", "关闭")).clicked() {
                            action = Some(DialogAction::Close);
                        }
                    });
                }
            });
        });
    if !open {
        action = Some(DialogAction::Close);
    }
    action
}

/// The band and the three text columns, measured from the row's left edge.
struct Columns {
    name_w: f32,
    type_x: f32,
    revision_x: f32,
}

impl Columns {
    fn for_width(width: f32) -> Self {
        let name_w = (width - NAME_INSET - TYPE_W - REVISION_W).max(MIN_NAME_W);
        let type_x = NAME_INSET + name_w;
        Self {
            name_w,
            type_x,
            revision_x: type_x + TYPE_W,
        }
    }
}

/// Take a picked row. The answer says whether its details must be read: a moved selection
/// drops the old details, and a row whose read failed can try again. A second click on the
/// row that already shows its details keeps them and starts no command.
fn select(state: &mut TagsState, name: String) -> bool {
    let changed = state.selected.as_deref() != Some(name.as_str());
    state.selected = Some(name);
    state.confirm = None;
    if changed {
        state.detail = None;
        state.detail_error.clear();
        state.detail_loading = false;
    }
    changed || (state.detail.is_none() && !state.detail_loading)
}

/// One full-width row per tag. The band, not the text, is the hit target, so a click
/// anywhere on the line selects the tag the way the file list does.
fn list(ui: &mut egui::Ui, state: &TagsState, lang: Language) -> Option<String> {
    let width = ui.available_width();
    heading(ui, width, lang);
    let mut picked = None;
    egui::ScrollArea::vertical()
        .id_salt("tags_list")
        .max_height(LIST_H)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            // Rows sit flush, so a selected line reads as one band instead of a stack of
            // padded cells; the row's own height carries the spacing.
            ui.spacing_mut().item_spacing.y = 0.0;
            for tag in &state.tags {
                let selected = state.selected.as_deref() == Some(tag.name.as_str());
                if row(ui, tag, selected, lang).clicked() {
                    picked = Some(tag.name.clone());
                }
            }
        });
    picked
}

/// The heading band, painted from the same column geometry as the rows and the same
/// colors as the file list's heading.
fn heading(ui: &mut egui::Ui, width: f32, lang: Language) {
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(width, typography::LIST_HEADER_H),
        egui::Sense::hover(),
    );
    let columns = Columns::for_width(width);
    let body = egui::TextStyle::Body.resolve(ui.style());
    let painter = ui.painter();
    painter.rect_filled(rect, 0.0, HEADER_BG);
    painter.hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        egui::Stroke::new(1.0_f32, HEADER_LINE),
    );
    for x in [columns.type_x, columns.revision_x] {
        painter.vline(
            rect.left() + x,
            rect.y_range().shrink(3.0),
            egui::Stroke::new(1.0_f32, HEADER_RULE),
        );
    }
    for (label, x) in [
        (tr(lang, "Name", "名称"), NAME_INSET),
        (tr(lang, "Type", "类型"), columns.type_x + COLUMN_GAP),
        (
            tr(lang, "Revision", "修订版本"),
            columns.revision_x + COLUMN_GAP,
        ),
    ] {
        painter.text(
            egui::pos2(rect.left() + x, rect.center().y),
            egui::Align2::LEFT_CENTER,
            label,
            body.clone(),
            HEADER_TEXT,
        );
    }
}

/// One tag line: full-width selected or hovered band, then the name, kind and revision.
fn row(ui: &mut egui::Ui, tag: &TagInfo, selected: bool, lang: Language) -> egui::Response {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(width, typography::LIST_ROW_H),
        egui::Sense::click(),
    );
    let background = if selected {
        ROW_SELECTED_BG
    } else if response.hovered() {
        ROW_HOVER_BG
    } else {
        egui::Color32::TRANSPARENT
    };
    let columns = Columns::for_width(rect.width());
    let body = egui::TextStyle::Body.resolve(ui.style());
    let painter = ui.painter();
    painter.rect_filled(rect, 0.0, background);
    cell(
        painter,
        &body,
        rect,
        NAME_INSET,
        columns.name_w - NAME_INSET - 2.0,
        &tag.name,
        NAME_TEXT,
    );
    cell(
        painter,
        &body,
        rect,
        columns.type_x + COLUMN_GAP,
        TYPE_W - COLUMN_GAP,
        if tag.branch {
            tr(lang, "branch", "分支")
        } else {
            tr(lang, "tag", "标签")
        },
        if tag.branch { BRANCH } else { MUTED },
    );
    cell(
        painter,
        &body,
        rect,
        columns.revision_x + COLUMN_GAP,
        REVISION_W - COLUMN_GAP,
        tag.revision_label(),
        REVISION_TEXT,
    );
    response.on_hover_text(trf!(
        lang,
        "{name}\nClick to see the revision, author and date",
        "{name}\n点击查看修订版本、作者和日期",
        name = tag.name
    ))
}

/// Paint one cell, cut to its column so a long name cannot push the revisions aside.
fn cell(
    painter: &egui::Painter,
    font: &egui::FontId,
    row: egui::Rect,
    x: f32,
    width: f32,
    text: &str,
    color: egui::Color32,
) {
    let cell = font.size / 2.0;
    let left = row.left() + x;
    let clip = egui::Rect::from_min_size(
        egui::pos2(left, row.top()),
        egui::vec2(width.max(1.0), row.height()),
    );
    let shown = cvsdesk::util::truncate_columns(text, (width / cell) as usize);
    painter.with_clip_rect(clip).text(
        egui::pos2(left, row.center().y),
        egui::Align2::LEFT_CENTER,
        shown,
        font.clone(),
        color,
    );
}

/// `2026-11-21 16:20:02` → `2026-11-21 16:20`, the way the file list shows a recorded time.
fn minute_time(date_time: &str) -> &str {
    date_time.get(..16).unwrap_or(date_time)
}

/// The selected tag's change, read only when the row is picked. The heading names the
/// revision and shows its author and time; the line under it is the commit message.
fn details(ui: &mut egui::Ui, state: &TagsState, lang: Language) {
    ui.add_space(6.0);
    ui.vertical(|ui| {
        // Keep the window the same height whether or not a row is selected, so picking a
        // tag does not make the buttons jump.
        ui.set_min_height(58.0);
        let Some(tag) = state
            .selected
            .as_ref()
            .and_then(|name| state.tags.iter().find(|tag| &tag.name == name))
        else {
            ui.label(
                egui::RichText::new(tr(
                    lang,
                    "Select a tag to see its revision, author and message.",
                    "选择一个标签以查看其修订版本、作者和提交说明。",
                ))
                .weak(),
            );
            return;
        };
        if state.detail_loading {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(
                    egui::RichText::new(tr(
                        lang,
                        "Reading revision details…",
                        "正在读取修订版本详情…",
                    ))
                    .small()
                    .weak(),
                );
            });
            return;
        }
        if !state.detail_error.is_empty() {
            ui.label(
                egui::RichText::new(&state.detail_error)
                    .small()
                    .color(ERROR),
            );
            return;
        }
        let Some(detail) = &state.detail else {
            return;
        };
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.label(
                egui::RichText::new(if tag.branch {
                    tr(
                        lang,
                        "First revision on this branch",
                        "此分支上的首个修订版本",
                    )
                } else {
                    tr(lang, "Tagged revision", "标签指向的修订版本")
                })
                .color(MUTED),
            );
            ui.label(egui::RichText::new(&detail.revision).strong());
            ui.label(egui::RichText::new("·").color(DOT));
            ui.label(egui::RichText::new(&detail.author).strong());
            ui.label(egui::RichText::new("·").color(DOT));
            ui.label(egui::RichText::new(minute_time(&detail.date_time)).color(DATE_TEXT));
        });
        if !detail.message.is_empty() {
            let font = egui::TextStyle::Body.resolve(ui.style());
            wrap::label_in(ui, &detail.message, font, false);
        }
    });
}

/// The tag-name check, with its message in the window's language. The library keeps its
/// own English wording for non-GUI callers; the three messages it returns are stable.
fn tag_name_problem(name: &str, lang: Language) -> Option<String> {
    tags::name_problem(name).map(|problem| match problem.as_str() {
        "A tag name is needed" => tr(lang, "A tag name is needed", "需要输入标签名称").to_string(),
        "A tag name must start with a letter" => tr(
            lang,
            "A tag name must start with a letter",
            "标签名称必须以字母开头",
        )
        .to_string(),
        _ => tr(
            lang,
            "Tag names can use letters, digits, - and _ only",
            "标签名称只能包含字母、数字、- 和 _",
        )
        .to_string(),
    })
}

/// Create the tag named in the window. The request carries the scope the window was
/// opened on, so it does not drift when the file list's selection changes behind it.
pub(super) fn create(app: &mut App) {
    if app.runner.running {
        return;
    }
    let Some((name, branch, scope, exists)) = tag_request_parts(app) else {
        return;
    };
    if tags::name_problem(&name).is_some() {
        // The window shows the problem beside the name field and keeps Create disabled.
        return;
    }
    if exists {
        return;
    }

    let mut req = CommandRequest::new(Cmd::Tag);
    req.tag = name.clone();
    req.branch = branch;
    req.files = scope;
    app.start(req, OutputKind::Console);
    if app.runner.running {
        app.tag_waiting = Some(TagWait::AfterWrite);
    }
    if let Some(Dialog::Tags(state)) = app.dialog.as_mut() {
        state.confirm = None;
        state.error.clear();
    }
}

/// Delete the tag the user confirmed. The name comes from the window, not from a text
/// field, so a typo cannot remove the wrong tag.
pub(super) fn delete(app: &mut App) {
    if app.runner.running {
        return;
    }
    let Some((name, scope)) = confirmed_tag(app) else {
        return;
    };

    let mut req = CommandRequest::new(Cmd::Tag);
    req.tag = name.clone();
    req.delete = true;
    req.files = scope;
    app.start(req, OutputKind::Console);
    if app.runner.running {
        app.tag_waiting = Some(TagWait::AfterWrite);
    }
    if let Some(Dialog::Tags(state)) = app.dialog.as_mut() {
        state.confirm = None;
        state.error.clear();
    }
}

/// Read the change behind the selected tag. One small `cvs log -r<tag>` reply is enough;
/// the full log of every file in scope is never fetched just to fill this line. A branch
/// tag prints the revisions on its branch, and the oldest one says when the branch started.
pub(crate) fn request_detail(app: &mut App) {
    if app.runner.running {
        return;
    }
    let Some(Dialog::Tags(state)) = app.dialog.as_ref() else {
        return;
    };
    let Some(name) = state.selected.clone() else {
        return;
    };
    if !state.tags.iter().any(|tag| tag.name == name) {
        return;
    }
    let scope = state.scope.clone();

    let mut req = CommandRequest::new(Cmd::Log);
    req.files = scope;
    req.revisions = name.clone();
    app.tag_waiting = Some(TagWait::Detail { tag: name });
    let previous = app.output;
    let started = app.start(req, OutputKind::Console);
    // Reading a tag's details is a background detail; leave the pane the user was reading.
    app.running_kind = None;
    app.output = previous;
    if !started {
        app.tag_waiting = None;
    }
    if let Some(Dialog::Tags(state)) = app.dialog.as_mut() {
        state.detail = None;
        state.detail_error.clear();
        state.detail_loading = started;
    }
}

fn tag_request_parts(app: &App) -> Option<(String, bool, Vec<String>, bool)> {
    let Some(Dialog::Tags(state)) = app.dialog.as_ref() else {
        return None;
    };
    let name = state.name.trim().to_string();
    let exists = state.tags.iter().any(|tag| tag.name == name);
    Some((name, state.branch, state.scope.clone(), exists))
}

fn confirmed_tag(app: &App) -> Option<(String, Vec<String>)> {
    let Some(Dialog::Tags(state)) = app.dialog.as_ref() else {
        return None;
    };
    state
        .confirm
        .clone()
        .map(|name| (name, state.scope.clone()))
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;

    use cvsdesk::cvs::Msg;

    use super::*;
    use crate::app::tests::app_with_rows;

    fn state(scope: &[&str], name: &str) -> TagsState {
        let scope: Vec<String> = scope.iter().map(|s| s.to_string()).collect();
        let mut state = TagsState::loading(scope, "test scope".to_string());
        state.name = name.to_string();
        state.loading = false;
        state
    }

    fn line(app: &App) -> String {
        app.runner.lines.first().cloned().unwrap_or_default()
    }

    #[test]
    fn creating_a_tag_uses_the_name_the_branch_flag_and_the_scope() {
        let mut app = app_with_rows(Vec::new());
        let mut state = state(&["a.txt", "b.txt"], "Release_2_0");
        state.branch = true;
        app.dialog = Some(Dialog::Tags(Box::new(state)));

        create(&mut app);

        assert!(
            line(&app).contains("tag -b Release_2_0 a.txt b.txt"),
            "{}",
            line(&app)
        );
        assert_eq!(app.tag_waiting, Some(TagWait::AfterWrite));
    }

    #[test]
    fn deleting_a_tag_uses_the_confirmed_name_and_the_scope() {
        let mut app = app_with_rows(Vec::new());
        let mut state = state(&["a.txt"], "");
        state.selected = Some("Release_1_0".to_string());
        state.confirm = Some("Release_1_0".to_string());
        app.dialog = Some(Dialog::Tags(Box::new(state)));

        delete(&mut app);

        assert!(
            line(&app).contains("tag -d Release_1_0 a.txt"),
            "{}",
            line(&app)
        );
        assert_eq!(app.tag_waiting, Some(TagWait::AfterWrite));
    }

    #[test]
    fn a_name_that_does_not_start_with_a_letter_never_reaches_cvs() {
        let mut app = app_with_rows(Vec::new());
        app.dialog = Some(Dialog::Tags(Box::new(state(&[], "-d"))));

        create(&mut app);

        assert!(app.runner.lines.is_empty(), "{:?}", app.runner.lines);
        assert!(
            matches!(&app.dialog, Some(Dialog::Tags(_))),
            "the window stays open"
        );
    }

    #[test]
    fn picking_another_tag_drops_the_details_of_the_last_one() {
        let mut state = state(&["a.txt"], "");
        state.tags = vec![
            TagInfo {
                name: "Release_1_0".to_string(),
                branch: false,
                revision: Some("1.2".to_string()),
            },
            TagInfo {
                name: "Release_2_0".to_string(),
                branch: false,
                revision: Some("1.3".to_string()),
            },
        ];
        state.selected = Some("Release_1_0".to_string());
        state.detail = Some(TagDetail {
            revision: "1.2".to_string(),
            author: "bob".to_string(),
            date_time: "2026-11-19 09:41:13".to_string(),
            message: "Tag the vendor import".to_string(),
        });

        assert!(!select(&mut state, "Release_1_0".to_string()));
        assert!(
            state.detail.is_some(),
            "a second click on the same row keeps its details"
        );

        assert!(select(&mut state, "Release_2_0".to_string()));
        assert_eq!(state.selected.as_deref(), Some("Release_2_0"));
        assert!(state.detail.is_none());
        assert!(!state.detail_loading);

        assert!(
            select(&mut state, "Release_2_0".to_string()),
            "a row whose details were never read asks for them again"
        );
    }

    #[test]
    fn a_detail_time_is_shown_to_the_minute() {
        assert_eq!(minute_time("2026-11-21 16:20:02"), "2026-11-21 16:20");
        assert_eq!(minute_time("2026-11-21"), "2026-11-21");
        assert_eq!(minute_time(""), "");
    }

    #[test]
    fn a_name_already_in_the_list_is_not_created_again() {
        let mut app = app_with_rows(Vec::new());
        let mut state = state(&[], "Release_1_0");
        state.tags = vec![TagInfo {
            name: "Release_1_0".to_string(),
            branch: false,
            revision: Some("1.2".to_string()),
        }];
        app.dialog = Some(Dialog::Tags(Box::new(state)));

        create(&mut app);

        assert!(app.runner.lines.is_empty(), "{:?}", app.runner.lines);
        assert!(
            matches!(&app.dialog, Some(Dialog::Tags(_))),
            "the window stays open"
        );
    }

    #[test]
    fn asking_for_a_tag_detail_reads_that_tag_with_cvs_log() {
        let mut app = app_with_rows(Vec::new());
        let mut state = state(&["a.txt"], "");
        state.tags = vec![TagInfo {
            name: "Release_1_0".to_string(),
            branch: false,
            revision: Some("1.2".to_string()),
        }];
        state.selected = Some("Release_1_0".to_string());
        app.dialog = Some(Dialog::Tags(Box::new(state)));

        request_detail(&mut app);

        assert_eq!(
            app.tag_waiting,
            Some(TagWait::Detail {
                tag: "Release_1_0".to_string()
            })
        );
        assert!(
            line(&app).contains("log -rRelease_1_0 a.txt"),
            "{}",
            line(&app)
        );
        let Some(Dialog::Tags(state)) = &app.dialog else {
            panic!("the window is still open");
        };
        assert!(state.detail_loading);
    }

    #[test]
    fn a_finished_detail_query_fills_the_window_for_the_tag_still_selected() {
        let mut app = app_with_rows(Vec::new());
        let mut state = state(&["a.txt"], "");
        state.tags = vec![TagInfo {
            name: "Release_1_0".to_string(),
            branch: false,
            revision: Some("1.2".to_string()),
        }];
        state.selected = Some("Release_1_0".to_string());
        state.detail_loading = true;
        app.dialog = Some(Dialog::Tags(Box::new(state)));
        app.tag_waiting = Some(TagWait::Detail {
            tag: "Release_1_0".to_string(),
        });

        let (tx, rx) = channel();
        app.rx = Some(rx);
        for text in [
            "RCS file: /repo/a.txt,v",
            "Working file: a.txt",
            "symbolic names:",
            "\tRelease_1_0: 1.2",
            "keyword substitution: kv",
            "=============================================================================",
            "revision 1.2",
            "date: 2026/11/19 09:41:13;  author: bob;  state: Exp;",
            "Tag the vendor import",
            "----------------------------",
        ] {
            tx.send(Msg::Line(text.to_string())).unwrap();
        }
        tx.send(Msg::Done(0)).unwrap();
        app.poll();

        let Some(Dialog::Tags(state)) = &app.dialog else {
            panic!("the window is still open");
        };
        assert_eq!(
            state.detail,
            Some(TagDetail {
                revision: "1.2".to_string(),
                author: "bob".to_string(),
                date_time: "2026-11-19 09:41:13".to_string(),
                message: "Tag the vendor import".to_string(),
            })
        );
        assert!(!state.detail_loading);
        assert!(state.detail_error.is_empty());
        assert!(app.tag_waiting.is_none());
    }

    #[test]
    fn a_detail_reply_for_a_tag_no_longer_selected_is_dropped() {
        let mut app = app_with_rows(Vec::new());
        let mut state = state(&["a.txt"], "");
        state.tags = vec![TagInfo {
            name: "Release_1_0".to_string(),
            branch: false,
            revision: Some("1.2".to_string()),
        }];
        state.selected = Some("Release_2_0".to_string());
        app.dialog = Some(Dialog::Tags(Box::new(state)));
        app.tag_waiting = Some(TagWait::Detail {
            tag: "Release_1_0".to_string(),
        });

        let (tx, rx) = channel();
        app.rx = Some(rx);
        tx.send(Msg::Line("revision 1.2".to_string())).unwrap();
        tx.send(Msg::Line(
            "date: 2026/11/19 09:41:13;  author: bob;  state: Exp;".to_string(),
        ))
        .unwrap();
        tx.send(Msg::Line("Tag the vendor import".to_string()))
            .unwrap();
        tx.send(Msg::Done(0)).unwrap();
        app.poll();

        let Some(Dialog::Tags(state)) = &app.dialog else {
            panic!("the window is still open");
        };
        assert!(state.detail.is_none());
        assert!(!state.detail_loading);
        assert!(app.tag_waiting.is_none());
    }
}
