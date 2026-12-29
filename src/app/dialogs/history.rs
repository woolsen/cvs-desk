//! The File History window: one file's revisions, tags and diffs.
//!
//! The revision list with its branch gutter fills the top of the window; the selected
//! revision's details sit in a draggable panel below it. The diff opens as a floating
//! window from the details' Diff button, or by itself from the file list's Diff entry,
//! and selecting a row reloads it through a separate preview worker, so the main cvs
//! command slot stays free.

use std::path::Path;
use std::time::{Duration, Instant};

use cvsdesk::entries::State;
use cvsdesk::graph;
use cvsdesk::history::History;
use cvsdesk::sidediff::DiffModel;
#[cfg(any(debug_assertions, test))]
use cvsdesk::sidediff::{DiffOptions, FileText};

use super::DialogAction;
use crate::app::i18n::{tr, trf, Language};
use crate::app::ui::diff_view::DiffView;
use crate::app::ui::typography::small_monospace;
use crate::app::version_loader::{Loader, Msg, Side};

const SELECTED_BG: egui::Color32 = egui::Color32::from_rgb(0xE8, 0xF0, 0xFE);
/// The second revision of a comparison. A different tint keeps it apart from the
/// primary selection while both stay visible.
const SECOND_BG: egui::Color32 = egui::Color32::from_rgb(0xEF, 0xF3, 0xE6);
const HOVER_BG: egui::Color32 = egui::Color32::from_rgb(0xF5, 0xF8, 0xFC);
const TRUNK: egui::Color32 = egui::Color32::from_rgb(0x40, 0x9E, 0xFF);
const BRANCH: egui::Color32 = egui::Color32::from_rgb(0x2F, 0x9E, 0x5F);
const REV_TEXT: egui::Color32 = egui::Color32::from_rgb(0x30, 0x90, 0xC0);
const MUTED: egui::Color32 = egui::Color32::from_gray(110);
const MESSAGE: egui::Color32 = egui::Color32::from_gray(60);
const WORKING: egui::Color32 = egui::Color32::from_rgb(0x9A, 0x65, 0x00);
const LATEST: egui::Color32 = egui::Color32::from_rgb(0x2F, 0x5F, 0xB3);
const DEAD: egui::Color32 = egui::Color32::from_rgb(0xA5, 0x0E, 0x0E);

const ROW_H: f32 = 28.0;
const GUTTER_LEFT: f32 = 14.0;
const LANE_GAP: f32 = 15.0;
/// How far a branch lane rounds off before it turns into the trunk. Four pixels take
/// the hard edge off a 1 px line without eating the 15 px run between the lanes.
const FORK_RADIUS: f32 = 4.0;
const REV_W: f32 = 62.0;
/// The widest a revision cell may grow. A revision number plus all three status
/// badges stays under this in any ordinary log; the cap only cuts pathological
/// revision numbers, so the message keeps its room.
const REV_COL_MAX: f32 = 150.0;
/// The tag column keeps at least this much room, and no more than this.
const TAG_COL_MIN: f32 = 80.0;
const TAG_COL_MAX: f32 = 170.0;
/// The gap between the revision, tag and message columns.
const COL_GAP: f32 = 12.0;
/// The gap from a revision number to its first status badge.
const REV_BADGE_GAP: f32 = 6.0;
/// The gap between two badges inside one cell.
const BADGE_GAP: f32 = 5.0;
const DATE_W: f32 = 48.0;
/// How wide an author name may grow before it is cut with an ellipsis. Long enough
/// for ordinary CVS user names, short enough to leave the message its room.
const AUTHOR_MAX_W: f32 = 220.0;
const PREVIEW_DELAY: Duration = Duration::from_millis(150);

/// Which branch lanes the list shows.
#[derive(Clone, Debug, PartialEq, Eq)]
enum BranchFilter {
    All,
    Trunk,
    Branch(String),
}

/// Which end of the comparison a version picker changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SideSlot {
    Left,
    Right,
}

/// The window's own state. The revisions come from one `cvs log` reply; the diff comes
/// from the preview worker.
pub(crate) struct HistoryState {
    /// The folder the window was opened from. Browsing elsewhere in the main window
    /// must not change where a refresh or a diff preview runs.
    dir: std::path::PathBuf,
    root: String,
    file: String,
    working: String,
    working_state: State,
    history: History,
    selected: Option<usize>,
    /// The second revision a control click picked. With `selected` it gives the two
    /// ends the details' Compare button reads.
    second: Option<usize>,
    filter: String,
    /// The lowercased text each revision is searched by, built once per log refresh.
    haystacks: Vec<String>,
    /// Whether the detail panel shows every tag of the selected revision.
    tags_expanded: bool,
    branch_filter: BranchFilter,
    /// The two versions the diff window compares. Each is a revision or the local
    /// file, so the window can show any pair instead of a fixed target.
    diff_left: Side,
    diff_right: Side,
    diff_open: bool,
    /// Raise each native window once when it opens, then leave the z-order to the user.
    raised: bool,
    diff_raise: bool,
    diff_model: Option<DiffModel>,
    diff_view: DiffView,
    diff_generation: u64,
    diff_error: String,
    diff_loading: bool,
    pending: Option<Instant>,
    loader: Option<Loader>,
    /// Set when the selection was chosen by the window rather than by a click, so the
    /// list scrolls the working revision into view after opening or refreshing.
    scroll_to_selected: bool,
    /// The sample window has no server behind it, so clicks must not start a preview.
    demo: bool,
    loading: bool,
    error: String,
}

/// The one tag shown for a revision, and how many more it has.
///
/// `cvs log` writes a new tag at the top of its symbol table, so the names arrive newest
/// first and the first one is the tag created most recently.
fn shown_tag(tags: &[String]) -> Option<(&str, usize)> {
    tags.first().map(|tag| (tag.as_str(), tags.len() - 1))
}

fn badge_labels(lang: Language) -> (&'static str, &'static str, &'static str) {
    (
        tr(lang, "working", "工作"),
        tr(lang, "latest", "最新"),
        tr(lang, "dead", "已移除"),
    )
}

fn history_summary(history: &History, lang: Language) -> String {
    trf!(
        lang,
        "{revisions} revisions · {branches} branches · {tags} tags",
        "{revisions} 个修订版本 · {branches} 个分支 · {tags} 个标签",
        revisions = history.revisions.len(),
        branches = history.branch_count(),
        tags = history.tag_count()
    )
}

fn diff_error_text(error: &str, lang: Language) -> String {
    if error == "the diff preview stopped" {
        crate::app::i18n::tr(lang, "The diff preview stopped.", "差异预览已停止。").to_string()
    } else {
        error.to_string()
    }
}

/// The widest revision cell, capped at [`REV_COL_MAX`]: the revision number plus
/// whichever of `working`, `latest` and `dead` sit on it.
fn revision_column_width(
    painter: &egui::Painter,
    revisions: &[graph::RevNode],
    working_index: Option<usize>,
    latest: Option<usize>,
    mono: &egui::FontId,
    small: &egui::FontId,
    lang: Language,
) -> f32 {
    let width_of = |text: &str, font: &egui::FontId| {
        painter
            .layout_no_wrap(text.to_string(), font.clone(), MUTED)
            .size()
            .x
    };
    let (working_label, latest_label, dead_label) = badge_labels(lang);
    let badge_widths = [
        width_of(working_label, small),
        width_of(latest_label, small),
        width_of(dead_label, small),
    ];
    let mut widest = REV_W;
    for (index, node) in revisions.iter().enumerate() {
        let mut width = width_of(&node.revision, mono);
        let mut badges = 0usize;
        let mut badges_width = 0.0;
        if working_index == Some(index) {
            badges_width += badge_widths[0];
            badges += 1;
        }
        if latest == Some(index) {
            badges_width += badge_widths[1];
            badges += 1;
        }
        if node.state == "dead" {
            badges_width += badge_widths[2];
            badges += 1;
        }
        if badges > 0 {
            // One gap after every badge: the last one is the breathing room
            // `badge_fit` keeps before the cell's right edge.
            width += REV_BADGE_GAP + badges_width + BADGE_GAP * badges as f32;
        }
        widest = widest.max(width);
    }
    widest.min(REV_COL_MAX)
}

/// The tag column's width, or `None` when no revision carries a name.
fn tag_column_width(
    painter: &egui::Painter,
    revisions: &[graph::RevNode],
    branch_labels: &[Option<String>],
    small: &egui::FontId,
) -> Option<f32> {
    let width_of = |text: &str| {
        painter
            .layout_no_wrap(text.to_string(), small.clone(), MUTED)
            .size()
            .x
    };
    let mut any = false;
    let mut widest: f32 = 0.0;
    for (index, node) in revisions.iter().enumerate() {
        let mut parts = 0usize;
        let mut width = 0.0;
        if let Some(label) = &branch_labels[index] {
            width += width_of(label);
            parts += 1;
            any = true;
        }
        if let Some((tag, more)) = shown_tag(&node.tags) {
            width += width_of(tag);
            parts += 1;
            any = true;
            if more > 0 {
                width += width_of(&format!("+{more}"));
                parts += 1;
            }
        }
        if parts > 0 {
            // One gap after every name, matching `badge_fit`'s right margin.
            width += BADGE_GAP * parts as f32;
        }
        widest = widest.max(width);
    }
    any.then(|| widest.clamp(TAG_COL_MIN, TAG_COL_MAX))
}

/// The branch tag each branch's first revision shows in the tag column.
fn first_branch_labels(history: &History, branches: &[graph::Branch]) -> Vec<Option<String>> {
    let mut labels = vec![None; history.revisions.len()];
    for branch in branches {
        let Some(&first) = branch.revisions.first() else {
            continue;
        };
        if let Some(label) = history.branch_label(&branch.id) {
            labels[first] = Some(label.to_string());
        }
    }
    labels
}

/// The lowercased text of every revision, built once when a log is loaded.
fn search_texts(history: &History) -> Vec<String> {
    history
        .revisions
        .iter()
        .map(|node| {
            let mut text = format!(
                "{} {} {} {} {} {}",
                node.revision,
                node.message,
                node.author,
                node.date_time,
                node.state,
                node.tags.join(" ")
            );
            if node.branch {
                if let Some(id) = graph::branch_id(&node.revision) {
                    if let Some(label) = history.branch_label(&id) {
                        text.push(' ');
                        text.push_str(label);
                    }
                }
            }
            text.to_lowercase()
        })
        .collect()
}

/// One line of text, cut at `max_width` pixels with an ellipsis.
///
/// The column estimate the list used before assumed every letter took half the font
/// size, which is wrong for Chinese: a wide letter takes a whole em and ran over the
/// author and date columns. egui lays the row out at the real pixel width instead.
fn one_line_job(
    text: &str,
    font: egui::FontId,
    max_width: f32,
    color: egui::Color32,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        text,
        0.0,
        egui::TextFormat {
            font_id: font,
            color,
            ..Default::default()
        },
    );
    job.wrap.max_width = max_width;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    job
}

/// The pair a row opens with: the revision before it on the left, the row itself on
/// the right. The first revision has no older trunk revision, so it compares with
/// the local file instead.
fn default_pair(history: &History, selected: Option<usize>) -> (Side, Side) {
    let Some(index) = selected else {
        return (Side::WorkingCopy, Side::WorkingCopy);
    };
    let Some(node) = history.revisions.get(index) else {
        return (Side::WorkingCopy, Side::WorkingCopy);
    };
    let left = history
        .previous_revision(index)
        .map(Side::Revision)
        .unwrap_or(Side::WorkingCopy);
    (left, Side::Revision(node.revision.clone()))
}

/// Whether a side still names something the log contains. The local file always does.
fn side_known(history: &History, side: &Side) -> bool {
    match side {
        Side::WorkingCopy => true,
        Side::Revision(revision) => history
            .revisions
            .iter()
            .any(|node| node.revision == *revision),
    }
}

impl HistoryState {
    pub(crate) fn new(
        dir: std::path::PathBuf,
        root: String,
        file: String,
        working: String,
        working_state: State,
        history: History,
    ) -> Self {
        let selected = history.working_index(&working);
        let (diff_left, diff_right) = default_pair(&history, selected);
        let haystacks = search_texts(&history);
        Self {
            dir,
            root,
            file,
            working,
            working_state,
            history,
            selected,
            second: None,
            filter: String::new(),
            haystacks,
            tags_expanded: false,
            branch_filter: BranchFilter::All,
            diff_left,
            diff_right,
            diff_open: false,
            raised: false,
            diff_raise: false,
            diff_model: None,
            diff_view: DiffView::new(),
            diff_generation: 0,
            diff_error: String::new(),
            diff_loading: false,
            pending: None,
            loader: None,
            scroll_to_selected: true,
            demo: false,
            loading: false,
            error: String::new(),
        }
    }

    /// The sample window shown by `--show-graph`: no server is involved, so it carries a
    /// saved diff instead of starting a preview worker.
    #[cfg(any(debug_assertions, test))]
    pub(crate) fn demo(
        dir: std::path::PathBuf,
        root: String,
        file: String,
        working: String,
        history: History,
    ) -> Self {
        let mut state = Self::new(dir, root, file, working, State::Unchanged, history);
        state.demo = true;
        state.pending = None;
        state.loader = None;
        state.diff_loading = false;
        state.diff_left = Side::Revision("1.4".into());
        state.diff_right = Side::Revision("1.5".into());
        state.diff_model = Some(DiffModel::build(
            FileText::from_text(
                "main.c @ 1.4",
                r#"/* sample */
#include <stdio.h>
#include <stdlib.h>
static int count_words(const char *text)
{
    int words = 0;
    int in_word = 0;
    for (; *text; text++) {
        if (*text == ' ') {
            in_word = 0;
        } else if (!in_word) {
            in_word = 1;
            words++;
        }
    }
    return words;
}

int main(int argc, char **argv)
{
    if (argc < 2) {
        return 2;
    }

    printf("%d\n", count_words(argv[1]));
    return 0;
}
"#,
                "c",
            ),
            FileText::from_text(
                "@ 1.5",
                r#"/* sample */
#include <stdio.h>
#include <stdlib.h>
static int count_words(const char *text)
{
    int words = 0;
    int in_word = 0;
    for (; *text; text++) {
        if (*text == ' ' || *text == '\t') {
            in_word = 0;
        } else if (!in_word) {
            in_word = 1;
            words++;
        }
    }
    return words;
}

int main(int argc, char **argv)
{
    if (argc < 2) {
        fprintf(stderr, "usage: %s <text>\n", argv[0]);
        return 2;
    }

    printf("%d\n", count_words(argv[1]));
    return 0;
}
"#,
                "c",
            ),
            DiffOptions::default(),
        ));
        state.diff_generation = 1;
        state
    }

    /// The same sample, with its diff window already open. `--show-diff` uses this so a
    /// photograph does not need a server or a click.
    #[cfg(any(debug_assertions, test))]
    pub(crate) fn demo_diff(
        dir: std::path::PathBuf,
        root: String,
        file: String,
        working: String,
        history: History,
    ) -> Self {
        let mut state = Self::demo(dir, root, file, working, history);
        state.diff_open = true;
        state
    }

    pub(crate) fn dir(&self) -> &std::path::Path {
        &self.dir
    }

    pub(crate) fn root(&self) -> &str {
        &self.root
    }

    pub(crate) fn file(&self) -> &str {
        &self.file
    }

    pub(crate) fn working(&self) -> &str {
        &self.working
    }

    pub(crate) fn working_state(&self) -> State {
        self.working_state
    }

    #[cfg(test)]
    pub(crate) fn revision_count(&self) -> usize {
        self.history.revisions.len()
    }

    #[cfg(test)]
    pub(crate) fn diff_is_open(&self) -> bool {
        self.diff_open
    }

    pub(crate) fn set_loading(&mut self, loading: bool) {
        self.loading = loading;
        if loading {
            self.loader = None;
            self.pending = None;
            self.diff_loading = false;
            self.diff_model = None;
        }
    }

    pub(crate) fn set_error(&mut self, error: String) {
        self.error = error;
        self.loading = false;
    }

    pub(crate) fn replace_history(
        &mut self,
        history: History,
        working: String,
        working_state: State,
    ) {
        let previous_revision = self
            .selected
            .and_then(|index| self.history.revisions.get(index))
            .map(|node| node.revision.clone());

        if let BranchFilter::Branch(id) = &self.branch_filter {
            if !history.branch_ids().iter().any(|known| known == id) {
                self.branch_filter = BranchFilter::All;
            }
        }

        let previous_left = self.diff_left.clone();
        let previous_right = self.diff_right.clone();
        self.history = history;
        self.haystacks = search_texts(&self.history);
        self.working = working;
        self.working_state = working_state;
        self.loading = false;
        self.error.clear();
        self.tags_expanded = false;
        self.second = None;
        self.loader = None;
        self.diff_model = None;
        self.diff_error.clear();
        self.selected = previous_revision
            .and_then(|revision| {
                self.history
                    .revisions
                    .iter()
                    .position(|node| node.revision == revision)
            })
            .or_else(|| self.history.working_index(&self.working));
        if side_known(&self.history, &previous_left) && side_known(&self.history, &previous_right) {
            self.diff_left = previous_left;
            self.diff_right = previous_right;
        } else {
            let (left, right) = default_pair(&self.history, self.selected);
            self.diff_left = left;
            self.diff_right = right;
        }
        self.queue_preview();
        self.scroll_to_selected = true;
    }

    /// Start a debounced preview when there is a revision and the diff window is open.
    /// With the window closed nothing runs, so browsing revisions costs no `cvs diff`.
    fn queue_preview(&mut self) {
        if self.demo || !self.diff_open || self.history.revisions.is_empty() {
            self.pending = None;
            self.diff_loading = false;
        } else {
            self.pending = Some(Instant::now());
            self.diff_loading = true;
        }
    }

    /// Apply a click on a revision row. A plain click moves the primary selection; a
    /// control click (Command on a Mac) picks the second revision the Compare button
    /// reads, or drops it when the same row is clicked again.
    fn click(&mut self, index: usize, extend: bool) {
        if extend {
            let previous = self.second;
            if self.selected == Some(index) || self.second == Some(index) {
                self.second = None;
            } else {
                self.second = Some(index);
            }
            if self.second != previous {
                self.reset_pair();
                self.queue_preview();
            }
            return;
        }
        if self.selected == Some(index) {
            self.second = None;
            return;
        }
        self.selected = Some(index);
        self.second = None;
        self.tags_expanded = false;
        self.reset_pair();
        self.loader = None;
        self.diff_model = None;
        self.diff_error.clear();
        self.queue_preview();
    }

    /// A changed row makes the diff window show that row's default pair.
    fn reset_pair(&mut self) {
        let (left, right) = default_pair(&self.history, self.selected);
        self.diff_left = left;
        self.diff_right = right;
    }

    /// The two revisions the Compare button reads, older first. `cvs log` lists
    /// revisions newest first, so the larger row index is the older revision.
    fn pair(&self) -> Option<(&str, &str)> {
        let primary = self.selected?;
        let second = self.second?;
        if primary == second {
            return None;
        }
        let (older, newer) = if primary > second {
            (primary, second)
        } else {
            (second, primary)
        };
        Some((
            self.history.revisions.get(older)?.revision.as_str(),
            self.history.revisions.get(newer)?.revision.as_str(),
        ))
    }

    /// Show the two picked revisions side by side, opening the diff window if it was
    /// closed. The window's two pickers show the same pair.
    fn compare_selected(&mut self) {
        let Some(pair) = self
            .pair()
            .map(|(older, newer)| (older.to_string(), newer.to_string()))
        else {
            return;
        };
        self.diff_left = Side::Revision(pair.0);
        self.diff_right = Side::Revision(pair.1);
        self.diff_open = true;
        self.diff_raise = true;
        self.loader = None;
        self.diff_model = None;
        self.diff_error.clear();
        self.queue_preview();
    }

    /// Change one end of the comparison. The window reloads at once.
    fn set_side(&mut self, slot: SideSlot, side: Side) {
        let current = match slot {
            SideSlot::Left => &mut self.diff_left,
            SideSlot::Right => &mut self.diff_right,
        };
        if *current == side {
            return;
        }
        *current = side;
        self.second = None;
        if self.demo {
            return;
        }
        self.loader = None;
        self.diff_model = None;
        self.diff_error.clear();
        self.queue_preview();
    }

    /// Open the diff on the selection against the file on disk. The file menu's Diff
    /// lands here so one click shows both versions instead of a settings dialog.
    pub(crate) fn open_local_diff(&mut self) {
        let index = self
            .selected
            .or_else(|| self.history.working_index(&self.working));
        if let Some(index) = index {
            if let Some(node) = self.history.revisions.get(index) {
                self.diff_left = Side::Revision(node.revision.clone());
            }
        }
        self.diff_right = Side::WorkingCopy;
        if self.diff_open {
            self.reload_diff();
        } else {
            self.set_diff_open(true);
        }
    }

    fn set_diff_open(&mut self, open: bool) {
        if self.diff_open == open {
            return;
        }
        self.diff_open = open;
        if open {
            self.diff_raise = true;
            if !self.demo {
                self.loader = None;
                self.diff_model = None;
                self.diff_error.clear();
            }
            self.queue_preview();
        } else {
            self.loader = None;
            self.pending = None;
            self.diff_loading = false;
        }
    }

    fn reload_diff(&mut self) {
        if self.demo {
            return;
        }
        self.loader = None;
        self.diff_model = None;
        self.diff_error.clear();
        self.queue_preview();
    }

    fn tick(&mut self, ctx: &egui::Context, globals: &[String], lang: Language) {
        self.poll_loader();

        if !self.demo && self.diff_open && self.loader.is_none() {
            if let Some(at) = self.pending {
                if at.elapsed() >= PREVIEW_DELAY {
                    self.pending = None;
                    let dir = self.dir.clone();
                    let root = self.root.clone();
                    self.start_loader(&dir, &root, globals, lang);
                }
            }
        }

        if self.pending.is_some() || self.loader.is_some() || self.loading {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }

    fn start_loader(&mut self, dir: &Path, root: &str, globals: &[String], lang: Language) {
        let left = self.diff_left.clone();
        let right = self.diff_right.clone();

        self.diff_model = None;
        self.diff_error.clear();
        self.diff_loading = true;
        self.loader = Some(Loader::start(
            dir.to_path_buf(),
            root.to_string(),
            globals.to_vec(),
            self.file.clone(),
            left,
            right,
            lang,
        ));
    }

    fn poll_loader(&mut self) {
        let Some(loader) = self.loader.as_ref() else {
            return;
        };
        let message = match loader.rx.try_recv() {
            Ok(message) => message,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                log::error!(
                    target: "cvsdesk::diff",
                    "phase=preview result=worker-vanished"
                );
                Msg::Failed("the diff preview stopped".into())
            }
        };
        let loader = self.loader.take().expect("the loader was just borrowed");
        if self.diff_left != loader.left || self.diff_right != loader.right {
            return;
        }

        match message {
            Msg::Ready(model) => {
                self.diff_model = Some(*model);
                self.diff_generation = self.diff_generation.wrapping_add(1);
                self.diff_error.clear();
                self.diff_loading = false;
            }
            Msg::Failed(error) => {
                // The text can name a path (`cannot read <path>: ...`), so only the event
                // goes to the file; the window shows the full message.
                log::warn!(target: "cvsdesk::diff", "phase=preview result=failed");
                self.diff_model = None;
                self.diff_error = error;
                self.diff_loading = false;
            }
        }
    }

    fn visible_indices(&self) -> Vec<usize> {
        let query = self.filter.trim().to_lowercase();
        // The list must follow the same order as the graph gutter, or a branch lane's
        // dots would sit on rows that are not its revisions.
        graph::display_order(&self.history.revisions)
            .into_iter()
            .filter(|index| {
                let node = &self.history.revisions[*index];
                let branch_ok = match &self.branch_filter {
                    BranchFilter::All => true,
                    BranchFilter::Trunk => !node.branch,
                    BranchFilter::Branch(id) => graph::branch_id(&node.revision)
                        .as_deref()
                        .is_some_and(|known| known == id),
                };
                branch_ok
                    && (query.is_empty()
                        || self
                            .haystacks
                            .get(*index)
                            .is_some_and(|text| text.contains(&query)))
            })
            .collect()
    }

    fn ensure_visible(&mut self, visible: &[usize]) {
        if visible.is_empty() {
            self.selected = None;
            self.second = None;
            self.tags_expanded = false;
            self.loader = None;
            self.pending = None;
            self.diff_loading = false;
            self.diff_model = None;
            self.diff_error.clear();
            return;
        }
        if self
            .selected
            .is_none_or(|selected| !visible.contains(&selected))
        {
            self.click(visible[0], false);
            self.scroll_to_selected = true;
        }
        if self.second.is_some_and(|second| !visible.contains(&second)) {
            self.second = None;
        }
    }
}

/// Draw the windows. `dir`, `root`, the global flags and the diff flags are the pieces
/// the preview worker needs; the dialog itself only owns the revision state.
///
/// Both windows are real OS windows, so they can leave the main window and sit on
/// another monitor. The close button arrives as a viewport event; the state is still
/// owned by `App`, which is why this borrows it instead of moving it into a callback.
pub(super) fn show(
    ctx: &egui::Context,
    state: &mut HistoryState,
    globals: &[String],
    raise: bool,
    embedded: bool,
    lang: Language,
) -> Option<DialogAction> {
    state.tick(ctx, globals, lang);

    let mut action = None;
    let mut open = true;

    if embedded {
        // A photograph has to come from the main viewport: eframe does not deliver a
        // screenshot request to an immediate viewport. The same toolbar, list and details
        // are drawn in a window here, so the picture shows the real history UI.
        embedded_history_window(ctx, state, &mut action, &mut open, lang);
        if state.diff_open {
            embedded_diff_window(ctx, state, lang);
        }
    } else {
        ctx.show_viewport_immediate(
            history_viewport_id(),
            history_viewport(state, raise, lang),
            |ui, _class| {
                egui::Panel::top("file_history_toolbar")
                    .show(ui, |ui| toolbar(ui, state, &mut action, lang));
                body(ui, state, lang);

                if ui.ctx().input(|i| i.viewport().close_requested()) {
                    open = false;
                }
            },
        );

        // A fresh native window can be created behind the parent. Ask for the front once;
        // after that the user owns the z-order.
        if raise && !state.raised {
            state.raised = true;
            ctx.send_viewport_cmd_to(history_viewport_id(), egui::ViewportCommand::Focus);
        }

        // Keep the diff window warm from the first frame of a normal run. Creating a
        // native window and its wgpu surface is expensive, and doing it inside the frame
        // of the Diff… click froze the window for a moment; building it here moves that
        // cost to the frame that opens the history, while the user is already waiting for
        // the log. A screenshot run (`raise == false`) only builds it when it is open.
        if state.diff_open || raise {
            diff_window(ctx, state, raise, lang);
        }
    }

    if !open {
        // One more pass drops the viewports that are no longer shown.
        ctx.request_repaint();
        action = Some(DialogAction::Close);
    }
    action
}

/// The history window as an `egui::Window` inside the main viewport. Only a photograph
/// uses this: the real window is the native viewport above.
fn embedded_history_window(
    ctx: &egui::Context,
    state: &mut HistoryState,
    action: &mut Option<DialogAction>,
    open: &mut bool,
    lang: Language,
) {
    egui::Window::new(trf!(
        lang,
        "File History — {file}",
        "文件历史——{file}",
        file = state.file
    ))
    .id(egui::Id::unique("file_history_embedded"))
    .open(open)
    .default_pos([24.0, 36.0])
    .default_size([920.0, 590.0])
    .collapsible(false)
    .resizable(true)
    .show(ctx, |ui| {
        egui::Panel::top("file_history_toolbar").show(ui, |ui| toolbar(ui, state, action, lang));
        body(ui, state, lang);
    });
}

/// The diff window as an `egui::Window` inside the main viewport, for a photograph.
fn embedded_diff_window(ctx: &egui::Context, state: &mut HistoryState, lang: Language) {
    egui::Window::new(trf!(
        lang,
        "Diff — {file}",
        "差异——{file}",
        file = state.file
    ))
    .id(egui::Id::unique("file_history_diff_embedded"))
    .default_pos([30.0, 34.0])
    .default_size([980.0, 610.0])
    .collapsible(false)
    .resizable(true)
    .show(ctx, |ui| diff(ui, state, lang));
}

/// The revision list and the details under the toolbar. The details are a bottom panel
/// so the list keeps the whole window width; the split between them can be dragged. The
/// diff has its own window, opened from the details' Diff button.
fn body(ui: &mut egui::Ui, state: &mut HistoryState, lang: Language) {
    let visible = state.visible_indices();
    state.ensure_visible(&visible);

    egui::Panel::bottom("file_history_details")
        .resizable(true)
        .default_size(260.0)
        .min_size(160.0)
        .show(ui, |ui| details(ui, state, lang));
    egui::CentralPanel::default().show(ui, |ui| {
        list(ui, state, &visible, ui.available_height(), lang)
    });
}

/// Draw only the diff window, with no File History list beside it. The reply to the
/// file's log still fills the version pickers, but the list never appears: the file
/// list's Diff entry lands straight on the comparison.
pub(super) fn show_diff(
    ctx: &egui::Context,
    state: &mut HistoryState,
    globals: &[String],
    raise: bool,
    embedded: bool,
    lang: Language,
) -> Option<DialogAction> {
    state.tick(ctx, globals, lang);
    if embedded {
        embedded_diff_window(ctx, state, lang);
    } else {
        diff_window(ctx, state, raise, lang);
    }

    if state.diff_open {
        return None;
    }
    // The diff is this dialog's only window, so closing it closes the dialog.
    ctx.request_repaint();
    Some(DialogAction::Close)
}

fn history_viewport_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("file_history")
}

fn history_viewport(state: &HistoryState, active: bool, lang: Language) -> egui::ViewportBuilder {
    egui::ViewportBuilder::default()
        .with_title(trf!(
            lang,
            "File History — {file}",
            "文件历史——{file}",
            file = state.file
        ))
        .with_inner_size([920.0, 650.0])
        .with_min_inner_size([700.0, 420.0])
        .with_active(active)
}

fn diff_viewport_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("file_history_diff")
}

fn diff_viewport(
    state: &HistoryState,
    visible: bool,
    active: bool,
    lang: Language,
) -> egui::ViewportBuilder {
    egui::ViewportBuilder::default()
        .with_title(trf!(
            lang,
            "Diff — {file}",
            "差异——{file}",
            file = state.file
        ))
        .with_inner_size([1100.0, 650.0])
        .with_min_inner_size([640.0, 320.0])
        .with_visible(visible)
        .with_active(active)
}

/// The diff is its own OS window beside the history window, so the user can keep
/// clicking revisions and watch the diff follow the selection, even on another monitor.
///
/// The window is created hidden with the history window and stays alive while the
/// history is open. Closing the diff only hides it: a new native window and its wgpu
/// surface are expensive, and creating them in the frame of the Diff… click froze the
/// whole application for a moment.
fn diff_window(ctx: &egui::Context, state: &mut HistoryState, raise: bool, lang: Language) {
    let visible = state.diff_open;
    let mut close_requested = false;

    ctx.show_viewport_immediate(
        diff_viewport_id(),
        // `active` must not follow `visible`: changing it makes egui recreate the
        // window, which is the cost this function avoids. The explicit Focus command
        // below raises the window when it opens.
        diff_viewport(state, visible, raise, lang),
        |ui, _class| {
            if !visible {
                // A hidden viewport still runs its UI and paints. Drawing nothing
                // keeps the price of keeping it warm negligible.
                return;
            }
            egui::CentralPanel::default().show(ui, |ui| diff(ui, state, lang));
            if ui.ctx().input(|i| i.viewport().close_requested()) {
                close_requested = true;
            }
        },
    );

    if visible && raise && state.diff_raise {
        state.diff_raise = false;
        ctx.send_viewport_cmd_to(diff_viewport_id(), egui::ViewportCommand::Focus);
    }

    if close_requested {
        state.set_diff_open(false);
        // Hide the window instead of dropping its viewport: the next Diff… must not
        // create another native window.
        ctx.send_viewport_cmd_to(diff_viewport_id(), egui::ViewportCommand::Visible(false));
        ctx.request_repaint();
    }
}

fn toolbar(
    ui: &mut egui::Ui,
    state: &mut HistoryState,
    action: &mut Option<DialogAction>,
    lang: Language,
) {
    ui.horizontal(|ui| {
        if ui.button(tr(lang, "Refresh", "刷新")).clicked() {
            *action = Some(DialogAction::HistoryRefresh);
        }

        let mut branch = state.branch_filter.clone();
        let branch_text = match &branch {
            BranchFilter::All => tr(lang, "All branches", "所有分支").to_string(),
            BranchFilter::Trunk => tr(lang, "Trunk only", "仅主干").to_string(),
            BranchFilter::Branch(id) => state.history.branch_label(id).unwrap_or(id).to_string(),
        };
        egui::ComboBox::from_id_salt("file_history_branch")
            .selected_text(branch_text)
            .show_ui(ui, |ui| {
                ui.selectable_value(
                    &mut branch,
                    BranchFilter::All,
                    tr(lang, "All branches", "所有分支"),
                );
                ui.selectable_value(
                    &mut branch,
                    BranchFilter::Trunk,
                    tr(lang, "Trunk only", "仅主干"),
                );
                for id in state.history.branch_ids() {
                    let label = state.history.branch_label(&id).unwrap_or(&id).to_string();
                    ui.selectable_value(&mut branch, BranchFilter::Branch(id), label);
                }
            });
        if branch != state.branch_filter {
            state.branch_filter = branch;
        }

        ui.add(
            egui::TextEdit::singleline(&mut state.filter)
                .hint_text(tr(lang, "Filter revisions", "筛选修订版本"))
                .desired_width(190.0),
        );

        if state.loading {
            ui.spinner();
            ui.label(
                egui::RichText::new(tr(lang, "Refreshing…", "正在刷新…"))
                    .small()
                    .color(MUTED),
            );
        }
        if !state.error.is_empty() {
            ui.colored_label(DEAD, &state.error);
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                egui::RichText::new(history_summary(&state.history, lang))
                    .small()
                    .color(MUTED),
            );
        });
    });
}

fn list(
    ui: &mut egui::Ui,
    state: &mut HistoryState,
    visible: &[usize],
    height: f32,
    lang: Language,
) {
    if state.history.revisions.is_empty() {
        ui.label(tr(
            lang,
            "No revisions in this log.",
            "此日志中没有修订版本。",
        ));
        return;
    }
    if visible.is_empty() {
        ui.label(tr(
            lang,
            "No revisions match the filter.",
            "没有符合筛选条件的修订版本。",
        ));
        return;
    }

    let order = graph::display_order(&state.history.revisions);
    let branches = graph::branch_layout(&state.history.revisions, &order);
    let mut row_of = vec![0usize; state.history.revisions.len()];
    for (row, &index) in order.iter().enumerate() {
        row_of[index] = row;
    }
    let mut lane_of = vec![0usize; state.history.revisions.len()];
    for branch in &branches {
        for &index in &branch.revisions {
            lane_of[index] = branch.lane;
        }
    }
    let lanes = branches.iter().map(|branch| branch.lane).max().unwrap_or(0) + 1;
    let gutter = GUTTER_LEFT + (lanes.saturating_sub(1)) as f32 * LANE_GAP + 10.0;
    let working_index = state.history.revisions.iter().position(|node| {
        !state.working.is_empty() && node.revision == state.working && state.working != "0"
    });
    let latest = state.history.latest_trunk_index();
    let branch_labels = first_branch_labels(&state.history, &branches);

    let header_h = 20.0;
    let (header, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), header_h),
        egui::Sense::hover(),
    );
    let painter = ui.painter_at(header);
    let small = egui::TextStyle::Small.resolve(ui.style());
    let mono = small_monospace();
    let y = header.center().y;
    let rev_x = header.left() + gutter + 2.0;
    let rev_w = revision_column_width(
        &painter,
        &state.history.revisions,
        working_index,
        latest,
        &mono,
        &small,
        lang,
    );
    let tag_w = tag_column_width(&painter, &state.history.revisions, &branch_labels, &small);
    let tag_x = rev_x + rev_w + COL_GAP;
    let msg_x = tag_w.map_or(rev_x + rev_w + COL_GAP, |width| tag_x + width + COL_GAP);
    let date_right = header.right() - 6.0;
    let author_right = date_right - DATE_W;
    painter.text(
        egui::pos2(rev_x, y),
        egui::Align2::LEFT_CENTER,
        tr(lang, "Revision", "修订版本"),
        small.clone(),
        MUTED,
    );
    if tag_w.is_some() {
        painter.text(
            egui::pos2(tag_x, y),
            egui::Align2::LEFT_CENTER,
            tr(lang, "Tag", "标签"),
            small.clone(),
            MUTED,
        );
    }
    painter.text(
        egui::pos2(msg_x, y),
        egui::Align2::LEFT_CENTER,
        tr(lang, "Message", "提交说明"),
        small.clone(),
        MUTED,
    );
    painter.text(
        egui::pos2(author_right, y),
        egui::Align2::RIGHT_CENTER,
        tr(lang, "Author", "作者"),
        small.clone(),
        MUTED,
    );
    painter.text(
        egui::pos2(date_right, y),
        egui::Align2::RIGHT_CENTER,
        tr(lang, "Date", "日期"),
        small,
        MUTED,
    );
    painter.line_segment(
        [
            egui::pos2(header.left(), header.bottom()),
            egui::pos2(header.right(), header.bottom()),
        ],
        egui::Stroke::new(1.0_f32, egui::Color32::from_gray(225)),
    );

    let trunk_rows: Vec<usize> = order
        .iter()
        .enumerate()
        .filter(|(_, index)| !state.history.revisions[**index].branch)
        .map(|(row, _)| row)
        .collect();
    let branch_ranges: Vec<(usize, usize, usize, bool)> = branches
        .iter()
        .map(|branch| {
            let start = branch
                .revisions
                .iter()
                .map(|index| row_of[*index])
                .min()
                .unwrap_or(0);
            let end = branch.fork.map(|fork| row_of[fork]).unwrap_or_else(|| {
                branch
                    .revisions
                    .iter()
                    .map(|index| row_of[*index])
                    .max()
                    .unwrap_or(start)
            });
            (branch.lane, start, end, branch.fork.is_some())
        })
        .collect();

    let mut clicked = None;
    egui::ScrollArea::vertical()
        .id_salt("file_history_list")
        .max_height(height)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // A lane is painted inside each row, and the rows keep a 28 px pitch either
            // way: the gap between rows would cut the branch lines into dashes, so the
            // rows sit flush and carry the old spacing in their own height.
            ui.spacing_mut().item_spacing.y = 0.0;
            for &index in visible {
                let node = &state.history.revisions[index];
                let row = row_of[index];
                let lane = lane_of[index];
                let tags = &node.tags;

                let (rect, response) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), ROW_H),
                    egui::Sense::click(),
                );
                if response.clicked() && !state.demo {
                    let extend = ui.input(|input| input.modifiers.ctrl || input.modifiers.command);
                    clicked = Some((index, extend));
                }
                if state.selected == Some(index) && state.scroll_to_selected {
                    state.scroll_to_selected = false;
                    response.scroll_to_me(Some(egui::Align::Center));
                }

                let painter = ui.painter_at(rect);
                if state.selected == Some(index) {
                    painter.rect_filled(rect, 0.0, SELECTED_BG);
                } else if state.second == Some(index) {
                    painter.rect_filled(rect, 0.0, SECOND_BG);
                } else if response.hovered() {
                    painter.rect_filled(rect, 0.0, HOVER_BG);
                }

                draw_lanes(&painter, rect, row, lane, &trunk_rows, &branch_ranges);

                let mono = small_monospace();
                let small = egui::TextStyle::Small.resolve(ui.style());
                let body = egui::TextStyle::Body.resolve(ui.style());
                let y = rect.center().y;
                let row_rev_x = rect.left() + gutter + 2.0;
                let rev_color = if node.branch { BRANCH } else { REV_TEXT };
                let revision = painter.text(
                    egui::pos2(row_rev_x, y),
                    egui::Align2::LEFT_CENTER,
                    &node.revision,
                    mono,
                    rev_color,
                );

                // The revision number carries its state badges. The cell's width was
                // measured from the widest such run, so the message start never moves.
                let rev_limit = row_rev_x + rev_w;
                let mut badge_x = revision.right() + REV_BADGE_GAP;
                let mut badges = 0;
                let (working_label, latest_label, dead_label) = badge_labels(lang);
                if working_index == Some(index) {
                    badge_x = badge_fit(
                        &painter,
                        badge_x,
                        y,
                        working_label,
                        &small,
                        WORKING,
                        rev_limit,
                    );
                    badges += 1;
                }
                if latest == Some(index) {
                    badge_x = badge_fit(
                        &painter,
                        badge_x,
                        y,
                        latest_label,
                        &small,
                        LATEST,
                        rev_limit,
                    );
                    badges += 1;
                }
                if node.state == "dead" {
                    badge_x = badge_fit(&painter, badge_x, y, dead_label, &small, DEAD, rev_limit);
                    badges += 1;
                }
                if badges > 0 {
                    debug_assert!(
                        badge_x <= rev_limit + 0.5,
                        "a status badge escaped the revision column: {badge_x} > {rev_limit}"
                    );
                }

                if let Some(tag_w) = tag_w {
                    let tag_right = tag_x + tag_w;
                    let mut x = tag_x;
                    if let Some(label) = branch_labels[index].as_deref() {
                        x = badge_fit(&painter, x, y, label, &small, BRANCH, tag_right);
                    }
                    if let Some((tag, more)) = shown_tag(tags) {
                        let more_label = (more > 0).then(|| format!("+{more}"));
                        let reserve = more_label.as_ref().map_or(0.0, |label| {
                            painter
                                .layout_no_wrap(label.clone(), small.clone(), MUTED)
                                .size()
                                .x
                                + BADGE_GAP
                        });
                        x = badge_fit(&painter, x, y, tag, &small, REV_TEXT, tag_right - reserve);
                        if let Some(label) = more_label {
                            x = badge_fit(&painter, x, y, &label, &small, MUTED, tag_right);
                        }
                    }
                    debug_assert!(
                        x <= tag_right + 0.5,
                        "a tag badge escaped its column: {x} > {tag_right}"
                    );

                    // The column is narrow by design; hovering it shows every name the
                    // revision carries, including the tags behind a `+N`.
                    let mut names = Vec::new();
                    if let Some(label) = branch_labels[index].as_deref() {
                        names.push(trf!(
                            lang,
                            "branch: {label}",
                            "分支：{label}",
                            label = label
                        ));
                    }
                    names.extend(tags.iter().cloned());
                    if !names.is_empty()
                        && ui.rect_contains_pointer(egui::Rect::from_min_max(
                            egui::pos2(tag_x, rect.top()),
                            egui::pos2(tag_right, rect.bottom()),
                        ))
                    {
                        response.clone().on_hover_text(names.join("\n"));
                    }
                }

                let date_right = rect.right() - 6.0;
                let author_right = date_right - DATE_W;
                // The author is right-aligned at author_right, so its text grows to the
                // left. The message must stop before that left edge, not at the column's
                // right edge. A normal name is shown whole; only one wider than
                // AUTHOR_MAX_W is cut, so a wide window does not clip it.
                let author_galley = painter.layout_job(one_line_job(
                    &node.author,
                    small.clone(),
                    AUTHOR_MAX_W,
                    MUTED,
                ));
                let author_width = author_galley.size().x;
                let right_limit = author_right - author_width - 8.0;

                draw_message(&painter, msg_x, y, &node.message, body, right_limit);
                painter.galley(
                    egui::pos2(
                        author_right - author_width,
                        y - author_galley.size().y / 2.0,
                    ),
                    author_galley,
                    MUTED,
                );
                painter.text(
                    egui::pos2(date_right, y),
                    egui::Align2::RIGHT_CENTER,
                    short_date(&node.date),
                    small,
                    MUTED,
                );
            }
        });

    if let Some((index, extend)) = clicked {
        state.click(index, extend);
    }
}

fn badge(
    painter: &egui::Painter,
    x: f32,
    y: f32,
    text: &str,
    font: &egui::FontId,
    color: egui::Color32,
) -> f32 {
    let rect = painter.text(
        egui::pos2(x, y),
        egui::Align2::LEFT_CENTER,
        text,
        font.clone(),
        color,
    );
    rect.right() + 5.0
}

/// Paint a badge that may not run past `right_limit`; a long tag is shortened with an
/// ellipsis instead of covering the author and date columns.
fn badge_fit(
    painter: &egui::Painter,
    x: f32,
    y: f32,
    text: &str,
    font: &egui::FontId,
    color: egui::Color32,
    right_limit: f32,
) -> f32 {
    let room = (right_limit - x - 5.0).max(0.0);
    if room <= 0.0 {
        return x;
    }
    let full = painter.layout_no_wrap(text.to_string(), font.clone(), color);
    if full.size().x <= room {
        return badge(painter, x, y, text, font, color);
    }

    // Longest prefix that still fits with the ellipsis after it.
    let chars: Vec<char> = text.chars().collect();
    let mut low = 0;
    let mut high = chars.len();
    while low < high {
        let mid = (low + high).div_ceil(2);
        let mut candidate: String = chars[..mid].iter().collect();
        candidate.push('…');
        let width = painter
            .layout_no_wrap(candidate, font.clone(), color)
            .size()
            .x;
        if width <= room {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    if low == 0 {
        return x;
    }
    let mut shown: String = chars[..low].iter().collect();
    shown.push('…');
    badge(painter, x, y, &shown, font, color)
}

/// Draw a message in the columns between `x` and `right_limit`, cut with an ellipsis at
/// the real pixel width. Nothing is drawn when the badges already used the room.
fn draw_message(
    painter: &egui::Painter,
    x: f32,
    y: f32,
    text: &str,
    font: egui::FontId,
    right_limit: f32,
) {
    let width = right_limit - x;
    if text.is_empty() || width < 24.0 {
        return;
    }
    let galley = painter.layout_job(one_line_job(text, font, width, MESSAGE));
    painter.galley(egui::pos2(x, y - galley.size().y / 2.0), galley, MESSAGE);
}

/// The vertical part of a lane in one row, as (starts at the row top, reaches the row
/// bottom). A lane begins and ends at the node in the middle of its first and last row,
/// so two branches that share a lane are not joined by the line between their rows.
fn lane_span(row: usize, start: usize, end: usize) -> Option<(bool, bool)> {
    if row < start || row > end || start == end {
        return None;
    }
    Some((row != start, row != end))
}

/// The points of the quarter circle that turns a branch lane into the trunk. The arc
/// starts `radius` above the fork node and ends `radius` left of it, so the straight
/// lane and the fork line meet it with no kink.
fn fork_arc(x: f32, y: f32, radius: f32) -> Vec<egui::Pos2> {
    const STEPS: usize = 8;
    (0..=STEPS)
        .map(|step| {
            let angle = step as f32 / STEPS as f32 * std::f32::consts::FRAC_PI_2;
            egui::pos2(
                x - radius + radius * angle.cos(),
                y - radius + radius * angle.sin(),
            )
        })
        .collect()
}

fn draw_lanes(
    painter: &egui::Painter,
    rect: egui::Rect,
    row: usize,
    lane: usize,
    trunk_rows: &[usize],
    branch_ranges: &[(usize, usize, usize, bool)],
) {
    let x = |lane: usize| rect.left() + GUTTER_LEFT + lane as f32 * LANE_GAP;
    let top = rect.top();
    let bottom = rect.bottom();
    let middle = rect.center().y;

    if let (Some(&first), Some(&last)) = (trunk_rows.first(), trunk_rows.last()) {
        if let Some((from_top, to_bottom)) = lane_span(row, first, last) {
            painter.line_segment(
                [
                    egui::pos2(x(0), if from_top { top } else { middle }),
                    egui::pos2(x(0), if to_bottom { bottom } else { middle }),
                ],
                egui::Stroke::new(1.0_f32, TRUNK),
            );
        }
    }
    for &(branch_lane, start, end, has_fork) in branch_ranges {
        if let Some((from_top, to_bottom)) = lane_span(row, start, end) {
            let lane_x = x(branch_lane);
            // The fork row ends in a rounded turn into the trunk instead of a corner.
            let turns = has_fork && row == end;
            let lane_end = if to_bottom {
                bottom
            } else if turns {
                middle - FORK_RADIUS
            } else {
                middle
            };
            painter.line_segment(
                [
                    egui::pos2(lane_x, if from_top { top } else { middle }),
                    egui::pos2(lane_x, lane_end),
                ],
                egui::Stroke::new(1.0_f32, BRANCH),
            );
            if turns {
                painter.add(egui::Shape::line(
                    fork_arc(lane_x, middle, FORK_RADIUS),
                    egui::Stroke::new(1.0_f32, BRANCH),
                ));
                painter.line_segment(
                    [
                        egui::pos2(lane_x - FORK_RADIUS, middle),
                        egui::pos2(x(0), middle),
                    ],
                    egui::Stroke::new(1.0_f32, BRANCH),
                );
            }
        }
    }

    let color = if lane == 0 { TRUNK } else { BRANCH };
    painter.circle(
        egui::pos2(x(lane), middle),
        3.2,
        egui::Color32::WHITE,
        egui::Stroke::new(1.5_f32, color),
    );
}

/// The draggable panel can be shorter than the details, especially with the tag list
/// expanded, so the whole body scrolls to keep the Diff and Compare buttons reachable.
fn details(ui: &mut egui::Ui, state: &mut HistoryState, lang: Language) {
    egui::ScrollArea::vertical()
        .id_salt("file_history_details_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| details_body(ui, state, lang));
}

fn details_body(ui: &mut egui::Ui, state: &mut HistoryState, lang: Language) {
    let Some(index) = state.selected else {
        ui.label(tr(lang, "Select a revision.", "请选择一个修订版本。"));
        return;
    };
    let Some(node) = state.history.revisions.get(index).cloned() else {
        return;
    };

    ui.horizontal_wrapped(|ui| {
        ui.label(
            egui::RichText::new(trf!(
                lang,
                "Revision {revision}",
                "修订版本 {revision}",
                revision = node.revision
            ))
            .heading(),
        );
        if let Some((tag, more)) = shown_tag(&node.tags) {
            ui.label(egui::RichText::new(tag).small().color(REV_TEXT));
            if more > 0 {
                let label = if state.tags_expanded {
                    tr(lang, "Show less", "收起").to_string()
                } else {
                    trf!(lang, "+{more} more", "还有 {more} 个", more = more)
                };
                if ui.small_button(label).clicked() {
                    state.tags_expanded = !state.tags_expanded;
                }
            }
        }
        if node.branch {
            if let Some(id) = graph::branch_id(&node.revision) {
                let label = state.history.branch_label(&id).unwrap_or(&id);
                ui.label(egui::RichText::new(label).small().color(BRANCH));
            }
        } else {
            ui.label(
                egui::RichText::new(tr(lang, "trunk", "主干"))
                    .small()
                    .color(MUTED),
            );
        }
    });

    if state.tags_expanded && node.tags.len() > 1 {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("file_history_tags")
                .max_height(160.0)
                .auto_shrink([false, true])
                .show_rows(ui, 20.0, node.tags.len(), |ui, rows| {
                    for tag in &node.tags[rows] {
                        ui.label(egui::RichText::new(tag).small().color(REV_TEXT));
                    }
                });
        });
    }

    ui.label(
        egui::RichText::new(format!("{} · {}", node.author, node.date_time))
            .small()
            .color(MUTED),
    );
    ui.horizontal(|ui| {
        if node.state.is_empty() {
            ui.label(
                egui::RichText::new(tr(lang, "state unknown", "状态未知"))
                    .small()
                    .color(MUTED),
            );
        } else if node.state == "dead" {
            ui.label(
                egui::RichText::new(tr(lang, "dead", "已移除"))
                    .small()
                    .color(DEAD),
            );
        } else {
            ui.label(egui::RichText::new(&node.state).small().color(MUTED));
        }
        if let Some((added, removed)) = node.lines {
            ui.label(
                egui::RichText::new(format!("+{} −{}", added, removed))
                    .small()
                    .color(MUTED),
            );
        }
    });

    ui.separator();
    let mut message = node.message_full.as_str();
    egui::ScrollArea::vertical()
        .id_salt("file_history_message")
        .max_height(110.0)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add(
                egui::TextEdit::multiline(&mut message)
                    .desired_width(f32::INFINITY)
                    .desired_rows(4)
                    .font(egui::TextStyle::Body),
            );
        });

    ui.separator();
    let compare_label = state.pair().map(|(older, newer)| {
        trf!(
            lang,
            "Compare {older} → {newer}",
            "比较 {older} → {newer}",
            older = older,
            newer = newer
        )
    });
    ui.horizontal_wrapped(|ui| {
        if ui
            .button(tr(lang, "Copy revision", "复制修订版本"))
            .clicked()
        {
            ui.ctx().copy_text(node.revision.clone());
        }
        if let Some(label) = compare_label {
            if ui.button(label).clicked() {
                state.compare_selected();
            }
        } else if ui.button(tr(lang, "Diff…", "差异…")).clicked() {
            state.set_diff_open(true);
        }
    });
}

fn diff(ui: &mut egui::Ui, state: &mut HistoryState, lang: Language) {
    let generation = state.diff_generation;
    let focus_id = match state.diff_model.as_ref() {
        Some(model) => Some(state.diff_view.begin(ui, model, generation)),
        None => None,
    };

    let mut picked_left = None;
    let mut picked_right = None;
    let mut reload = false;
    {
        let history = &state.history;
        let left_side = state.diff_left.clone();
        let right_side = state.diff_right.clone();
        let demo = state.demo;
        let loading = state.diff_loading;
        let error = diff_error_text(&state.diff_error, lang);
        let view = &mut state.diff_view;
        let model = state.diff_model.as_ref();

        // One header row laid out like the body: the old version ends at the middle
        // divider, the new version starts where the right column starts, and the
        // buttons keep the right edge with the note beside them.
        let width = ui.available_width();
        let height = ui.spacing().interact_size.y;
        let (row, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
        let divider = row.left() + view.divider_x(width);
        // Half the nine-point drag spine plus half the arrow.
        let gap = 12.0;
        let left_zone = egui::Rect::from_min_max(row.min, egui::pos2(divider - gap, row.max.y));
        let right_zone = egui::Rect::from_min_max(egui::pos2(divider + gap, row.min.y), row.max);

        let mut left_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(left_zone)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        if let Some(side) = version_combo(
            &mut left_ui,
            "file_history_diff_left",
            &left_side,
            history,
            !demo,
            left_zone.width().clamp(96.0, 120.0),
            lang,
        ) {
            picked_left = Some(side);
        }

        ui.painter().text(
            egui::pos2(divider, row.center().y),
            egui::Align2::CENTER_CENTER,
            "→",
            egui::FontId::proportional(13.0),
            MUTED,
        );

        let mut right_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(right_zone)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        if let Some(model) = model {
            DiffView::copy_menu(&mut right_ui, model, lang);
        }
        if right_ui.button(tr(lang, "Reload", "重新加载")).clicked() {
            reload = true;
        }
        if error.is_empty() {
            if let Some(model) = model {
                view.status(&mut right_ui, model, lang);
            }
        }

        // What is left of the right column: the new version, the loading or error note,
        // then the change buttons when there is room for them beside the note.
        right_ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            let changes = model.is_some_and(|model| !model.hunks.is_empty());
            let reserve = if changes { 100.0 } else { 0.0 };
            let combo_w = (ui.available_width() - reserve).clamp(96.0, 120.0);
            if let Some(side) = version_combo(
                ui,
                "file_history_diff_right",
                &right_side,
                history,
                !demo,
                combo_w,
                lang,
            ) {
                picked_right = Some(side);
            }
            if loading {
                ui.spinner();
                ui.label(
                    egui::RichText::new(tr(lang, "Loading…", "正在加载…"))
                        .small()
                        .color(MUTED),
                );
            }
            if !error.is_empty() {
                ui.add(
                    egui::Label::new(egui::RichText::new(&error).color(DEAD))
                        .truncate()
                        .halign(egui::Align::LEFT),
                );
            }
            if changes && ui.available_width() >= 96.0 {
                let model = model.expect("the change buttons need a model");
                view.navigation(ui, model, focus_id.expect("a model has a focus id"), lang);
            }
        });
    }

    if let Some(side) = picked_left {
        state.set_side(SideSlot::Left, side);
    }
    if let Some(side) = picked_right {
        state.set_side(SideSlot::Right, side);
    }
    if reload {
        state.reload_diff();
    }

    if state.diff_model.is_none() {
        if state.diff_loading {
            ui.label(tr(lang, "Loading diff…", "正在加载差异…"));
        } else if state.diff_error.is_empty() {
            ui.label(tr(lang, "No changes.", "没有变化。"));
        } else {
            ui.label(tr(lang, "No diff available.", "没有可用的差异。"));
        }
        return;
    }
    if let Some(model) = &state.diff_model {
        state
            .diff_view
            .show_body(ui, model, focus_id.expect("a model has a focus id"), lang);
    }
}

/// One version picker: the local file and every revision the log lists. `label`
/// carries the revision's newest tag or its branch name. `width` lets a narrow window
/// keep the change buttons beside the picker.
fn version_combo(
    ui: &mut egui::Ui,
    id: &str,
    side: &Side,
    history: &History,
    enabled: bool,
    width: f32,
    lang: Language,
) -> Option<Side> {
    let mut picked = None;
    let text = match side {
        Side::WorkingCopy => tr(lang, "local", "本地").to_string(),
        Side::Revision(revision) => revision.clone(),
    };
    ui.add_enabled_ui(enabled, |ui| {
        egui::ComboBox::from_id_salt(id)
            .selected_text(egui::RichText::new(text).monospace())
            .width(width)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(
                        *side == Side::WorkingCopy,
                        tr(lang, "Local file", "本地文件"),
                    )
                    .clicked()
                {
                    picked = Some(Side::WorkingCopy);
                }
                ui.separator();
                for &index in &graph::display_order(&history.revisions) {
                    let node = &history.revisions[index];
                    let selected =
                        matches!(side, Side::Revision(revision) if *revision == node.revision);
                    if ui
                        .selectable_label(selected, version_label(history, node))
                        .clicked()
                    {
                        picked = Some(Side::Revision(node.revision.clone()));
                    }
                }
            });
    });
    picked
}

fn version_label(history: &History, node: &graph::RevNode) -> String {
    if node.branch {
        if let Some(id) = graph::branch_id(&node.revision) {
            if let Some(label) = history.branch_label(&id) {
                return format!("{}  {label}", node.revision);
            }
        }
    }
    match node.tags.first() {
        Some(tag) if node.tags.len() > 1 => {
            format!("{}  {tag} +{}", node.revision, node.tags.len() - 1)
        }
        Some(tag) => format!("{}  {tag}", node.revision),
        None => node.revision.clone(),
    }
}

fn short_date(date: &str) -> &str {
    date.get(5..).unwrap_or(date)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> HistoryState {
        let log: Vec<String> = cvsdesk::demo::SAMPLE_LOG
            .lines()
            .map(str::to_string)
            .collect();
        let history = History::parse("main.c", &log);
        HistoryState::new(
            std::path::PathBuf::from("."),
            String::new(),
            "main.c".into(),
            "1.4".into(),
            State::Unchanged,
            history,
        )
    }

    fn toolbar_texts(state: &mut HistoryState) -> Vec<String> {
        let ctx = egui::Context::default();
        crate::app::ui::fonts::install(&ctx);
        let mut action = None;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(920.0, 120.0),
                )),
                ..Default::default()
            },
            |ui| toolbar(ui, state, &mut action, Language::En),
        );
        output.textures_delta.clear();
        shape_texts(&output)
    }

    fn diff_texts(state: &mut HistoryState) -> Vec<String> {
        let ctx = egui::Context::default();
        crate::app::ui::fonts::install(&ctx);
        let mut input = egui::RawInput::default();
        input.screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1000.0, 600.0),
        ));
        let mut output = crate::app::ui::test_run(&ctx, input, |ui| diff(ui, state, Language::En));
        output.textures_delta.clear();
        shape_texts(&output)
    }

    fn details_texts(state: &mut HistoryState) -> Vec<String> {
        let ctx = egui::Context::default();
        crate::app::ui::fonts::install(&ctx);
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(620.0, 460.0),
                )),
                ..Default::default()
            },
            |ui| details(ui, state, Language::En),
        );
        output.textures_delta.clear();
        shape_texts(&output)
    }

    fn shape_texts(output: &egui::FullOutput) -> Vec<String> {
        painted_texts(output)
            .into_iter()
            .map(|(text, _)| text)
            .collect()
    }

    /// Every text in the pass and the rectangle it covers, for layout assertions.
    fn painted_texts(output: &egui::FullOutput) -> Vec<(String, egui::Rect)> {
        painted_lines(output)
            .into_iter()
            .map(|(text, rect, _)| (text, rect))
            .collect()
    }

    /// Every text, its rectangle, and whether egui had to elide it.
    fn painted_lines(output: &egui::FullOutput) -> Vec<(String, egui::Rect, bool)> {
        fn walk(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect, bool)>) {
            match shape {
                egui::Shape::Text(text) => out.push((
                    text.galley.text().to_string(),
                    egui::Rect::from_min_size(text.pos, text.galley.size()),
                    text.galley.elided,
                )),
                egui::Shape::Vec(inner) => {
                    for shape in inner {
                        walk(shape, out);
                    }
                }
                _ => {}
            }
        }
        let mut texts = Vec::new();
        for clipped in &output.shapes {
            walk(&clipped.shape, &mut texts);
        }
        texts
    }

    /// The window body without its toolbar, laid out at the window's default size.
    fn body_texts(state: &mut HistoryState) -> Vec<(String, egui::Rect)> {
        let ctx = egui::Context::default();
        crate::app::ui::fonts::install(&ctx);
        let mut input = egui::RawInput::default();
        input.screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(920.0, 650.0),
        ));
        let output = crate::app::ui::test_run(&ctx, input, |ui| body(ui, state, Language::En));
        painted_texts(&output)
    }

    /// The revision list alone, wide enough to show whole author names.
    fn list_lines(state: &mut HistoryState) -> Vec<(String, egui::Rect, bool)> {
        state.scroll_to_selected = false;
        let visible = state.visible_indices();
        let ctx = egui::Context::default();
        crate::app::ui::fonts::install(&ctx);
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 600.0),
                )),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    list(ui, state, &visible, 500.0, Language::En);
                });
            },
        );
        output.textures_delta.clear();
        painted_lines(&output)
    }

    /// The diff window's texts and painted rectangles, for layout assertions.
    fn diff_layout(
        state: &mut HistoryState,
    ) -> (Vec<(String, egui::Rect)>, Vec<egui::epaint::RectShape>) {
        let ctx = egui::Context::default();
        crate::app::ui::fonts::install(&ctx);
        let mut input = egui::RawInput::default();
        input.screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1000.0, 600.0),
        ));
        let output = crate::app::ui::test_run(&ctx, input, |ui| diff(ui, state, Language::En));

        fn walk(
            shape: &egui::Shape,
            texts: &mut Vec<(String, egui::Rect)>,
            rects: &mut Vec<egui::epaint::RectShape>,
        ) {
            match shape {
                egui::Shape::Text(text) => texts.push((
                    text.galley.text().to_string(),
                    egui::Rect::from_min_size(text.pos, text.galley.size()),
                )),
                egui::Shape::Rect(rect) => rects.push(rect.clone()),
                egui::Shape::Vec(inner) => {
                    for shape in inner {
                        walk(shape, texts, rects);
                    }
                }
                _ => {}
            }
        }
        let mut texts = Vec::new();
        let mut rects = Vec::new();
        for clipped in &output.shapes {
            walk(&clipped.shape, &mut texts, &mut rects);
        }
        (texts, rects)
    }

    fn text_rect(texts: &[(String, egui::Rect)], needle: &str) -> egui::Rect {
        texts
            .iter()
            .find(|(text, _)| text == needle)
            .map(|(_, rect)| *rect)
            .unwrap_or_else(|| panic!("the window did not draw {needle:?}"))
    }

    /// The rectangle of one row text, elision flag included.
    fn line_rect(lines: &[(String, egui::Rect, bool)], needle: &str) -> egui::Rect {
        lines
            .iter()
            .find(|(text, _, _)| text == needle)
            .map(|(_, rect, _)| *rect)
            .unwrap_or_else(|| panic!("the list did not draw {needle:?}"))
    }

    /// The smallest painted box around a text: the button or combo it sits in.
    fn widget_rect(rects: &[egui::epaint::RectShape], at: egui::Pos2) -> egui::Rect {
        rects
            .iter()
            .filter(|rect| rect.rect.contains(at))
            .min_by(|a, b| a.rect.area().total_cmp(&b.rect.area()))
            .map(|rect| rect.rect)
            .unwrap_or_else(|| panic!("no box around {at:?}"))
    }

    #[test]
    fn the_diff_demo_opens_with_both_changes() {
        let state = HistoryState::demo_diff(
            std::path::PathBuf::from("."),
            String::new(),
            "main.c".into(),
            "1.5".into(),
            sample().history,
        );

        assert!(state.diff_open, "the demo must open its diff window");
        let model = state.diff_model.as_ref().expect("the demo carries a diff");
        assert!(
            model.stats.added >= 2,
            "the demo needs an added line and a replaced line: {:?}",
            model.stats
        );
        assert!(
            model.stats.removed >= 1,
            "the replaced line needs an old side: {:?}",
            model.stats
        );
        assert!(!model.hunks.is_empty(), "the diff must mark its changes");
    }

    /// The demo window with a saved diff whose two sides match.
    fn demo_without_changes() -> HistoryState {
        let mut state = HistoryState::demo(
            std::path::PathBuf::from("."),
            String::new(),
            "main.c".into(),
            "1.4".into(),
            sample().history,
        );
        state.diff_model = Some(DiffModel::build(
            FileText::from_text("main.c @ 1.4", "same\n", "c"),
            FileText::from_text("@ 1.4", "same\n", "c"),
            DiffOptions::default(),
        ));
        state
    }

    fn index_of(state: &HistoryState, revision: &str) -> usize {
        state
            .history
            .revisions
            .iter()
            .position(|node| node.revision == revision)
            .expect("the sample log lists every revision")
    }

    #[test]
    fn a_plain_click_drops_the_second_revision() {
        let mut state = sample();
        let older = index_of(&state, "1.2");
        let another = index_of(&state, "1.3");
        state.click(older, true);
        assert_eq!(state.second, Some(older), "the control click picks it");

        state.click(another, false);

        assert_eq!(state.selected, Some(another));
        assert_eq!(state.second, None, "one row is one revision again");
    }

    #[test]
    fn a_control_click_keeps_the_first_revision_and_picks_the_second() {
        let mut state = sample();
        let first = state.selected.expect("the working revision is selected");
        let older = index_of(&state, "1.2");

        state.click(older, true);

        assert_eq!(state.selected, Some(first), "the first stays the anchor");
        assert_eq!(state.second, Some(older));
    }

    #[test]
    fn the_comparison_runs_from_the_older_revision_to_the_newer() {
        let mut state = sample();
        let older = index_of(&state, "1.2");
        let newer = index_of(&state, "1.4");
        state.click(newer, false);
        state.click(older, true);

        assert_eq!(
            state.pair(),
            Some(("1.2", "1.4")),
            "the log lists revisions newest first, so the larger row is older"
        );
    }

    #[test]
    fn the_details_offer_the_comparison_once_two_revisions_are_picked() {
        let mut state = sample();
        let older = index_of(&state, "1.2");
        state.click(older, true);

        let texts = details_texts(&mut state);

        assert!(
            texts.iter().any(|text| text == "Compare 1.2 → 1.4"),
            "the button names both ends of the comparison: {texts:?}"
        );
    }

    #[test]
    fn the_details_keep_the_plain_diff_for_one_revision() {
        let mut state = sample();
        let texts = details_texts(&mut state);

        assert!(
            texts.iter().any(|text| text == "Diff…"),
            "one revision still opens the plain diff: {texts:?}"
        );
    }

    #[test]
    fn the_details_sit_below_the_revision_list() {
        let mut state = sample();
        let texts = body_texts(&mut state);
        let list_header = text_rect(&texts, "Message");
        let date_header = text_rect(&texts, "Date");
        let details_heading = text_rect(&texts, "Revision 1.4");

        assert!(
            details_heading.top() > list_header.bottom(),
            "the details must sit under the list: {details_heading:?} {list_header:?}"
        );
        assert!(
            details_heading.left() < 100.0,
            "the details must start at the window's left edge, not in a side panel: {details_heading:?}"
        );
        assert!(
            date_header.right() > 800.0,
            "the list must use the full window width: {date_header:?}"
        );
    }

    #[test]
    fn the_history_window_has_no_status_line() {
        let mut state = sample();
        let texts = body_texts(&mut state);

        assert!(
            !texts
                .iter()
                .any(|(text, _)| text.starts_with("Local file:")),
            "the bottom status line is gone: {texts:?}"
        );
    }

    #[test]
    fn the_history_toolbar_offers_no_raw_log() {
        let mut state = sample();
        let texts = toolbar_texts(&mut state);

        assert!(
            !texts.iter().any(|text| text == "More" || text == "Raw log"),
            "the toolbar must not offer a raw log: {texts:?}"
        );
    }

    #[test]
    fn the_working_revision_is_selected_on_open() {
        let state = sample();
        assert_eq!(
            state.selected,
            state
                .history
                .revisions
                .iter()
                .position(|n| n.revision == "1.4")
        );
        assert!(
            !state.diff_open,
            "the diff waits for its window to be opened"
        );
        assert!(!state.diff_loading, "opening the window starts no diff");
        assert!(state.pending.is_none(), "no preview is queued");
        assert_eq!(state.diff_left, Side::Revision("1.3".into()));
        assert_eq!(state.diff_right, Side::Revision("1.4".into()));
    }

    #[test]
    fn the_direct_diff_compares_the_working_revision_with_the_local_file() {
        let mut state = sample();

        state.open_local_diff();

        assert!(state.diff_open, "the diff window opens");
        assert_eq!(state.diff_left, Side::Revision("1.4".into()));
        assert_eq!(state.diff_right, Side::WorkingCopy);
        assert!(state.pending.is_some(), "the preview is queued");
    }

    #[test]
    fn changing_a_side_queues_a_preview_for_the_new_pair() {
        let mut state = sample();
        state.set_diff_open(true);
        state.pending = None;
        state.diff_loading = false;

        state.set_side(SideSlot::Left, Side::Revision("1.1".into()));

        assert_eq!(state.diff_left, Side::Revision("1.1".into()));
        assert_eq!(state.diff_right, Side::Revision("1.4".into()));
        assert!(
            state.pending.is_some(),
            "the new pair waits for its preview"
        );
        assert!(state.diff_loading, "the diff pane shows its loading state");
    }

    #[test]
    fn changing_a_picker_drops_the_list_comparison() {
        let mut state = sample();
        let older = index_of(&state, "1.2");
        state.click(older, true);
        assert!(state.second.is_some(), "the list picked a second revision");

        state.set_side(SideSlot::Left, Side::Revision("1.1".into()));

        assert_eq!(
            state.second, None,
            "the pickers are the comparison now, not the list"
        );
    }

    #[test]
    fn the_initial_revision_compares_against_the_local_file() {
        let mut state = sample();
        let index = index_of(&state, "1.1");

        state.click(index, false);

        assert_eq!(state.diff_left, Side::WorkingCopy);
        assert_eq!(state.diff_right, Side::Revision("1.1".into()));
    }

    #[test]
    fn the_diff_window_offers_both_versions_as_dropdowns() {
        let mut state = sample();
        let texts = diff_texts(&mut state);

        assert!(
            texts.iter().any(|text| text == "1.3"),
            "the left default is the previous revision: {texts:?}"
        );
        assert!(
            texts.iter().any(|text| text == "1.4"),
            "the right default is the selected revision: {texts:?}"
        );
        assert!(
            !texts.iter().any(|text| text == "This revision"),
            "the old toggle must be gone: {texts:?}"
        );
        assert!(
            !texts.iter().any(|text| text.contains("Compare")),
            "the versions speak for themselves: {texts:?}"
        );
    }

    #[test]
    fn the_diff_preview_starts_only_when_its_window_opens() {
        let mut state = sample();
        state.set_diff_open(true);

        assert!(state.diff_open);
        assert!(
            state.pending.is_some(),
            "opening the diff window queues a preview"
        );
        assert!(
            state.diff_loading,
            "the diff window shows its loading state"
        );
    }

    #[test]
    fn closing_the_diff_window_cancels_the_preview() {
        let mut state = sample();
        state.set_diff_open(true);
        state.set_diff_open(false);

        assert!(!state.diff_open);
        assert!(state.pending.is_none(), "the debounce is dropped");
        assert!(!state.diff_loading, "the spinner stops");
    }

    /// The OS close button arrives as a viewport event, not as the old egui window's
    /// `open` flag. `show` must translate it into `DialogAction::Close`.
    fn close_requested_input(size: egui::Vec2) -> egui::RawInput {
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            ..Default::default()
        };
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .expect("every raw input carries the root viewport")
            .events
            .push(egui::ViewportEvent::Close);
        input
    }

    #[test]
    fn closing_the_history_window_closes_the_dialog() {
        let mut state = sample();
        let ctx = egui::Context::default();
        crate::app::ui::fonts::install(&ctx);
        let input = close_requested_input(egui::vec2(920.0, 650.0));

        let mut action = None;
        crate::app::ui::test_run(&ctx, input, |ui| {
            action = show(ui.ctx(), &mut state, &[], false, false, Language::En);
        });

        assert!(
            matches!(action, Some(DialogAction::Close)),
            "the dialog must close when its window does"
        );
    }

    #[test]
    fn closing_the_diff_window_stops_its_preview() {
        let mut state = sample();
        state.set_diff_open(true);
        let ctx = egui::Context::default();
        crate::app::ui::fonts::install(&ctx);
        let input = close_requested_input(egui::vec2(1100.0, 650.0));

        crate::app::ui::test_run(&ctx, input, |ui| {
            let _ = show(ui.ctx(), &mut state, &[], false, false, Language::En);
        });

        assert!(!state.diff_open, "the diff must close when its window does");
        assert!(state.pending.is_none(), "the debounce is dropped");
        assert!(!state.diff_loading, "the spinner stops");
    }

    fn window_layer(viewport: egui::ViewportId) -> egui::LayerId {
        // `Window::from_viewport` names the area after the viewport, so the memory
        // tells whether that window was shown in the pass.
        egui::LayerId::new(egui::Order::Middle, egui::Id::unique(viewport))
    }

    #[test]
    fn a_diff_dialog_draws_only_the_diff_window() {
        let mut state = sample();
        state.open_local_diff();
        let ctx = egui::Context::default();
        crate::app::ui::fonts::install(&ctx);
        let mut input = egui::RawInput::default();
        input.screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1100.0, 650.0),
        ));

        crate::app::ui::test_run(&ctx, input, |ui| {
            let _ = show_diff(ui.ctx(), &mut state, &[], false, false, Language::En);
        });

        let diff_shown = ctx.memory(|m| m.areas().is_visible(&window_layer(diff_viewport_id())));
        let history_shown =
            ctx.memory(|m| m.areas().is_visible(&window_layer(history_viewport_id())));
        assert!(diff_shown, "the diff window must open");
        assert!(
            !history_shown,
            "the diff must not bring its File History window"
        );
    }

    #[test]
    fn a_diff_dialog_closes_with_its_only_window() {
        let mut state = sample();
        state.open_local_diff();
        state.set_diff_open(false);
        let ctx = egui::Context::default();
        crate::app::ui::fonts::install(&ctx);
        let mut input = egui::RawInput::default();
        input.screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1100.0, 650.0),
        ));

        let mut action = None;
        crate::app::ui::test_run(&ctx, input, |ui| {
            action = show_diff(ui.ctx(), &mut state, &[], false, false, Language::En);
        });

        assert!(
            matches!(action, Some(DialogAction::Close)),
            "closing the diff window must close the dialog"
        );
    }

    #[test]
    fn a_prewarm_pass_keeps_the_diff_preview_idle() {
        let mut state = sample();
        let ctx = egui::Context::default();
        crate::app::ui::fonts::install(&ctx);
        let mut input = egui::RawInput::default();
        input.screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(920.0, 650.0),
        ));

        // A normal run keeps the diff window warm from the first frame. That pass must
        // not look like an opened window: no preview may start before the user asks.
        crate::app::ui::test_run(&ctx, input, |ui| {
            let _ = show(ui.ctx(), &mut state, &[], true, false, Language::En);
        });

        assert!(!state.diff_open, "prewarming must not open the window");
        assert!(state.pending.is_none(), "prewarming runs no diff");
        assert!(!state.diff_loading, "the spinner stays still");
        assert!(state.diff_model.is_none());
    }

    #[test]
    fn selecting_with_the_diff_closed_keeps_the_preview_idle() {
        let mut state = sample();
        let index = state
            .history
            .revisions
            .iter()
            .position(|node| node.revision == "1.3")
            .expect("the sample has 1.3");

        state.click(index, false);

        assert_eq!(state.selected, Some(index));
        assert!(state.pending.is_none(), "a closed diff runs nothing");
        assert!(!state.diff_loading);
        assert!(state.diff_model.is_none());
    }

    #[test]
    fn the_graph_order_keeps_the_working_selection_visible() {
        let mut state = sample();
        let visible = state.visible_indices();
        assert!(
            visible.contains(&state.selected.expect("the sample selects a revision")),
            "display order must include the selected revision: {visible:?}"
        );
        state.ensure_visible(&visible);
        assert_eq!(
            state.history.revisions[state.selected.expect("still selected")].revision,
            "1.4"
        );
    }

    #[test]
    fn selecting_another_revision_queues_a_fresh_diff_while_open() {
        let mut state = sample();
        state.set_diff_open(true);
        state.selected = Some(0);
        state.pending = None;
        state.diff_loading = false;

        let index = state
            .history
            .revisions
            .iter()
            .position(|node| node.revision == "1.3")
            .expect("the sample has 1.3");
        state.click(index, false);

        assert_eq!(state.selected, Some(index));
        assert_eq!(state.diff_left, Side::Revision("1.2".into()));
        assert_eq!(state.diff_right, Side::Revision("1.3".into()));
        assert!(
            state.pending.is_some(),
            "the preview waits for the debounce"
        );
        assert!(state.diff_loading, "the diff pane shows its loading state");
    }

    #[test]
    fn the_demo_diff_window_draws_both_complete_versions() {
        let mut state = HistoryState::demo(
            std::path::PathBuf::from("."),
            String::new(),
            "main.c".into(),
            "1.4".into(),
            sample().history,
        );
        let ctx = egui::Context::default();
        crate::app::ui::fonts::install(&ctx);
        let mut input = egui::RawInput::default();
        input.screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1000.0, 600.0),
        ));
        let output = crate::app::ui::test_run(&ctx, input, |ui| diff(ui, &mut state, Language::En));

        fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(text) => out.push(text.galley.text().to_string()),
                egui::Shape::Vec(inner) => {
                    for shape in inner {
                        walk(shape, out);
                    }
                }
                _ => {}
            }
        }
        let mut texts = Vec::new();
        for clipped in &output.shapes {
            walk(&clipped.shape, &mut texts);
        }
        for expected in [
            "1.4",
            "1.5",
            "        if (*text == ' ') {",
            "        if (*text == ' ' || *text == '\\t') {",
            "        fprintf(stderr, \"usage: %s <text>\\n\", argv[0]);",
        ] {
            assert!(
                texts.iter().any(|text| text == expected),
                "the diff window did not draw {expected:?}: {texts:?}"
            );
        }
    }

    #[test]
    fn the_diff_header_puts_each_version_above_its_column() {
        let mut state = demo_without_changes();
        let (texts, rects) = diff_layout(&mut state);
        let left = widget_rect(&rects, text_rect(&texts, "1.4").center());
        let right = widget_rect(&rects, text_rect(&texts, "1.5").center());

        assert!(
            (460.0..500.0).contains(&left.right()),
            "the old version does not end at the divider: {left:?}"
        );
        assert!(
            (495.0..535.0).contains(&right.left()),
            "the new version does not start at the right column: {right:?}"
        );
    }

    #[test]
    fn the_diff_header_ends_with_the_note_reload_and_copy() {
        let mut state = demo_without_changes();
        let (texts, rects) = diff_layout(&mut state);
        let note = text_rect(&texts, "No changes.");
        let reload = text_rect(&texts, "Reload");
        let copy = text_rect(&texts, "Copy");

        assert!(
            note.right() <= reload.left(),
            "the note is not left of Reload: {note:?} {reload:?}"
        );
        assert!(
            reload.right() <= copy.left(),
            "Reload is not left of Copy: {reload:?} {copy:?}"
        );
        assert!(
            (note.center().y - copy.center().y).abs() < 1.0,
            "the header controls sit on different lines: {note:?} {reload:?} {copy:?}"
        );

        let reload_box = widget_rect(&rects, reload.center());
        let copy_box = widget_rect(&rects, copy.center());
        assert_eq!(
            reload_box.height(),
            copy_box.height(),
            "Reload is not the same height as Copy: {reload_box:?} {copy_box:?}"
        );
    }

    #[test]
    fn filtering_keeps_the_selection_when_it_is_still_visible() {
        let mut state = sample();
        let visible = state.visible_indices();
        state.ensure_visible(&visible);
        let selected = state.selected;
        state.filter = "Tidy".into();
        let visible = state.visible_indices();
        assert_eq!(visible.len(), 1);
        state.ensure_visible(&visible);
        assert_ne!(state.selected, selected, "the old selection is hidden");
        assert_eq!(
            state.history.revisions[state.selected.unwrap()].revision,
            "1.5"
        );
    }

    #[test]
    fn a_branch_filter_shows_only_that_lane() {
        let mut state = sample();
        state.branch_filter = BranchFilter::Branch("1.2.4".into());
        let visible = state.visible_indices();
        assert_eq!(visible.len(), 2);
        assert!(visible
            .iter()
            .all(|index| state.history.revisions[*index].branch));
        assert!(visible.iter().all(|index| graph::branch_id(
            &state.history.revisions[*index].revision
        )
        .as_deref()
            == Some("1.2.4")));
    }

    #[test]
    fn only_the_newest_tag_and_a_count_are_shown() {
        // `cvs log` lists tags newest first, so the first name is the newest one. Sorting
        // by name would pick `Z_oldest` here, which is the tag created first.
        let tags: Vec<String> = [
            "BSC_PD_20261126_1",
            "BSC_PD_20260820_1",
            "BSC_GK602526_1_CHENSHAOYU",
            "Z_oldest",
        ]
        .iter()
        .map(|tag| tag.to_string())
        .collect();

        assert_eq!(
            shown_tag(&tags),
            Some(("BSC_PD_20261126_1", 3)),
            "the first name is the newest tag"
        );
        assert_eq!(shown_tag(&tags[1..]), Some(("BSC_PD_20260820_1", 2)));
        assert_eq!(shown_tag(&tags[3..]), Some(("Z_oldest", 0)));
        assert_eq!(shown_tag(&[]), None);
    }

    #[test]
    fn choosing_another_revision_collapses_the_full_tag_list() {
        let mut state = sample();
        state.tags_expanded = true;
        let index = state
            .history
            .revisions
            .iter()
            .position(|node| node.revision == "1.3")
            .expect("the sample has 1.3");

        state.click(index, false);

        assert!(!state.tags_expanded, "the next revision starts compact");
    }

    #[test]
    fn the_filter_text_is_ready_with_tags_and_branch_labels() {
        let state = sample();
        let texts = search_texts(&state.history);
        let index = |revision: &str| {
            state
                .history
                .revisions
                .iter()
                .position(|node| node.revision == revision)
                .expect("the sample has the revision")
        };

        assert!(texts[index("1.4")].contains("release_1_4"));
        assert!(
            texts[index("1.2.4.1")].contains("vendor_acme"),
            "a branch lane is found by its tag too: {}",
            texts[index("1.2.4.1")]
        );
    }

    #[test]
    fn a_long_message_stops_before_the_author_column() {
        let mut state = sample();
        let index = state
            .history
            .revisions
            .iter()
            .position(|node| node.revision == "1.4")
            .expect("the sample has 1.4");
        state.history.revisions[index].message =
            "这段示例消息写得很长，用来验证列表里的长消息会被截断，并且不会盖住作者列".repeat(6);
        state.history.revisions[index].author = "ann".into();
        state.selected = Some(index);
        state.scroll_to_selected = false;
        let visible = state.visible_indices();

        let ctx = egui::Context::default();
        crate::app::ui::fonts::install(&ctx);
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 600.0),
                )),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    list(ui, &mut state, &visible, 500.0, Language::En);
                });
            },
        );
        output.textures_delta.clear();

        fn walk(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
            match shape {
                egui::Shape::Text(text) => out.push((
                    text.galley.text().to_string(),
                    egui::Rect::from_min_size(text.pos, text.galley.size()),
                )),
                egui::Shape::Vec(inner) => {
                    for shape in inner {
                        walk(shape, out);
                    }
                }
                _ => {}
            }
        }
        let mut texts = Vec::new();
        for clipped in &output.shapes {
            walk(&clipped.shape, &mut texts);
        }

        let message = texts
            .iter()
            .find(|(text, _)| text.starts_with("这段示例消息"))
            .expect("the row paints its message");
        let author = texts
            .iter()
            .find(|(text, _)| text == "ann")
            .expect("the row paints its author");
        assert!(
            message.1.right() <= author.1.left() + 0.5,
            "the message overlaps the author: message right {}, author left {}",
            message.1.right(),
            author.1.left()
        );
    }

    #[test]
    fn a_normal_author_name_is_not_cut_short() {
        let mut state = sample();
        let index = index_of(&state, "1.4");
        // Long enough to fail the old ten-cell cut, built from the sample author.
        state.history.revisions[index].author = "ann".repeat(4);
        state.selected = Some(index);

        let texts = list_lines(&mut state);

        assert!(
            texts.iter().any(|(text, _, _)| text == "annannannann"),
            "the author column must show the whole name: {texts:?}"
        );
    }

    #[test]
    fn a_very_long_author_name_is_elided_before_the_message() {
        let mut state = sample();
        let index = index_of(&state, "1.4");
        state.history.revisions[index].author = "ann".repeat(20);
        state.history.revisions[index].message = "Short message".into();
        state.selected = Some(index);

        let texts = list_lines(&mut state);
        let author = texts
            .iter()
            .find(|(text, _, _)| text.starts_with("annann"))
            .expect("the row paints its author");
        let message = texts
            .iter()
            .find(|(text, _, _)| text == "Short message")
            .expect("the row paints its message");

        assert!(author.2, "a name past the budget is elided: {:?}", author.0);
        assert!(
            (180.0..=220.5).contains(&author.1.width()),
            "the elided author should use the 220 px budget: {author:?}"
        );
        assert!(
            message.1.right() <= author.1.left() - 7.5,
            "the message overlaps the author: message right {}, author left {}",
            message.1.right(),
            author.1.left()
        );
    }

    #[test]
    fn a_long_chinese_message_is_cut_to_the_pixels_it_may_use() {
        let ctx = egui::Context::default();
        crate::app::ui::fonts::install(&ctx);
        // Fonts only exist after the first frame has run.
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(400.0, 200.0),
                )),
                ..Default::default()
            },
            |_ui| {},
        );
        output.textures_delta.clear();
        let job = one_line_job(
            "这段中文示例写得很长，应该被省略号截断",
            egui::FontId::proportional(14.0),
            120.0,
            MESSAGE,
        );
        let galley = ctx.fonts_mut(|fonts| fonts.layout_job(job));

        assert!(
            galley.size().x <= 120.5,
            "the message must stay inside its column: {} px",
            galley.size().x
        );
        assert!(galley.elided, "long text ends in an ellipsis");
    }

    #[test]
    fn a_lane_span_starts_and_ends_at_the_node_in_its_row() {
        assert_eq!(lane_span(0, 0, 3), Some((false, true)));
        assert_eq!(lane_span(1, 0, 3), Some((true, true)));
        assert_eq!(lane_span(3, 0, 3), Some((true, false)));
        assert_eq!(lane_span(2, 2, 2), None);
        assert_eq!(lane_span(1, 2, 3), None);
        assert_eq!(lane_span(4, 2, 3), None);
    }

    #[test]
    fn the_fork_arc_starts_and_ends_on_the_two_lanes() {
        let arc = fork_arc(33.0, 42.0, FORK_RADIUS);
        assert_eq!(arc.first().copied(), Some(egui::pos2(33.0, 38.0)));
        assert_eq!(arc.last().copied(), Some(egui::pos2(29.0, 42.0)));
        let centre = egui::pos2(29.0, 38.0);
        for point in &arc {
            assert!(
                (point.distance(centre) - FORK_RADIUS).abs() < 0.001,
                "{point:?} is not on the quarter circle"
            );
        }
    }

    /// The vertical line segments of one colour, as (top, bottom) screen y values.
    fn verticals(output: &egui::FullOutput, color: egui::Color32) -> Vec<(f32, f32)> {
        fn walk(shape: &egui::Shape, color: egui::Color32, out: &mut Vec<(f32, f32)>) {
            match shape {
                egui::Shape::LineSegment { points, stroke }
                    if stroke.color == color && (points[0].x - points[1].x).abs() < 0.01 =>
                {
                    out.push((points[0].y.min(points[1].y), points[0].y.max(points[1].y)));
                }
                egui::Shape::Vec(inner) => {
                    for shape in inner {
                        walk(shape, color, out);
                    }
                }
                _ => {}
            }
        }
        let mut out = Vec::new();
        for clipped in &output.shapes {
            walk(&clipped.shape, color, &mut out);
        }
        out
    }

    fn in_row(segments: &[(f32, f32)], rect: egui::Rect) -> Option<(f32, f32)> {
        segments
            .iter()
            .copied()
            .find(|(top, bottom)| *top >= rect.top() - 0.1 && *bottom <= rect.bottom() + 0.1)
    }

    #[test]
    fn branch_lanes_connect_their_nodes_without_joining_the_next_branch() {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 800.0),
            )),
            ..Default::default()
        };
        let trunk = [0usize, 1, 3, 6, 7];
        let branches = [(1usize, 2usize, 3usize, true), (1, 4, 6, true)];
        let mut rects = Vec::new();
        let mut output = ctx.run_ui(input, |ui| {
            for row in [0usize, 3, 4, 7] {
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(200.0, ROW_H), egui::Sense::hover());
                rects.push((row, rect));
                let lane = if row == 3 || row == 4 { 1 } else { 0 };
                draw_lanes(ui.painter(), rect, row, lane, &trunk, &branches);
            }
        });
        output.textures_delta.clear();

        let green = verticals(&output, BRANCH);
        let fork = rects[1].1;
        let branch_end = in_row(&green, fork).expect("the fork row has a green lane");
        assert!(
            (branch_end.1 - (fork.center().y - FORK_RADIUS)).abs() < 0.5,
            "the lane stops where the rounded turn into the fork starts: {branch_end:?} in {fork:?}"
        );

        let next = rects[2].1;
        let branch_start = in_row(&green, next).expect("the next branch starts with a green lane");
        assert!(
            (branch_start.0 - next.center().y).abs() < 0.5,
            "the next lane starts at its own node: {branch_start:?} in {next:?}"
        );

        let blue = verticals(&output, TRUNK);
        let first = rects[0].1;
        let trunk_start = in_row(&blue, first).expect("the first trunk row has a blue lane");
        assert!(
            (trunk_start.0 - first.center().y).abs() < 0.5,
            "the trunk starts at its newest node: {trunk_start:?} in {first:?}"
        );

        let last = rects[3].1;
        let trunk_end = in_row(&blue, last).expect("the last trunk row has a blue lane");
        assert!(
            (trunk_end.1 - last.center().y).abs() < 0.5,
            "the trunk ends at its oldest node: {trunk_end:?} in {last:?}"
        );
    }

    #[test]
    fn the_painted_branch_lanes_are_continuous_within_each_branch() {
        let mut state = sample();
        state.scroll_to_selected = false;
        let visible = state.visible_indices();
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 800.0),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default()
                .show(ui, |ui| list(ui, &mut state, &visible, 500.0, Language::En));
        });
        output.textures_delta.clear();

        let mut green: Vec<(f32, f32)> = verticals(&output, BRANCH);
        green.sort_by(|a, b| a.0.total_cmp(&b.0));
        assert!(
            green.len() >= 5,
            "the sample paints both branch runs: {green:?}"
        );
        let gaps: Vec<f32> = green.windows(2).map(|pair| pair[1].0 - pair[0].1).collect();
        let unbroken = gaps.iter().filter(|gap| **gap < 0.1).count();
        let breaks = gaps.iter().filter(|gap| **gap > 0.1).count();
        assert_eq!(
            unbroken,
            green.len() - 2,
            "the rows inside a branch touch each other: {gaps:?}"
        );
        assert_eq!(
            breaks, 1,
            "only the break between the two branches remains: {gaps:?}"
        );
    }

    #[test]
    fn the_working_and_latest_badges_sit_right_after_the_revision_number() {
        let mut state = sample();
        let texts = list_lines(&mut state);

        let working_rev = line_rect(&texts, "1.4");
        let working = line_rect(&texts, "working");
        let latest_rev = line_rect(&texts, "1.5");
        let latest = line_rect(&texts, "latest");

        assert!(
            (working.left() - working_rev.right() - 6.0).abs() < 1.0,
            "working does not hug its revision: {working:?} {working_rev:?}"
        );
        assert!(
            (latest.left() - latest_rev.right() - 6.0).abs() < 1.0,
            "latest does not hug its revision: {latest:?} {latest_rev:?}"
        );
    }

    #[test]
    fn the_message_column_starts_at_the_same_x_on_every_row() {
        let mut state = sample();
        let texts = list_lines(&mut state);

        let tagged = line_rect(&texts, "Add the sample project");
        let plain = line_rect(&texts, "Fix the misplaced brace");

        assert!(
            (tagged.left() - plain.left()).abs() < 0.5,
            "a tag pushed the message right: tagged {tagged:?}, plain {plain:?}"
        );
    }

    #[test]
    fn the_tag_header_appears_only_when_the_file_has_tags() {
        let mut state = sample();
        let texts = list_lines(&mut state);
        let header = line_rect(&texts, "Tag");
        let tag = line_rect(&texts, "release_1_4");
        let revision = line_rect(&texts, "1.4");
        let message = line_rect(&texts, "Add the sample project");

        assert!(
            header.left() > revision.left(),
            "the Tag header must sit right of the revision column: {header:?} {revision:?}"
        );
        assert!(
            tag.left() >= header.left() && tag.right() < message.left(),
            "the tag must sit between the revision and the message: {tag:?} {message:?}"
        );

        state.history.tags.clear();
        for node in &mut state.history.revisions {
            node.tags.clear();
        }
        let texts = list_lines(&mut state);
        assert!(
            !texts.iter().any(|(text, _, _)| text == "Tag"),
            "a file without tags must not reserve a Tag column: {texts:?}"
        );
    }

    #[test]
    fn working_and_latest_share_the_revision_cell_when_they_meet() {
        let mut state = sample();
        state.working = "1.5".into();
        let texts = list_lines(&mut state);

        let revision = line_rect(&texts, "1.5");
        let working = line_rect(&texts, "working");
        let latest = line_rect(&texts, "latest");
        let message = line_rect(&texts, "Tidy the message text");

        assert!(
            (working.left() - revision.right() - 6.0).abs() < 1.0,
            "working does not hug the revision: {working:?} {revision:?}"
        );
        assert!(
            (latest.left() - working.right() - 5.0).abs() < 1.0,
            "the badges overlap or drift apart: {working:?} {latest:?}"
        );
        assert!(
            latest.right() <= message.left(),
            "the badges take room from the message: {latest:?} {message:?}"
        );
    }

    #[test]
    fn the_dead_badge_stays_in_the_revision_cell() {
        let mut state = sample();
        let index = index_of(&state, "1.3");
        state.history.revisions[index].state = "dead".into();
        let texts = list_lines(&mut state);

        let revision = line_rect(&texts, "1.3");
        let dead = line_rect(&texts, "dead");
        let message = line_rect(&texts, "Fix the misplaced brace");

        assert!(
            (dead.left() - revision.right() - 6.0).abs() < 1.0,
            "dead does not hug its revision: {dead:?} {revision:?}"
        );
        assert!(
            dead.right() <= message.left(),
            "dead takes room from the message: {dead:?} {message:?}"
        );
    }

    #[test]
    fn a_long_tag_is_elided_inside_the_tag_column() {
        let mut state = sample();
        let index = index_of(&state, "1.4");
        state.history.revisions[index].tags =
            vec!["sample_release_candidate_tag_2026_11_30".into()];
        let texts = list_lines(&mut state);

        let tag = texts
            .iter()
            .find(|(text, _, _)| text.starts_with("sample_release"))
            .expect("the row paints its tag");
        let message = line_rect(&texts, "Add the sample project");

        assert!(
            tag.0.ends_with('…'),
            "a tag wider than its column ends in an ellipsis: {tag:?}"
        );
        assert!(
            tag.1.right() <= message.left(),
            "the tag runs into the message column: {tag:?} {message:?}"
        );
    }

    #[test]
    fn the_revision_column_stops_at_the_safety_cap() {
        let mut state = sample();
        let index = index_of(&state, "1.2.4.1");
        state.history.revisions[index].revision = "1.2.4.10.2.1".into();
        state.history.revisions[index].state = "dead".into();
        state.working = "1.2.4.10.2.1".into();
        state.history.tags.clear();
        for node in &mut state.history.revisions {
            node.tags.clear();
        }

        let texts = list_lines(&mut state);
        let revision = line_rect(&texts, "1.2.4.10.2.1");
        let message = line_rect(&texts, "Vendor fix, first round");
        let start = message.left() - revision.left();

        assert!(
            (161.0..=163.0).contains(&start),
            "the revision column must stop at its 150 px cap plus the 12 px gap: {start} px"
        );
    }
}
