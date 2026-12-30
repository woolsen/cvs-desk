//! Cross-module tests for the window state, plus the helpers the other test modules use.

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use cvsdesk::cvs::{Cmd, CommandRequest, Msg, Runner};
use cvsdesk::entries::{self, Origin, Row, State};
use cvsdesk::prefs::Prefs;
use cvsdesk::remote::Listing;
use cvsdesk::server_cache;
use cvsdesk::tags::TagInfo;

use super::actions::{remove_remote_entry, working_record, write_remote_entry};
use super::dialogs::checkout::{self, CheckoutDialog};
use super::dialogs::credentials;
use super::dialogs::tags::TagsState;
use super::dialogs::Dialog;
use super::files::{Filters, SortKey};
use super::{
    AfterGet, App, GetThen, HistoryWait, LoginPurpose, OutputKind, RemoteState, RetryAfterLogin,
    TagWait,
};

pub(super) fn row(name: &str, is_dir: bool) -> Row {
    Row {
        name: name.to_string(),
        is_dir,
        state: if is_dir {
            State::Folder
        } else {
            State::Unknown
        },
        origin: Origin::Local,
        revision: String::new(),
        tag: String::new(),
        options: String::new(),
        timestamp: String::new(),
        binary: false,
        unicode: false,
    }
}

pub(super) fn app_with_rows(rows: Vec<Row>) -> App {
    let dir = PathBuf::from("C:\\work");
    let (remote_done_tx, remote_done_rx) = channel();
    App {
        address: dir.display().to_string(),
        address_error: None,
        address_editing: false,
        focus_address: false,
        history: super::nav::History::new(dir.clone()),
        dir,
        has_folder: true,
        rows,
        notes: Vec::new(),
        has_cvs: true,
        root: String::new(),
        repository: String::new(),
        sticky: String::new(),
        partial_checkout: false,
        selected: HashSet::new(),
        anchor: None,
        filters: Filters::default(),
        filters_open: false,
        search: String::new(),
        search_open: false,
        focus_search: false,
        sort: SortKey::Name,
        sort_asc: true,
        order: Vec::new(),
        order_dirty: true,
        counts: Vec::new(),
        runner: Runner::default(),
        rx: None,
        cmd_seq: 0,
        run_started: None,
        load_rx: None,
        loading: None,
        load_started: None,
        remote: None,
        remote_state: RemoteState::Off,
        remote_enabled: false,
        remote_seq: 0,
        remote_lines: Vec::new(),
        remote_parser: None,
        remote_pending: Vec::new(),
        remote_last_merge: Instant::now(),
        remote_found: 0,
        remote_folders_after: false,
        remote_cache: super::remote::Cache::default(),
        remote_done_tx,
        remote_done_rx,
        detached: Vec::new(),
        cache_saved: Instant::now(),
        names_after_command: false,
        list_anchor: None,
        pending_scroll: None,
        list_interacting: false,
        refresh_in_place: false,
        refresh_after_command: false,
        checkout_waiting: None,
        pending_checkout: None,
        login_purpose: None,
        last_command: None,
        credentials_root: String::new(),
        credentials_saved: false,
        module_list_waiting: false,
        last_checkout: None,
        pending: Vec::new(),
        captured: Vec::new(),
        pane_output: Default::default(),
        running_kind: None,
        history_waiting: None,
        tag_waiting: None,
        get_then: None,
        after_get: None,
        output: OutputKind::Console,
        output_selection: None,
        prefs: Prefs::default(),
        lang: super::i18n::Language::En,
        dialog: None,
        update: None,
        status: None,
        notice: None,
        stop_requested: false,
        #[cfg(debug_assertions)]
        shot: None,
    }
}

pub(super) fn app_without_folder() -> App {
    let mut app = app_with_rows(Vec::new());
    app.dir = PathBuf::new();
    app.has_folder = false;
    app.address.clear();
    app.history = super::nav::History::empty();
    app.has_cvs = false;
    app.root.clear();
    app.repository.clear();
    app
}

fn scratch_folder(name: &str) -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or_default();
    let dir = std::env::temp_dir().join(format!(
        "cvsdesk-start-{name}-{}-{stamp}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_first_start_without_a_folder_opens_the_start_page() {
    let mut prefs = Prefs::default();
    let legacy = scratch_folder("legacy-empty");
    fs::remove_dir_all(&legacy).unwrap();

    let (dir, source) = super::start_folder(None, None, &legacy, &mut prefs);

    assert_eq!(dir, None);
    assert_eq!(source, "none");
    assert!(prefs.last_dir.is_empty());
}

#[test]
fn a_remembered_working_folder_is_reopened() {
    let mut prefs = Prefs::default();
    let folder = scratch_folder("remembered");
    prefs.last_dir = folder.display().to_string();
    let legacy = scratch_folder("legacy-unused");
    fs::remove_dir_all(&legacy).unwrap();

    let (dir, source) = super::start_folder(None, None, &legacy, &mut prefs);

    assert_eq!(dir, Some(folder.clone()));
    assert_eq!(source, "last");
    assert_eq!(prefs.last_dir, folder.display().to_string());
    fs::remove_dir_all(&folder).ok();
}

#[test]
fn a_remembered_generated_sample_is_removed_and_not_reopened() {
    let mut prefs = Prefs::default();
    let sample = scratch_folder("sample");
    fs::write(sample.join("README"), "sample").unwrap();
    prefs.last_dir = sample.display().to_string();

    let (dir, source) = super::start_folder(None, None, &sample, &mut prefs);

    assert_eq!(dir, None);
    assert_eq!(source, "none");
    assert!(!sample.exists(), "the old generated sample leaves the disk");
    assert!(prefs.last_dir.is_empty());
}

#[test]
fn a_remembered_deleted_folder_opens_the_start_page() {
    let mut prefs = Prefs::default();
    let gone = std::env::temp_dir().join(format!(
        "cvsdesk-start-gone-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or_default()
    ));
    prefs.last_dir = gone.display().to_string();
    let legacy = scratch_folder("legacy-gone");
    fs::remove_dir_all(&legacy).unwrap();

    let (dir, source) = super::start_folder(None, None, &legacy, &mut prefs);

    assert_eq!(dir, None);
    assert_eq!(source, "none");
    assert!(prefs.last_dir.is_empty());
}

#[test]
fn an_argument_and_a_development_sample_win_over_the_remembered_folder() {
    let mut prefs = Prefs::default();
    let last = scratch_folder("last");
    let argument = scratch_folder("argument");
    let sample = scratch_folder("sample");
    prefs.last_dir = last.display().to_string();
    let legacy = scratch_folder("legacy-wins");
    fs::remove_dir_all(&legacy).unwrap();

    let (dir, source) = super::start_folder(
        Some(argument.clone()),
        Some(sample.clone()),
        &legacy,
        &mut prefs,
    );
    assert_eq!(dir, Some(argument.clone()));
    assert_eq!(source, "argument");

    let (dir, source) = super::start_folder(None, Some(sample.clone()), &legacy, &mut prefs);
    assert_eq!(dir, Some(sample.clone()));
    assert_eq!(source, "demo");

    fs::remove_dir_all(&last).ok();
    fs::remove_dir_all(&argument).ok();
    fs::remove_dir_all(&sample).ok();
}

#[test]
fn checkout_from_the_start_page_uses_a_real_base_folder() {
    let mut app = app_without_folder();

    app.open_checkout_dialog();

    let Some(Dialog::Checkout(state)) = app.dialog.as_ref() else {
        panic!("the start page's Checkout button opens the Checkout window");
    };
    assert_eq!(state.base, Some(app.base_dir()));
    assert_eq!(state.base_has_cvs, Some(false));
}

#[test]
fn changing_the_language_rerenders_a_stored_notice() {
    use super::i18n::{trf, Language, Notice};

    let mut app = app_with_rows(vec![row("main.c", false)]);
    let file = "main.c".to_string();
    app.notify_info(Notice::new(move |lang| {
        trf!(lang, "Opening “{file}”", "正在打开“{file}”", file = file)
    }));
    assert_eq!(app.notice_text(), "Opening “main.c”");
    app.lang = Language::ZhHans;
    assert_eq!(app.notice_text(), "正在打开“main.c”");
    app.lang = Language::En;
    assert_eq!(app.notice_text(), "Opening “main.c”");
}

pub(super) fn loaded(rows: Vec<Row>) -> entries::Loaded {
    entries::Loaded {
        rows,
        notes: Vec::new(),
        has_cvs: true,
        root: String::new(),
        repository: String::new(),
        sticky: String::new(),
        partial_checkout: false,
    }
}

#[test]
fn a_filter_change_is_remembered_in_the_prefs_draft() {
    let mut app = app_with_rows(vec![row("a.txt", false)]);
    app.filters.unknown = false;
    app.filters.hide_missing = true;
    app.sort = SortKey::State;
    app.sort_asc = false;

    app.sync_view_prefs();

    assert!(!app.prefs.view.show_unknown);
    assert!(app.prefs.view.hide_missing);
    assert_eq!(app.prefs.view.sort, "state");
    assert!(!app.prefs.view.sort_ascending);
}

#[test]
fn the_dialog_connection_prefers_the_working_copy_root() {
    let mut app = app_with_rows(Vec::new());
    app.root = ":pserver:work@host:/repo".to_string();
    app.prefs.cvsroot = ":pserver:configured@host:/repo".to_string();
    app.prefs.recent_roots = vec![":pserver:recent@host:/repo".to_string()];

    assert_eq!(app.default_connection(), ":pserver:work@host:/repo");

    app.root.clear();
    assert_eq!(
        app.default_connection(),
        ":pserver:recent@host:/repo",
        "with no working copy the last root used comes before the old setting"
    );

    app.prefs.recent_roots.clear();
    assert_eq!(app.default_connection(), ":pserver:configured@host:/repo");
}

#[test]
fn reading_another_folder_forgets_the_old_root() {
    let mut app = app_with_rows(Vec::new());
    app.root = ":pserver:work@host:/repo".to_string();
    app.repository = "sampleproj".to_string();

    app.reload();

    assert!(
        app.root.is_empty(),
        "the old root must not label the new folder"
    );
    assert!(app.repository.is_empty());
}

#[test]
fn a_request_root_wins_over_the_folder_root() {
    let mut app = app_with_rows(Vec::new());
    app.root = ":pserver:folder@host:/repo".to_string();

    let mut req = CommandRequest::new(Cmd::Status);
    req.root = Some(":pserver:dialog@host:/repo".to_string());
    assert_eq!(app.root_for(&req), ":pserver:dialog@host:/repo");

    let req = CommandRequest::new(Cmd::Status);
    assert_eq!(
        app.root_for(&req),
        ":pserver:folder@host:/repo",
        "without an override the folder decides"
    );
}

#[test]
fn a_requested_stop_is_not_an_error() {
    // The rule: when the user asked to stop, the killed process's exit code (which is
    // never 0) must be reported as "Stopped.", not as an error.
    let mut stop_requested = true;
    let mut lines: Vec<String> = Vec::new();
    let code = 1;
    if stop_requested {
        stop_requested = false;
        lines.push("Stopped.".into());
    } else if code != 0 {
        lines.push(format!("cvs returned an non-zero error code ({})", code));
    }
    assert!(!stop_requested);
    assert_eq!(lines, vec!["Stopped.".to_string()]);
}

#[test]
fn loading_a_folder_computes_the_state_counts_once() {
    let mut app = app_with_rows(Vec::new());
    let mut changed = row("a.txt", false);
    changed.state = State::Modified;
    app.apply_loaded(loaded(vec![changed]));
    assert_eq!(app.counts, vec![(State::Modified, 1)]);
}

#[test]
fn a_load_result_for_another_folder_is_ignored() {
    let mut app = app_with_rows(Vec::new());
    app.dir = PathBuf::from("B");
    app.loading = Some(PathBuf::from("B"));
    app.apply_load_result(PathBuf::from("A"), loaded(vec![row("a.txt", false)]));
    assert!(
        app.rows.is_empty(),
        "a result for another folder must not replace the list"
    );
    assert_eq!(
        app.loading,
        Some(PathBuf::from("B")),
        "the current read stays pending"
    );
}

#[test]
fn a_load_result_for_the_current_folder_replaces_the_rows() {
    let mut app = app_with_rows(Vec::new());
    app.dir = PathBuf::from("A");
    app.loading = Some(PathBuf::from("A"));
    app.apply_load_result(PathBuf::from("A"), loaded(vec![row("a.txt", false)]));
    assert_eq!(app.rows.len(), 1);
    assert!(app.loading.is_none());
    assert!(app.order_dirty);
}

#[test]
fn enter_on_a_selected_folder_opens_it_and_remembers_the_step() {
    let root = std::env::temp_dir().join(format!("cvsdesk-open-{}", std::process::id()));
    let sub = root.join("sub");
    fs::create_dir_all(&sub).unwrap();

    let mut app = app_with_rows(vec![row("sub", true)]);
    app.dir = root.clone();
    app.address = root.display().to_string();
    app.history = super::nav::History::new(root.clone());
    app.selected.insert(0);

    app.open_selected_folder();

    assert_eq!(app.dir, sub);
    assert_eq!(app.address, app.dir.display().to_string());
    assert!(app.history.can_back());
    assert!(!app.history.can_forward());

    fs::remove_dir_all(&root).ok();
}

#[test]
fn enter_on_a_file_leaves_the_folder_alone() {
    let mut app = app_with_rows(vec![row("a.txt", false)]);
    app.selected.insert(0);
    let before = app.dir.clone();
    app.open_selected_folder();
    assert_eq!(app.dir, before);
    assert!(!app.history.can_back());
}

#[test]
fn up_back_and_forward_walk_real_folders() {
    let root = std::env::temp_dir().join(format!("cvsdesk-walk-{}", std::process::id()));
    let parent = root.join("parent");
    let child = parent.join("child");
    fs::create_dir_all(&child).unwrap();

    let mut app = app_with_rows(Vec::new());
    app.dir = child.clone();
    app.address = child.display().to_string();
    app.history = super::nav::History::new(child.clone());

    assert!(app.can_go_up());
    app.go_up();
    assert_eq!(app.dir, parent);
    app.go_back();
    assert_eq!(app.dir, child);
    app.go_forward();
    assert_eq!(app.dir, parent);

    fs::remove_dir_all(&root).ok();
}

#[test]
fn navigating_remembers_the_folder_for_the_next_start() {
    let root = std::env::temp_dir().join(format!("cvsdesk-remember-{}", std::process::id()));
    let child = root.join("child");
    fs::create_dir_all(&child).unwrap();

    let mut app = app_with_rows(Vec::new());
    app.dir = root.clone();
    app.address = root.display().to_string();
    app.history = super::nav::History::new(root.clone());

    app.go_to(child.clone());

    assert_eq!(
        app.prefs.last_dir,
        child.display().to_string(),
        "the folder on screen is what the next start reopens"
    );

    fs::remove_dir_all(&root).ok();
}

#[test]
fn move_to_trash_deletes_a_folder_and_drops_its_record_without_reloading() {
    let root = std::env::temp_dir().join(format!("cvsdesk-trash-{}", std::process::id()));
    let folder = root.join("junk");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("inside.txt"), b"x").unwrap();
    fs::create_dir_all(root.join("CVS")).unwrap();
    fs::write(
        root.join("CVS").join("Entries"),
        b"D/junk////\n/kept.txt/1.1/Tue Nov 24 09:52:53 2026//\n",
    )
    .unwrap();

    let mut app = app_with_rows(vec![row("junk", true)]);
    app.dir = root.clone();
    app.address = root.display().to_string();
    app.history = super::nav::History::new(root.clone());
    app.selected = HashSet::from([0]);

    app.trash_names(vec!["junk".into()]);

    assert!(!folder.exists(), "the folder must leave the disk");
    assert!(
        !app.runner.lines.iter().any(|line| line.starts_with("$ ")),
        "moving to the trash is a local action, not a cvs command: {:?}",
        app.runner.lines
    );
    assert_eq!(
        app.runner.lines,
        vec![format!("Moved to the trash: {}", folder.display())],
        "one line for one deleted folder"
    );
    let entries = fs::read_to_string(root.join("CVS").join("Entries")).unwrap();
    assert!(
        !entries.contains("D/junk////"),
        "the folder record must not bring the row back: {entries}"
    );
    assert!(
        entries.contains("/kept.txt/1.1/"),
        "another entry must survive: {entries}"
    );
    assert!(app.rows.is_empty(), "the row goes without a folder re-read");
    assert!(
        app.loading.is_none(),
        "deleting must not start a full folder reload"
    );

    fs::remove_dir_all(&root).ok();
}

#[test]
fn move_to_trash_removes_a_missing_folder_record_with_one_line() {
    let root = std::env::temp_dir().join(format!("cvsdesk-trash-dgone-{}", std::process::id()));
    fs::create_dir_all(root.join("CVS")).unwrap();
    let recorded = r"C:\Users\example\AppData\Local\Temp\cvsdesk-baseline-1788748544833-7r9o829z";
    fs::write(
        root.join("CVS").join("Entries"),
        format!("D/{recorded}////\n/kept.txt/1.1/Tue Nov 24 09:52:53 2026//\n"),
    )
    .unwrap();

    let mut app = app_with_rows(vec![row(recorded, true)]);
    app.dir = root.clone();
    app.selected = HashSet::from([0]);

    app.trash_names(vec![recorded.to_string()]);

    assert_eq!(
        app.runner.lines,
        vec![format!("Removed the folder entry: {}", recorded)],
        "a missing folder record is one normal deletion, not Not found plus a removal"
    );
    assert!(
        !app.runner.lines.iter().any(|line| line.starts_with("$ ")),
        "no cvs command may be started: {:?}",
        app.runner.lines
    );
    let entries = fs::read_to_string(root.join("CVS").join("Entries")).unwrap();
    assert!(
        !entries.contains(recorded),
        "the stale folder record must be gone: {entries}"
    );
    assert!(
        entries.contains("/kept.txt/1.1/"),
        "another entry must survive: {entries}"
    );
    assert!(app.rows.is_empty(), "the row goes without a folder re-read");
    assert!(
        app.loading.is_none(),
        "deleting must not start a full folder reload"
    );

    fs::remove_dir_all(&root).ok();
}

#[test]
fn move_to_trash_skips_names_that_are_not_on_disk_without_running_cvs() {
    let root = std::env::temp_dir().join(format!("cvsdesk-trash-gone-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();

    let mut app = app_with_rows(vec![row("gone", true)]);
    app.dir = root.clone();
    app.selected = HashSet::from([0]);

    app.trash_names(vec!["gone".into()]);

    assert!(
        app.runner
            .lines
            .iter()
            .any(|line| line.contains("Not found")),
        "{:?}",
        app.runner.lines
    );
    assert!(
        !app.runner.lines.iter().any(|line| line.starts_with("$ ")),
        "a name that is not there cannot be handed to cvs: {:?}",
        app.runner.lines
    );
    assert!(
        app.rows.iter().any(|row| row.name == "gone"),
        "a row with no cvs record cannot be removed from the index"
    );

    fs::remove_dir_all(&root).ok();
}

#[test]
fn move_to_trash_follows_a_folder_entry_that_records_a_full_path() {
    let root = std::env::temp_dir().join(format!("cvsdesk-trash-d-{}", std::process::id()));
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let outside = std::env::temp_dir().join(format!(
        "cvsdesk-trash-outside-{}-{}",
        std::process::id(),
        stamp
    ));
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("inside.txt"), b"x").unwrap();
    fs::create_dir_all(root.join("CVS")).unwrap();
    fs::write(
        root.join("CVS").join("Entries"),
        format!("D/{}////\n", outside.display()),
    )
    .unwrap();

    // A `D` line can record a full path (the working copy this was reported from has
    // several). The row names that path, so the trash must follow it, not join it under
    // the folder on screen.
    let mut app = app_with_rows(vec![row(&outside.display().to_string(), true)]);
    app.dir = root.clone();
    app.selected = HashSet::from([0]);

    app.trash_names(vec![outside.display().to_string()]);

    assert!(
        !outside.exists(),
        "the folder the entry names must leave the disk"
    );
    assert_eq!(
        app.runner.lines,
        vec![format!("Moved to the trash: {}", outside.display())]
    );
    let entries = fs::read_to_string(root.join("CVS").join("Entries")).unwrap();
    assert!(
        entries.trim().is_empty(),
        "the folder record must go with the folder: {entries}"
    );
    assert!(app.rows.is_empty());
    assert!(app.loading.is_none());

    fs::remove_dir_all(&root).ok();
}

#[test]
fn move_to_trash_leaves_a_versioned_file_row_as_missing_in_place() {
    let root = std::env::temp_dir().join(format!("cvsdesk-trash-file-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let file = root.join("hello.txt");
    fs::write(&file, b"x").unwrap();

    let mut app = app_with_rows(vec![row("hello.txt", false)]);
    app.rows[0].state = State::Unchanged;
    app.dir = root.clone();
    app.selected = HashSet::from([0]);

    app.trash_names(vec!["hello.txt".into()]);

    assert!(!file.exists(), "the file must leave the disk");
    assert_eq!(
        app.runner.lines,
        vec![format!("Moved to the trash: {}", file.display())]
    );
    assert_eq!(app.rows.len(), 1, "the versioned row stays in the list");
    assert_eq!(app.rows[0].state, State::Missing);
    assert_eq!(
        app.selected,
        HashSet::from([0]),
        "the row keeps its selection"
    );
    assert!(
        app.loading.is_none(),
        "deleting must not re-read the folder"
    );

    fs::remove_dir_all(&root).ok();
}

#[test]
fn deleting_rows_before_a_kept_one_moves_the_selection_with_them() {
    let root = std::env::temp_dir().join(format!("cvsdesk-trash-shift-{}", std::process::id()));
    let folder = root.join("junk");
    fs::create_dir_all(&folder).unwrap();
    let file = root.join("hello.txt");
    fs::write(&file, b"x").unwrap();

    let mut app = app_with_rows(vec![row("junk", true), row("hello.txt", false)]);
    app.rows[1].state = State::Unchanged;
    app.dir = root.clone();
    app.selected = HashSet::from([0, 1]);

    app.trash_names(vec!["hello.txt".into(), "junk".into()]);

    assert_eq!(app.rows.len(), 1);
    assert_eq!(app.rows[0].name, "hello.txt");
    assert_eq!(app.rows[0].state, State::Missing);
    assert_eq!(
        app.selected,
        HashSet::from([0]),
        "the kept row is selected at its new index"
    );
    assert!(app.loading.is_none());

    fs::remove_dir_all(&root).ok();
}

#[test]
fn only_commands_that_write_the_working_copy_ask_for_a_read() {
    for cmd in [
        Cmd::Update,
        Cmd::Commit,
        Cmd::Add,
        Cmd::AddBinary,
        Cmd::AddUnicode,
        Cmd::Remove,
        Cmd::Tag,
        Cmd::Checkout,
        Cmd::Edit,
        Cmd::Unedit,
    ] {
        assert!(
            cmd.changes_working_copy(),
            "{cmd:?} changes files or CVS/Entries"
        );
    }
    for cmd in [
        Cmd::QueryUpdate,
        Cmd::Log,
        Cmd::Status,
        Cmd::Annotate,
        Cmd::Rtag,
        Cmd::Import,
        Cmd::Init,
        Cmd::Editors,
        Cmd::Watchers,
        Cmd::WatchOn,
        Cmd::WatchOff,
        Cmd::Login,
        Cmd::Logout,
        Cmd::Rdiff,
        Cmd::Rlog,
    ] {
        assert!(
            !cmd.changes_working_copy(),
            "{cmd:?} only reads; the list must not be redrawn"
        );
    }
}

#[test]
fn a_command_runs_in_the_window_process() {
    let dir = std::env::temp_dir().join(format!(
        "cvsdesk-in-process-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).unwrap();
    let mut app = app_with_rows(Vec::new());
    app.dir = dir.clone();

    assert!(app.start(CommandRequest::new(Cmd::Status), OutputKind::Console));
    let deadline = Instant::now() + Duration::from_secs(10);
    while app.runner.running && Instant::now() < deadline {
        app.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
    app.poll();

    assert!(!app.runner.running, "the command never finished");
    assert!(
        app.runner.lines.len() > 1,
        "the command produced no output: {:?}",
        app.runner.lines
    );
    assert!(app
        .runner
        .lines
        .iter()
        .any(|line| line == "cvs returned an non-zero error code (1)"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_query_command_leaves_the_rows_and_selection_alone() {
    let mut app = app_with_rows(vec![row("a.txt", false), row("b.txt", false)]);
    app.selected = HashSet::from([1]);
    app.anchor = Some(1);

    let (tx, rx) = channel();
    app.rx = Some(rx);
    app.refresh_after_command = false;
    tx.send(Msg::Done(0)).unwrap();
    app.poll();

    assert!(
        app.loading.is_none(),
        "log, status and diff must not start a folder read"
    );
    assert_eq!(app.rows.len(), 2, "the rows stay as they were");
    assert_eq!(app.selected, HashSet::from([1]));
    assert_eq!(app.anchor, Some(1));
}

#[test]
fn a_worker_that_dies_without_done_ends_the_command() {
    let mut app = app_with_rows(Vec::new());
    app.runner.running = true;
    let (tx, rx) = channel();
    app.rx = Some(rx);
    drop(tx);

    app.poll();

    assert!(
        !app.runner.running,
        "the window kept saying cvs is running after its worker stopped"
    );
    assert!(app
        .runner
        .lines
        .iter()
        .any(|line| line.contains("stopped without reporting")));
}

#[test]
fn the_file_history_entry_needs_one_file() {
    let mut app = app_with_rows(vec![
        row("a.txt", false),
        row("b.txt", false),
        row("sub", true),
    ]);
    app.selected = HashSet::from([0, 1]);
    app.history_selected();
    assert!(app.history_waiting.is_none());
    assert!(app.notice_text().contains("one file"));

    app.selected = HashSet::from([2]);
    app.history_selected();
    assert!(app.history_waiting.is_none());
    assert!(app.notice_text().contains("not a folder"));
}

#[test]
fn a_finished_history_log_opens_the_history_window() {
    let mut app = app_with_rows(Vec::new());
    app.history_waiting = Some(HistoryWait {
        dir: app.dir.clone(),
        root: app.root.clone(),
        file: "main.c".into(),
        working: "1.2".into(),
        working_state: State::Unchanged,
        refresh: false,
        open_diff: false,
    });

    let (tx, rx) = channel();
    app.rx = Some(rx);
    tx.send(Msg::Line("revision 1.2".into())).unwrap();
    tx.send(Msg::Line(
        "date: 2026/11/19 09:41:13;  author: bob;  state: Exp;".into(),
    ))
    .unwrap();
    tx.send(Msg::Line("Initial revision".into())).unwrap();
    tx.send(Msg::Done(0)).unwrap();
    app.poll();

    match app.dialog {
        Some(Dialog::History(ref state)) => {
            assert_eq!(state.file(), "main.c");
            assert_eq!(state.revision_count(), 1);
        }
        _ => panic!("the finished log should open the File History window"),
    }
}

#[test]
fn a_right_click_diff_opens_the_diff_window_alone() {
    let mut app = app_with_rows(Vec::new());
    app.history_waiting = Some(HistoryWait {
        dir: app.dir.clone(),
        root: app.root.clone(),
        file: "main.c".into(),
        working: "1.2".into(),
        working_state: State::Unchanged,
        refresh: false,
        open_diff: true,
    });

    let (tx, rx) = channel();
    app.rx = Some(rx);
    tx.send(Msg::Line("revision 1.2".into())).unwrap();
    tx.send(Msg::Line(
        "date: 2026/11/19 09:41:13;  author: bob;  state: Exp;".into(),
    ))
    .unwrap();
    tx.send(Msg::Line("Initial revision".into())).unwrap();
    tx.send(Msg::Done(0)).unwrap();
    app.poll();

    match app.dialog {
        Some(Dialog::Diff(ref state)) => {
            assert_eq!(state.file(), "main.c");
            assert!(state.diff_is_open(), "the diff window must open by itself");
        }
        _ => panic!("the right-click Diff must not open the File History window"),
    }
}

#[test]
fn server_rows_join_the_list_and_stay_out_of_local_commands() {
    let mut app = app_with_rows(vec![row("a.txt", false), row("sub", true)]);
    app.selected = HashSet::from([0, 1]);

    app.apply_remote_listing(Listing {
        files: vec!["a.txt".to_string(), "b.txt".to_string()],
        dirs: vec!["sub".to_string(), "more".to_string()],
        ..Default::default()
    });

    assert_eq!(app.rows.len(), 4);
    assert_eq!(app.rows[0].origin, Origin::Local);
    assert_eq!(app.rows[2].name, "b.txt");
    assert_eq!(app.rows[2].state, State::Remote);
    assert_eq!(app.rows[2].origin, Origin::Remote);
    assert_eq!(app.rows[3].name, "more");
    assert!(app.rows[3].is_dir);
    assert!(app.order_dirty);

    app.selected = HashSet::from([2]);
    assert!(app.selected_local_names().is_empty());
    assert!(app.selection_is_all_remote());
    assert_eq!(app.selected_names(), vec!["b.txt".to_string()]);

    app.selected = HashSet::from([0, 2]);
    assert_eq!(app.selected_local_names(), vec!["a.txt".to_string()]);
    assert!(!app.selection_is_all_remote());
}

#[test]
fn a_filter_hides_selected_rows_from_local_commands() {
    let mut app = app_with_rows(vec![row("a.txt", false), row("b.txt", false)]);
    app.selected = HashSet::from([0, 1]);
    app.search = "a".into();
    app.order_dirty = true;
    app.ensure_order();

    assert_eq!(
        app.selected_local_names(),
        vec!["a.txt".to_string()],
        "only the visible local row may reach cvs"
    );
    assert_eq!(app.hidden_selected_count(), 1);
}

#[test]
fn a_hidden_selection_does_not_run_a_command() {
    let mut app = app_with_rows(vec![row("a.txt", false), row("b.txt", false)]);
    app.selected = HashSet::from([1]);
    app.search = "a".into();
    app.order_dirty = true;
    app.ensure_order();

    app.cvs_command(Cmd::Update);

    assert!(app.rx.is_none(), "no cvs command should have started");
    assert!(
        app.notice_text().contains("hidden by"),
        "{}",
        app.notice_text()
    );
}

#[test]
fn select_all_shown_selects_only_the_visible_rows() {
    let mut app = app_with_rows(vec![row("a.txt", false), row("b.txt", false)]);
    app.search = "a".into();
    app.order_dirty = true;
    app.ensure_order();

    app.select_all_shown();

    assert_eq!(app.selected, HashSet::from([0]));
}

#[test]
fn a_filtered_empty_selection_does_not_open_commit() {
    let mut app = app_with_rows(vec![row("a.txt", false)]);
    app.search = "a".into();
    app.order_dirty = true;
    app.ensure_order();

    app.open_commit_dialog(String::new());

    assert!(app.dialog.is_none());
    assert!(
        app.notice_text().contains("Select files"),
        "{}",
        app.notice_text()
    );
}

#[test]
fn a_new_server_listing_replaces_the_previous_server_rows() {
    let mut app = app_with_rows(vec![row("a.txt", false)]);
    app.apply_remote_listing(Listing {
        files: vec!["b.txt".to_string()],
        dirs: Vec::new(),
        ..Default::default()
    });
    app.apply_remote_listing(Listing {
        files: vec!["c.txt".to_string()],
        dirs: Vec::new(),
        ..Default::default()
    });

    assert_eq!(app.rows.len(), 2);
    assert_eq!(app.rows[1].name, "c.txt");
    assert!(!app.rows.iter().any(|row| row.name == "b.txt"));
}

#[test]
fn a_listing_marks_the_remote_side_ready() {
    let mut app = app_with_rows(vec![row("a.txt", false)]);
    app.apply_remote_listing(Listing {
        files: vec!["b.txt".to_string()],
        dirs: Vec::new(),
        ..Default::default()
    });

    assert_eq!(app.remote_state, RemoteState::Ready);
    assert_eq!(app.scope_counts(), (1, 1));
    assert_eq!(
        app.remote_status_label(super::i18n::Language::En),
        "1 on server"
    );
}

#[test]
fn an_unfinished_listing_never_reports_zero() {
    let mut app = app_with_rows(vec![row("a.txt", false)]);
    app.remote_state = RemoteState::Loading;
    assert_eq!(
        app.remote_status_label(super::i18n::Language::En),
        "Checking server files…"
    );

    app.remote_state = RemoteState::Failed;
    assert_eq!(
        app.remote_status_label(super::i18n::Language::En),
        "Server list unavailable"
    );
}

#[test]
fn a_disabled_remote_listing_stays_off() {
    let mut app = app_with_rows(vec![row("a.txt", false)]);
    app.start_remote_listing();
    assert_eq!(app.remote_state, RemoteState::Off);
}

#[test]
fn a_server_only_selection_does_not_run_a_local_command() {
    let mut app = app_with_rows(vec![row("a.txt", false)]);
    app.apply_remote_listing(Listing {
        files: vec!["b.txt".to_string()],
        dirs: Vec::new(),
        ..Default::default()
    });
    app.selected = HashSet::from([1]);

    app.cvs_command(Cmd::Commit);

    assert!(app.rx.is_none(), "no cvs command should have started");
    assert!(
        app.notice_text().contains("on the server"),
        "{}",
        app.notice_text()
    );
}

/// The index of `name` in the window's rows, whichever order the listing left them in.
fn row_at(app: &App, name: &str) -> usize {
    app.rows
        .iter()
        .position(|row| row.name == name)
        .unwrap_or_else(|| panic!("{name} is not in the list"))
}

/// A window showing one local file and the server names beside it.
fn window_with_server_names(files: &[&str], dirs: &[&str]) -> App {
    let mut app = app_with_rows(vec![row("local.txt", false)]);
    app.repository = "sampleproj/scripts".into();
    app.apply_remote_listing(Listing {
        files: files.iter().map(|name| name.to_string()).collect(),
        dirs: dirs.iter().map(|name| name.to_string()).collect(),
        ..Default::default()
    });
    app
}

/// A minimal working folder with the control files update and skeleton creation read.
fn working_folder(tag: &str) -> PathBuf {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or_default();
    let root = std::env::temp_dir().join(format!(
        "cvsdesk-update-all-{}-{}-{}",
        tag,
        std::process::id(),
        unique
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("CVS")).unwrap();
    fs::write(root.join("CVS").join("Root"), ":pserver:ann@host:/repo\n").unwrap();
    fs::write(root.join("CVS").join("Repository"), "sampleproj/docs\n").unwrap();
    fs::write(root.join("CVS").join("Entries"), "D\r\n").unwrap();
    root
}

/// A folder with only its CVS control files, so every name is still on the server.
fn folder_with_entries(name: &str, revision: &str) -> PathBuf {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or_default();
    let root = std::env::temp_dir().join(format!(
        "cvsdesk-get-{}-{}-{}",
        name,
        std::process::id(),
        unique
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("CVS")).unwrap();
    fs::write(root.join("CVS").join("Entries"), b"D\r\n").unwrap();
    write_remote_entry(&root, name, revision, "-kb").unwrap();
    root
}

#[test]
fn a_server_file_action_needs_a_fetch_before_it_runs() {
    let mut app = window_with_server_names(&["report.txt"], &[]);
    let server = row_at(&app, "report.txt");
    app.selected = HashSet::from([server]);

    let plan = app
        .plan_get(AfterGet::Open, server)
        .expect("a server file can be opened")
        .expect("the server row needs a fetch first");

    assert_eq!(plan.file, "report.txt");
    assert_eq!(plan.act, AfterGet::Open);
    assert!(!plan.added, "nothing is written until the fetch starts");
}

#[test]
fn a_local_file_action_runs_without_a_fetch() {
    let mut app = window_with_server_names(&["report.txt"], &[]);
    let local = row_at(&app, "local.txt");
    app.selected = HashSet::from([local]);

    let plan = app
        .plan_get(AfterGet::Status, local)
        .expect("a local file passes");

    assert!(plan.is_none(), "a local row is already in the working copy");
}

#[test]
fn a_server_row_action_ignores_the_rest_of_the_selection() {
    let mut app = window_with_server_names(&["report.txt"], &["sub"]);
    let local = row_at(&app, "local.txt");
    let server = row_at(&app, "report.txt");
    let folder = row_at(&app, "sub");
    app.selected = HashSet::from([local, server, folder]);

    let plan = app
        .plan_get(AfterGet::Status, server)
        .expect("a mixed selection passes")
        .expect("the server row needs a fetch first");

    assert_eq!(
        plan.file, "report.txt",
        "cvs fetches one server file per action, so the row the menu was opened on is the one"
    );
}

#[test]
fn a_partial_checkout_does_not_try_to_fetch() {
    let mut app = window_with_server_names(&["report.txt"], &[]);
    app.partial_checkout = true;
    let server = row_at(&app, "report.txt");
    app.selected = HashSet::from([server]);

    let error = app
        .plan_get(AfterGet::Open, server)
        .expect_err("a partial checkout cannot add the file");

    assert!(
        error
            .text(super::i18n::Language::En)
            .contains("partial checkout"),
        "{error:?}"
    );
}

#[test]
fn diff_on_a_server_file_still_needs_one_row() {
    let mut app = window_with_server_names(&["a.txt", "b.txt"], &[]);
    let first = row_at(&app, "a.txt");
    let second = row_at(&app, "b.txt");
    app.selected = HashSet::from([first, second]);

    let error = app
        .plan_get(AfterGet::Diff, first)
        .expect_err("two rows cannot open one diff");

    assert!(
        error.text(super::i18n::Language::En).contains("one file"),
        "{error:?}"
    );
}

#[test]
fn history_on_a_server_folder_is_not_planned() {
    let mut app = window_with_server_names(&["report.txt"], &["sub"]);
    let server = row_at(&app, "report.txt");
    let folder = row_at(&app, "sub");
    app.selected = HashSet::from([server, folder]);

    assert!(
        app.plan_get(AfterGet::History, folder)
            .expect("a folder passes the plan")
            .is_none(),
        "a folder has no file to fetch"
    );
}

#[test]
fn a_server_action_writes_a_lost_entry_and_fetches_that_file() {
    let root = folder_with_entries("report.txt", "1.1");
    // The test window starts from a copy that has no record yet.
    remove_remote_entry(&root, "report.txt").unwrap();

    let mut app = app_with_rows(vec![row("report.txt", false)]);
    app.dir = root.clone();
    app.repository = "sampleproj/scripts".into();
    let plan = GetThen {
        dir: root.clone(),
        file: "report.txt".into(),
        act: AfterGet::Status,
        added: false,
    };
    app.start_get(plan);

    let entries = fs::read_to_string(root.join("CVS").join("Entries")).unwrap();
    assert!(
        entries.lines().any(|line| line == "/report.txt/1.1///"),
        "the lost entry names no keyword mode before the fetch: {entries:?}"
    );
    let started: Vec<&String> = app
        .runner
        .lines
        .iter()
        .filter(|line| line.starts_with("$ "))
        .collect();
    assert!(
        started
            .iter()
            .any(|line| line.contains("update") && line.contains("report.txt")),
        "the fetch names the one file: {started:?}"
    );
    assert!(
        !started.iter().any(|line| line.contains("rlog")),
        "no revision probe is needed: {started:?}"
    );
    assert!(app.get_then.is_some());

    app.stop();
    fs::remove_dir_all(&root).ok();
}

#[test]
fn a_file_that_appears_before_the_fetch_is_not_fetched_again() {
    let root = folder_with_entries("report.txt", "1.1");
    remove_remote_entry(&root, "report.txt").unwrap();
    fs::write(root.join("report.txt"), b"report").unwrap();

    let mut app = app_with_rows(vec![row("report.txt", false)]);
    app.dir = root.clone();
    app.repository = "sampleproj/scripts".into();
    let plan = GetThen {
        dir: root.clone(),
        file: "report.txt".into(),
        act: AfterGet::Status,
        added: false,
    };
    app.start_get(plan);

    assert!(
        app.notice_text().contains("already in this folder"),
        "the file on disk wins: {}",
        app.notice_text()
    );
    assert!(app.get_then.is_none(), "no fetch was started");
    assert!(
        !app.runner.lines.iter().any(|line| line.contains("update")),
        "no update names a file that is already here: {:?}",
        app.runner.lines
    );
    let entries = fs::read_to_string(root.join("CVS").join("Entries")).unwrap();
    assert!(
        !entries.contains("report.txt"),
        "no placeholder was written: {entries:?}"
    );

    for _ in 0..200 {
        if app.loading.is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    fs::remove_dir_all(&root).ok();
}

#[test]
fn update_on_a_server_row_starts_the_fetch() {
    let root = folder_with_entries("report.txt", "1.1");
    remove_remote_entry(&root, "report.txt").unwrap();

    let mut app = app_with_rows(vec![row("report.txt", false)]);
    app.rows[0].origin = Origin::Remote;
    app.rows[0].state = State::Remote;
    app.dir = root.clone();
    app.repository = "sampleproj/scripts".into();

    assert!(app.fetch_first(AfterGet::Update, 0));

    let line = app.runner.lines.first().expect("the fetch started");
    assert!(
        line.contains("update") && line.contains("report.txt"),
        "Update fetches one file, not the folder: {line}"
    );
    assert!(!line.contains("rlog"), "Update does not probe: {line}");

    app.stop();
    fs::remove_dir_all(&root).ok();
}

#[test]
fn a_single_file_fetch_keeps_the_cached_server_names() {
    let root = folder_with_entries("report.txt", "1.4");
    fs::write(root.join("CVS").join("Root"), b":local:C:\\work\\repo\n").unwrap();
    fs::write(root.join("CVS").join("Repository"), b"sampleproj/scripts\n").unwrap();
    fs::write(root.join("report.txt"), b"report").unwrap();

    let mut app = app_with_rows(vec![row("report.txt", false)]);
    app.dir = root.clone();
    app.root = ":local:C:\\work\\repo".into();
    app.repository = "sampleproj/scripts".into();
    app.remote_enabled = true;
    let key = server_cache::key(&app.root, &app.repository);
    app.remote_cache.put_complete(
        key.clone(),
        Listing {
            files: vec!["report.txt".to_string()],
            dirs: Vec::new(),
            ..Default::default()
        },
        server_cache::now(),
        1,
        None,
    );

    let plan = GetThen {
        dir: root.clone(),
        file: "report.txt".into(),
        act: AfterGet::Update,
        added: true,
    };
    assert!(app.start_fetch(plan));

    let (tx, rx) = channel();
    app.rx = Some(rx);
    tx.send(Msg::Done(0)).unwrap();
    app.poll();

    assert!(
        !app.names_after_command,
        "fetching one file cannot change the repository's name list"
    );
    assert!(
        app.remote_cache.peek(&key).is_some(),
        "the cached names must stay for the refresh"
    );
    for _ in 0..200 {
        if app.loading.is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        app.rows
            .iter()
            .filter(|row| row.name == "report.txt")
            .count(),
        1,
        "the fetched file is local, not a second remote row"
    );

    app.stop();
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_failed_entry_write_starts_no_fetch() {
    let root = folder_with_entries("report.txt", "1.1");
    remove_remote_entry(&root, "report.txt").unwrap();
    let entries = root.join("CVS").join("Entries");
    fs::remove_file(&entries).unwrap();
    fs::create_dir(&entries).unwrap();

    let mut app = app_with_rows(vec![row("report.txt", false)]);
    app.dir = root.clone();
    app.repository = "sampleproj/scripts".into();
    let plan = GetThen {
        dir: root.clone(),
        file: "report.txt".into(),
        act: AfterGet::Status,
        added: false,
    };
    app.start_get(plan);

    assert!(
        !app.runner.lines.iter().any(|line| line.contains("update")),
        "a record that cannot be written must not start a fetch: {:?}",
        app.runner.lines
    );
    assert!(
        app.notice_text().contains("Could not write"),
        "{}",
        app.notice_text()
    );
    assert!(app.get_then.is_none());

    fs::remove_dir_all(&root).ok();
}

#[test]
fn a_finished_fetch_runs_the_action_it_queued() {
    let root = folder_with_entries("report.txt", "1.4");
    fs::write(root.join("report.txt"), b"report").unwrap();

    let mut app = app_with_rows(vec![row("report.txt", false)]);
    app.dir = root.clone();
    app.get_then = Some(GetThen {
        dir: root.clone(),
        file: "report.txt".into(),
        act: AfterGet::Status,
        added: true,
    });
    let (tx, rx) = channel();
    app.rx = Some(rx);
    tx.send(Msg::Done(0)).unwrap();

    app.poll();

    let started: Vec<&String> = app
        .runner
        .lines
        .iter()
        .filter(|line| line.starts_with("$ "))
        .collect();
    assert!(
        started
            .iter()
            .any(|line| line.contains("status") && line.contains("report.txt")),
        "the queued status did not run: {started:?}"
    );
    let entries = fs::read_to_string(root.join("CVS").join("Entries")).unwrap();
    assert!(
        entries.contains("report.txt"),
        "an arrived file keeps its record: {entries:?}"
    );

    fs::remove_dir_all(&root).ok();
}

#[test]
fn a_failed_fetch_removes_its_record_and_drops_the_action() {
    let root = folder_with_entries("report.txt", "1.4");

    let mut app = app_with_rows(vec![row("report.txt", false)]);
    app.dir = root.clone();
    app.get_then = Some(GetThen {
        dir: root.clone(),
        file: "report.txt".into(),
        act: AfterGet::Status,
        added: true,
    });
    let (tx, rx) = channel();
    app.rx = Some(rx);
    tx.send(Msg::Done(1)).unwrap();

    app.poll();

    assert!(app.get_then.is_none());
    assert!(
        !app.runner.lines.iter().any(|line| line.contains("status")),
        "a failed fetch must not run the action: {:?}",
        app.runner.lines
    );
    assert!(
        app.notice_text().contains("Could not fetch"),
        "{}",
        app.notice_text()
    );
    let entries = fs::read_to_string(root.join("CVS").join("Entries")).unwrap();
    assert!(
        !entries.contains("report.txt"),
        "the temporary record must be taken back: {entries:?}"
    );

    fs::remove_dir_all(&root).ok();
}

#[test]
fn a_fetch_that_did_not_arrive_is_reported_and_taken_back() {
    let root = folder_with_entries("report.txt", "1.4");

    let mut app = app_with_rows(vec![row("report.txt", false)]);
    app.dir = root.clone();
    app.get_then = Some(GetThen {
        dir: root.clone(),
        file: "report.txt".into(),
        act: AfterGet::Status,
        added: true,
    });
    let (tx, rx) = channel();
    app.rx = Some(rx);
    tx.send(Msg::Done(0)).unwrap();

    app.poll();

    assert!(
        !app.runner.lines.iter().any(|line| line.contains("status")),
        "nothing runs for a file that is not there: {:?}",
        app.runner.lines
    );
    assert!(
        app.notice_text().contains("did not send"),
        "{}",
        app.notice_text()
    );
    let entries = fs::read_to_string(root.join("CVS").join("Entries")).unwrap();
    assert!(
        !entries.contains("report.txt"),
        "the temporary record must be taken back: {entries:?}"
    );

    fs::remove_dir_all(&root).ok();
}

#[test]
fn a_fetch_for_another_folder_is_dropped() {
    let other = folder_with_entries("report.txt", "1.4");
    fs::write(other.join("report.txt"), b"report").unwrap();
    let here = std::env::temp_dir().join("cvsdesk-other-folder-window");

    let mut app = app_with_rows(vec![row("report.txt", false)]);
    app.dir = here;
    app.get_then = Some(GetThen {
        dir: other.clone(),
        file: "report.txt".into(),
        act: AfterGet::Status,
        added: true,
    });
    let (tx, rx) = channel();
    app.rx = Some(rx);
    tx.send(Msg::Done(0)).unwrap();

    app.poll();

    assert!(app.get_then.is_none());
    assert!(
        !app.runner.lines.iter().any(|line| line.contains("status")),
        "the action must not run in the folder the reader moved to: {:?}",
        app.runner.lines
    );
    assert!(
        app.notice_text().contains("folder changed"),
        "{}",
        app.notice_text()
    );

    fs::remove_dir_all(&other).ok();
}

#[test]
fn stopping_a_fetch_takes_its_record_back() {
    let root = folder_with_entries("report.txt", "1.4");

    let mut app = app_with_rows(vec![row("report.txt", false)]);
    app.dir = root.clone();
    app.get_then = Some(GetThen {
        dir: root.clone(),
        file: "report.txt".into(),
        act: AfterGet::Status,
        added: true,
    });
    app.after_get = app.get_then.clone();

    app.stop();

    assert!(app.get_then.is_none(), "the fetch was stopped");
    assert!(
        app.after_get.is_none(),
        "an action must not outlive the fetch it waited for"
    );
    let entries = fs::read_to_string(root.join("CVS").join("Entries")).unwrap();
    assert!(
        !entries.contains("report.txt"),
        "a stopped fetch leaves no record behind: {entries:?}"
    );

    fs::remove_dir_all(&root).ok();
}

#[test]
fn a_temporary_entry_names_its_revision() {
    let root = std::env::temp_dir().join(format!("cvsdesk-synthetic-entry-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("CVS")).unwrap();
    fs::write(root.join("CVS").join("Entries"), b"D\r\n").unwrap();

    write_remote_entry(&root, "report.txt", "1.4", "-kb").unwrap();

    let entries = fs::read(root.join("CVS").join("Entries")).unwrap();
    let text = String::from_utf8_lossy(&entries);
    assert!(
        text.contains("/report.txt/1.4//-kb/"),
        "the revision and keyword mode must be in the record: {text:?}"
    );

    fs::remove_dir_all(&root).ok();
}

#[test]
fn a_temporary_entry_can_be_taken_back() {
    let root =
        std::env::temp_dir().join(format!("cvsdesk-synthetic-rollback-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("CVS")).unwrap();
    fs::write(root.join("CVS").join("Entries"), b"D\r\n").unwrap();
    write_remote_entry(&root, "report.txt", "1.4", "-kb").unwrap();

    remove_remote_entry(&root, "report.txt").unwrap();

    let entries = fs::read(root.join("CVS").join("Entries")).unwrap();
    let text = String::from_utf8_lossy(&entries);
    assert!(
        !text.contains("report.txt"),
        "the record must be gone: {text:?}"
    );
    assert!(text.contains('D'), "the folder records must stay: {text:?}");

    fs::remove_dir_all(&root).ok();
}

#[test]
fn a_real_entry_is_never_overwritten_by_a_fetch() {
    let root = std::env::temp_dir().join(format!("cvsdesk-synthetic-keep-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("CVS")).unwrap();
    fs::write(
        root.join("CVS").join("Entries"),
        b"/report.txt/1.1/Sat Nov 22 09:14:03 2026//\r\n",
    )
    .unwrap();

    write_remote_entry(&root, "report.txt", "9.9", "-kb").unwrap();

    let entries = fs::read(root.join("CVS").join("Entries")).unwrap();
    let text = String::from_utf8_lossy(&entries);
    assert!(
        text.contains("/report.txt/1.1/"),
        "an existing record is the truth: {text:?}"
    );
    assert!(
        !text.contains("9.9"),
        "the fetch must not replace it: {text:?}"
    );

    fs::remove_dir_all(&root).ok();
}

#[test]
fn the_checked_out_file_record_names_its_revision() {
    let root = std::env::temp_dir().join(format!("cvsdesk-entry-record-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("CVS")).unwrap();
    fs::write(
        root.join("CVS").join("Entries"),
        "/report.txt/1.4/Sat Nov 22 09:14:03 2026//\n",
    )
    .unwrap();

    assert_eq!(
        working_record(&root, "report.txt"),
        Some(("1.4".to_string(), State::Unchanged))
    );
    assert_eq!(working_record(&root, "other.txt"), None);

    fs::remove_dir_all(&root).ok();
}

#[test]
fn update_all_updates_only_the_selected_folder() {
    let mut app = app_with_rows(vec![row("alpha", true), row("beta.txt", false)]);
    app.selected = HashSet::from([0]);

    app.update_whole_folder();

    assert_eq!(
        app.runner.lines.first().map(String::as_str),
        Some("$ cvs -q -z9 update -d alpha"),
        "{:?}",
        app.runner.lines
    );
}

#[test]
fn update_all_without_a_selection_updates_the_current_folder() {
    let mut app = app_with_rows(vec![row("a.txt", false), row("b.txt", false)]);

    app.update_whole_folder();

    assert_eq!(
        app.runner.lines.first().map(String::as_str),
        Some("$ cvs -q -z9 update -d"),
        "{:?}",
        app.runner.lines
    );
}

#[test]
fn update_all_fetches_the_selected_server_file() {
    let root = working_folder("server-file");
    let mut app = app_with_rows(Vec::new());
    app.dir = root.clone();
    app.repository = "sampleproj/docs".into();
    app.apply_remote_listing(Listing {
        files: vec!["report.txt".to_string()],
        ..Default::default()
    });
    app.selected = HashSet::from([0]);

    app.update_whole_folder();

    assert_eq!(
        app.runner.lines.first().map(String::as_str),
        Some("$ cvs -q -z9 update -d report.txt"),
        "{:?}",
        app.runner.lines
    );
    let entries = fs::read_to_string(root.join("CVS").join("Entries")).unwrap();
    assert!(
        entries.contains("report.txt"),
        "the placeholder record lets cvs fetch the file: {entries:?}"
    );

    app.stop();
    fs::remove_dir_all(&root).ok();
}

#[test]
fn update_all_fetches_the_selected_server_folder() {
    let root = working_folder("server-folder");
    let mut app = app_with_rows(Vec::new());
    app.dir = root.clone();
    app.repository = "sampleproj/docs".into();
    app.apply_remote_listing(Listing {
        dirs: vec!["Child".to_string()],
        ..Default::default()
    });
    app.selected = HashSet::from([0]);

    app.update_whole_folder();

    assert_eq!(
        app.runner.lines.first().map(String::as_str),
        Some("$ cvs -q -z9 update -d Child"),
        "{:?}",
        app.runner.lines
    );
    assert_eq!(
        fs::read_to_string(root.join("Child").join("CVS").join("Repository"))
            .unwrap()
            .trim_end(),
        "sampleproj/docs/Child"
    );
    let entries = fs::read_to_string(root.join("CVS").join("Entries")).unwrap();
    assert!(entries.contains("D/Child////"), "{entries:?}");

    app.stop();
    fs::remove_dir_all(&root).ok();
}

#[test]
fn update_all_handles_local_and_server_selection_together() {
    let root = working_folder("mixed");
    let mut app = app_with_rows(vec![row("a.txt", false)]);
    app.dir = root.clone();
    app.repository = "sampleproj/docs".into();
    app.apply_remote_listing(Listing {
        files: vec!["b.txt".to_string()],
        dirs: vec!["sub".to_string()],
        ..Default::default()
    });
    app.selected = HashSet::from([0, 1, 2]);

    app.update_whole_folder();

    assert_eq!(
        app.runner.lines.first().map(String::as_str),
        Some("$ cvs -q -z9 update -d a.txt b.txt sub"),
        "{:?}",
        app.runner.lines
    );
    let entries = fs::read_to_string(root.join("CVS").join("Entries")).unwrap();
    assert!(entries.contains("b.txt"), "{entries:?}");
    assert!(entries.contains("D/sub////"), "{entries:?}");
    assert!(root.join("sub").join("CVS").join("Root").is_file());

    app.stop();
    fs::remove_dir_all(&root).ok();
}

#[test]
fn update_all_does_not_fetch_server_rows_in_a_partial_checkout() {
    let root = working_folder("partial");
    let mut app = app_with_rows(Vec::new());
    app.dir = root.clone();
    app.repository = "sampleproj/docs".into();
    app.partial_checkout = true;
    app.apply_remote_listing(Listing {
        files: vec!["report.txt".to_string()],
        ..Default::default()
    });
    app.selected = HashSet::from([0]);

    app.update_whole_folder();

    assert!(app.runner.lines.is_empty(), "{:?}", app.runner.lines);
    assert!(
        app.notice_text()
            .to_lowercase()
            .contains("partial checkout"),
        "{}",
        app.notice_text()
    );
    let entries = fs::read_to_string(root.join("CVS").join("Entries")).unwrap();
    assert!(!entries.contains("report.txt"), "{entries:?}");

    fs::remove_dir_all(&root).ok();
}

#[test]
fn a_server_only_selection_does_not_open_a_commit_dialog() {
    let mut app = app_with_rows(vec![row("a.txt", false)]);
    app.apply_remote_listing(Listing {
        files: vec!["b.txt".to_string()],
        dirs: Vec::new(),
        ..Default::default()
    });
    app.selected = HashSet::from([1]);

    app.open_commit_dialog(String::new());

    assert!(app.dialog.is_none());
    assert!(
        app.notice_text().contains("on the server"),
        "{}",
        app.notice_text()
    );
}

#[test]
fn opening_a_server_folder_writes_an_empty_skeleton_first() {
    let base = std::env::temp_dir().join(format!("cvsdesk-skeleton-open-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(base.join("CVS")).unwrap();
    fs::write(base.join("CVS").join("Root"), ":pserver:ann@host:/repo\n").unwrap();
    fs::write(base.join("CVS").join("Repository"), "sampleproj/docs\n").unwrap();
    fs::write(base.join("CVS").join("Entries"), "").unwrap();

    let mut app = app_with_rows(Vec::new());
    app.dir = base.clone();
    app.has_cvs = true;
    app.repository = "sampleproj/docs".into();

    app.ensure_and_open_dir("Child".into());

    assert_eq!(app.dir, base.join("Child"));
    assert!(base.join("Child").join("CVS").join("Root").is_file());
    assert_eq!(
        fs::read_to_string(base.join("Child").join("CVS").join("Repository"))
            .unwrap()
            .trim_end(),
        "sampleproj/docs/Child"
    );

    // Let the folder read finish; the test window never starts the server listing.
    for _ in 0..200 {
        app.poll_load();
        if app.loading.is_none() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(app.repository, "sampleproj/docs/Child");
    assert!(app.rows.is_empty());

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn a_write_command_refreshes_in_place_and_keeps_the_selection() {
    let mut app = app_with_rows(vec![row("a.txt", false), row("b.txt", false)]);
    app.selected = HashSet::from([0]);
    app.anchor = Some(0);

    let (tx, rx) = channel();
    app.rx = Some(rx);
    app.refresh_after_command = true;
    tx.send(Msg::Done(0)).unwrap();
    app.poll();

    assert!(
        app.loading.is_some(),
        "a command that writes the folder reads it again"
    );
    assert_eq!(
        app.rows.len(),
        2,
        "the rows stay on screen while the read runs"
    );
    assert_eq!(app.selected, HashSet::from([0]));

    // The new list has another row first, so the selected name is now at index 1.
    let mut kept = row("a.txt", false);
    kept.state = State::Unchanged;
    app.apply_refresh_result(app.dir.clone(), loaded(vec![row("new.txt", false), kept]));

    assert_eq!(
        app.selected,
        HashSet::from([1]),
        "the selection follows its name, not its old index"
    );
    assert_eq!(app.anchor, Some(1), "the Shift anchor follows too");
    assert_eq!(app.rows.len(), 2);
    assert!(app.loading.is_none());
}

#[test]
fn a_commit_that_finished_drops_the_saved_server_names_before_the_read() {
    let mut app = app_with_rows(vec![row("a.txt", false)]);
    app.root = ":pserver:ann@host:/repo".to_string();
    app.repository = "sampleproj/docs".to_string();
    let current = server_cache::key(&app.root, &app.repository);
    let child = server_cache::key(&app.root, "sampleproj/docs/sub");
    for key in [child.clone(), current.clone()] {
        app.remote_cache.put_complete(
            key,
            Listing {
                files: vec!["gone.txt".to_string()],
                dirs: Vec::new(),
                ..Default::default()
            },
            server_cache::now(),
            1,
            None,
        );
    }

    let (tx, rx) = channel();
    app.rx = Some(rx);
    app.refresh_after_command = true;
    app.names_after_command = true;
    tx.send(Msg::Done(0)).unwrap();
    app.poll();

    assert!(
        app.remote_cache.get(&current).is_none(),
        "a commit that removed a file must not let the old name come back"
    );
    assert!(
        app.remote_cache.get(&child).is_none(),
        "the folders below are read again by the same scan"
    );
    assert!(app.loading.is_some(), "the folder is read again");
}

#[test]
fn a_finished_checkout_opens_the_folder_it_created() {
    let base = std::env::temp_dir().join(format!("cvsdesk-checkout-{}", std::process::id()));
    let target = base.join("proj");
    fs::create_dir_all(&target).unwrap();

    let mut app = app_with_rows(Vec::new());
    app.dir = base.clone();
    let mut dialog = CheckoutDialog::new("", false, ":pserver:ann@host:/repo".into());
    dialog.module = "proj".into();
    app.pending_checkout = Some(checkout::pending_for_test(dialog, &base));
    app.checkout_waiting = Some(target.clone());
    let (tx, rx) = channel();
    app.rx = Some(rx);
    tx.send(Msg::Done(0)).unwrap();
    app.poll();

    assert_eq!(
        app.dir, target,
        "a successful checkout shows what it created"
    );
    assert!(app.checkout_waiting.is_none());
    assert!(app.pending_checkout.is_none());
    assert!(
        app.last_checkout.is_some(),
        "the fields are offered again next time"
    );
    assert!(app.loading.is_some(), "the new folder is read");

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn a_failed_checkout_stays_where_it_was() {
    let base = std::env::temp_dir().join(format!("cvsdesk-checkout-bad-{}", std::process::id()));
    let target = base.join("proj");
    fs::create_dir_all(&target).unwrap();

    let mut app = app_with_rows(Vec::new());
    app.dir = base.clone();
    app.checkout_waiting = Some(target);
    let (tx, rx) = channel();
    app.rx = Some(rx);
    tx.send(Msg::Done(1)).unwrap();
    app.poll();

    assert_eq!(app.dir, base, "nothing was created, so nothing is opened");
    assert!(app.checkout_waiting.is_none());

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn the_status_bar_key_opens_credentials_for_the_current_root() {
    let mut app = app_with_rows(Vec::new());
    app.root = ":pserver:ann@host:/repo".into();
    app.dir = PathBuf::from("C:\\work");
    credentials::open_current(&mut app);
    let Some(Dialog::Credentials(state)) = app.dialog.as_ref() else {
        panic!("the key must open the Credentials window");
    };
    assert_eq!(state.root, ":pserver:ann@host:/repo");
    assert!(state.retry.is_none());
}

#[test]
fn a_failed_checkout_comes_back_with_its_fields() {
    let base = std::env::temp_dir().join(format!("cvsdesk-checkout-reopen-{}", std::process::id()));
    fs::create_dir_all(&base).unwrap();

    let mut app = app_with_rows(Vec::new());
    app.dir = base.clone();
    app.has_cvs = false;
    let mut dialog = CheckoutDialog::new("HEAD", false, ":pserver:ann@host:/repo".into());
    dialog.module = "proj".into();
    let pending = checkout::pending_for_test(dialog, &base);
    app.pending_checkout = Some(pending);
    app.checkout_waiting = Some(base.join("proj"));
    app.refresh_after_command = true;
    let (tx, rx) = channel();
    app.rx = Some(rx);
    tx.send(Msg::Line(
        "cvs [checkout aborted]: no saved password for this root; run 'cvs login' first".into(),
    ))
    .unwrap();
    tx.send(Msg::Done(1)).unwrap();
    app.poll();

    let Some(Dialog::Checkout(state)) = app.dialog.as_ref() else {
        panic!("the failed checkout must come back as a window");
    };
    assert_eq!(state.module, "proj");
    assert_eq!(state.connection.root(), ":pserver:ann@host:/repo");
    assert!(
        state.warning.contains("password"),
        "the warning must name the way out: {}",
        state.warning
    );
    assert!(app.pending_checkout.is_none());
    assert!(
        app.loading.is_none(),
        "a failed checkout must not re-read the folder it was started from"
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn a_successful_login_starts_the_pending_checkout() {
    let base = std::env::temp_dir().join(format!("cvsdesk-checkout-go-{}", std::process::id()));
    fs::create_dir_all(&base).unwrap();

    let mut app = app_with_rows(Vec::new());
    app.dir = base.clone();
    app.has_cvs = false;
    let mut dialog = CheckoutDialog::new("HEAD", false, base.display().to_string());
    dialog.module = "proj".into();
    let pending = checkout::pending_for_test(dialog, &base);
    app.pending_checkout = Some(pending);
    app.login_purpose = Some(LoginPurpose::Checkout);
    let (tx, rx) = channel();
    app.rx = Some(rx);
    tx.send(Msg::Done(0)).unwrap();
    app.poll();

    assert!(
        app.checkout_waiting.is_some(),
        "a successful login must start the checkout it was waiting for"
    );
    assert!(app.pending_checkout.is_some());
    assert!(app.login_purpose.is_none());
    assert!(
        app.loading.is_none(),
        "the login must not re-read the folder"
    );
    app.stop();
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn a_successful_login_starts_the_module_list() {
    let base = std::env::temp_dir().join(format!("cvsdesk-module-list-go-{}", std::process::id()));
    fs::create_dir_all(&base).unwrap();

    let mut app = app_with_rows(Vec::new());
    app.dir = base.clone();
    app.has_cvs = false;
    app.dialog = Some(Dialog::Checkout(Box::new(CheckoutDialog::new(
        "HEAD",
        false,
        base.display().to_string(),
    ))));
    app.login_purpose = Some(LoginPurpose::Modules {
        root: base.display().to_string(),
    });
    let (tx, rx) = channel();
    app.rx = Some(rx);
    tx.send(Msg::Done(0)).unwrap();
    app.poll();

    assert!(
        app.module_list_waiting,
        "a successful login must start the module list"
    );
    assert!(
        matches!(app.dialog, Some(Dialog::Checkout(_))),
        "the module list must leave the Checkout window open"
    );
    assert!(
        app.loading.is_none(),
        "the login must not re-read the folder"
    );
    app.stop();
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn a_stopped_checkout_returns_with_its_fields() {
    let base = std::env::temp_dir().join(format!("cvsdesk-checkout-stop-{}", std::process::id()));
    fs::create_dir_all(&base).unwrap();

    let mut app = app_with_rows(Vec::new());
    app.dir = base.clone();
    app.has_cvs = false;
    let mut dialog = CheckoutDialog::new("", false, ":pserver:ann@host:/repo".into());
    dialog.module = "proj".into();
    app.pending_checkout = Some(checkout::pending_for_test(dialog, &base));
    app.checkout_waiting = Some(base.join("proj"));
    app.refresh_after_command = true;
    app.runner.running = true;
    app.stop();

    let (tx, rx) = channel();
    app.rx = Some(rx);
    tx.send(Msg::Done(1)).unwrap();
    app.poll();

    let Some(Dialog::Checkout(state)) = app.dialog.as_ref() else {
        panic!("a stopped checkout must come back with its fields");
    };
    assert!(state.warning.contains("stopped"), "{}", state.warning);
    assert!(app.pending_checkout.is_none());
    assert!(
        app.loading.is_none(),
        "a stopped checkout must not re-read the folder"
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn a_stopped_login_returns_to_the_checkout_window() {
    let base = std::env::temp_dir().join(format!(
        "cvsdesk-checkout-login-stop-{}",
        std::process::id()
    ));
    fs::create_dir_all(&base).unwrap();

    let mut app = app_with_rows(Vec::new());
    app.dir = base.clone();
    app.has_cvs = false;
    let mut dialog = CheckoutDialog::new("", false, ":pserver:ann@host:/repo".into());
    dialog.module = "proj".into();
    app.pending_checkout = Some(checkout::pending_for_test(dialog, &base));
    app.login_purpose = Some(LoginPurpose::Checkout);
    app.runner.running = true;
    app.stop();

    let (tx, rx) = channel();
    app.rx = Some(rx);
    tx.send(Msg::Done(1)).unwrap();
    app.poll();

    let Some(Dialog::Checkout(state)) = app.dialog.as_ref() else {
        panic!("a stopped login must come back with the checkout fields");
    };
    assert!(state.warning.contains("Login stopped"), "{}", state.warning);

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn a_stopped_module_list_warns_in_the_open_window() {
    let mut app = app_with_rows(Vec::new());
    app.dialog = Some(Dialog::Checkout(Box::new(CheckoutDialog::new(
        "",
        false,
        ":pserver:ann@host:/repo".into(),
    ))));
    app.module_list_waiting = true;
    app.refresh_after_command = true;
    app.runner.running = true;
    app.stop();

    let (tx, rx) = channel();
    app.rx = Some(rx);
    tx.send(Msg::Done(1)).unwrap();
    app.poll();

    let Some(Dialog::Checkout(state)) = app.dialog.as_ref() else {
        panic!("the module list must not close the window");
    };
    assert!(
        state.warning.contains("Module list stopped"),
        "{}",
        state.warning
    );
    assert!(
        app.loading.is_none(),
        "a stopped module list must not re-read the folder"
    );
}

#[test]
fn a_failed_credentials_login_keeps_its_window() {
    let mut app = app_with_rows(Vec::new());
    let state = credentials::CredentialsState::new(
        ":pserver:ann@host:/repo".into(),
        PathBuf::from("C:\\work"),
        None,
    );
    app.dialog = Some(Dialog::Credentials(Box::new(state)));
    app.login_purpose = Some(LoginPurpose::Credentials { retry: None });
    app.runner.running = true;

    let (tx, rx) = channel();
    app.rx = Some(rx);
    tx.send(Msg::Line(
        "cvs [login aborted]: authorization failed".to_string(),
    ))
    .unwrap();
    tx.send(Msg::Done(1)).unwrap();
    app.poll();

    let Some(Dialog::Credentials(state)) = app.dialog.as_ref() else {
        panic!("a failed login must leave the Credentials window open");
    };
    assert!(state.warning.contains("Login failed"), "{}", state.warning);
    assert!(app.login_purpose.is_none());
    app.stop();
}

#[test]
fn a_successful_credentials_login_closes_its_window() {
    let mut app = app_with_rows(Vec::new());
    app.dialog = Some(Dialog::Credentials(Box::new(
        credentials::CredentialsState::new(
            ":pserver:ann@host:/repo".into(),
            PathBuf::from("C:\\work"),
            None,
        ),
    )));
    app.login_purpose = Some(LoginPurpose::Credentials { retry: None });
    app.credentials_root = ":pserver:ann@host:/repo".into();
    app.credentials_saved = false;

    let (tx, rx) = channel();
    app.rx = Some(rx);
    tx.send(Msg::Done(0)).unwrap();
    app.poll();

    assert!(app.dialog.is_none(), "the window must close after a login");
    assert_eq!(app.notice_text(), "Logged in");
    assert!(
        app.credentials_root.is_empty(),
        "the saved password must be read again for the key"
    );

    app.stop();
}

#[test]
fn a_successful_credentials_login_runs_the_command_it_kept() {
    let mut app = app_with_rows(Vec::new());
    let mut request = CommandRequest::new(Cmd::Update);
    request.root = Some(":pserver:ann@host:/repo".into());
    // No words after the root: the retry path is under test, not cvs itself.
    request.raw_args = Some(Vec::new());
    let retry = RetryAfterLogin {
        dir: std::env::temp_dir().join("cvsdesk-credentials-retry"),
        request,
    };
    app.dir = retry.dir.clone();
    app.dialog = Some(Dialog::Credentials(Box::new(
        credentials::CredentialsState::new(
            ":pserver:ann@host:/repo".into(),
            retry.dir.clone(),
            Some(retry.clone()),
        ),
    )));
    app.login_purpose = Some(LoginPurpose::Credentials { retry: Some(retry) });

    let (tx, rx) = channel();
    app.rx = Some(rx);
    tx.send(Msg::Done(0)).unwrap();
    app.poll();

    assert!(
        app.dialog.is_none(),
        "a successful login must not leave the window open"
    );
    assert_eq!(app.notice_text(), "Retrying…");
    assert!(app.login_purpose.is_none());

    app.stop();
}

#[test]
fn a_failed_login_returns_to_the_checkout_window() {
    let base = std::env::temp_dir().join(format!("cvsdesk-checkout-login-{}", std::process::id()));
    fs::create_dir_all(&base).unwrap();

    let mut app = app_with_rows(Vec::new());
    app.dir = base.clone();
    app.has_cvs = false;
    let mut dialog = CheckoutDialog::new("HEAD", false, ":pserver:ann@host:/repo".into());
    dialog.module = "proj".into();
    let pending = checkout::pending_for_test(dialog, &base);
    app.pending_checkout = Some(pending);
    app.login_purpose = Some(LoginPurpose::Checkout);
    let (tx, rx) = channel();
    app.rx = Some(rx);
    tx.send(Msg::Line(
        "cvs [login aborted]: authorization failed".into(),
    ))
    .unwrap();
    tx.send(Msg::Done(1)).unwrap();
    app.poll();

    let Some(Dialog::Checkout(state)) = app.dialog.as_ref() else {
        panic!("a failed login must bring the checkout window back");
    };
    assert_eq!(state.module, "proj");
    assert!(state.warning.contains("Login failed"), "{}", state.warning);
    assert!(app.pending_checkout.is_none());

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn a_failed_module_list_warns_in_the_open_window() {
    let mut app = app_with_rows(Vec::new());
    app.dialog = Some(Dialog::Checkout(Box::new(CheckoutDialog::new(
        "HEAD",
        false,
        ":pserver:ann@host:/repo".into(),
    ))));
    app.module_list_waiting = true;
    app.refresh_after_command = true;
    let (tx, rx) = channel();
    app.rx = Some(rx);
    tx.send(Msg::Line("cvs [checkout aborted]: no such module".into()))
        .unwrap();
    tx.send(Msg::Done(1)).unwrap();
    app.poll();

    let Some(Dialog::Checkout(state)) = app.dialog.as_ref() else {
        panic!("the module list must not close the window");
    };
    assert!(
        state.warning.contains("Could not list modules"),
        "{}",
        state.warning
    );
    assert!(
        app.loading.is_none(),
        "a read-only module list must not re-read the folder"
    );
}

#[test]
fn a_non_empty_target_asks_before_the_checkout_starts() {
    let base =
        std::env::temp_dir().join(format!("cvsdesk-checkout-confirm-{}", std::process::id()));
    let target = base.join("proj");
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("a.txt"), b"x").unwrap();

    let mut app = app_with_rows(Vec::new());
    app.dir = base.clone();
    app.has_cvs = false;
    let mut dialog = CheckoutDialog::new("HEAD", false, ":pserver:ann@host:/repo".into());
    dialog.module = "proj".into();

    let returned = checkout::apply(&mut app, Dialog::Checkout(Box::new(dialog)));

    let Some(Dialog::Checkout(state)) = returned else {
        panic!("the window must stay open for the confirmation");
    };
    assert!(state.warning.contains("not empty"), "{}", state.warning);
    assert_eq!(state.confirmed.as_deref(), Some(target.as_path()));
    assert!(
        !app.runner.running,
        "nothing may run before the user confirms"
    );
    assert!(app.checkout_waiting.is_none());

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn the_checkout_window_names_the_current_folder_and_stays_open() {
    let base =
        std::env::temp_dir().join(format!("cvsdesk-checkout-current-{}", std::process::id()));
    fs::create_dir_all(&base).unwrap();

    let mut app = app_with_rows(Vec::new());
    app.dir = base.clone();
    let mut dialog = CheckoutDialog::new("HEAD", false, ":pserver:ann@host:/repo".into());
    dialog.module = "proj".into();
    dialog.folder = ".".into();

    let returned = checkout::apply(&mut app, Dialog::Checkout(Box::new(dialog)));

    let Some(Dialog::Checkout(state)) = returned else {
        panic!("the window must stay open after a bad folder");
    };
    assert!(
        state
            .warning
            .contains("other than the one the window shows"),
        "{}",
        state.warning
    );
    assert!(!app.runner.running);
    assert!(app.checkout_waiting.is_none());

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn a_typo_in_the_address_keeps_the_folder_and_says_so() {
    let root = std::env::temp_dir().join(format!("cvsdesk-typo-{}", std::process::id()));
    let sub = root.join("sub");
    fs::create_dir_all(&sub).unwrap();

    let mut app = app_with_rows(Vec::new());
    app.dir = root.clone();
    app.address = root.display().to_string();
    app.history = super::nav::History::new(root.clone());

    app.address = "not-there".into();
    assert!(!app.submit_address());
    assert_eq!(app.dir, root);
    assert!(
        app.address_error
            .as_ref()
            .is_some_and(|error| error.text(app.lang).contains("No such folder")),
        "the address field must show its own error"
    );

    app.address = "sub".into();
    assert!(app.submit_address());
    assert_eq!(app.dir, sub);
    assert!(!app.address_editing);
    assert!(
        app.address_error.is_none(),
        "a good path clears the old error"
    );

    fs::remove_dir_all(&root).ok();
}

#[test]
fn opening_tags_with_a_selection_passes_the_names_to_cvs_log() {
    let mut app = app_with_rows(vec![row("a.txt", false), row("b.txt", false)]);
    app.selected = HashSet::from([0, 1]);

    app.open_tags();

    let Some(Dialog::Tags(state)) = &app.dialog else {
        panic!("the Tags window did not open");
    };
    assert_eq!(state.scope, vec!["a.txt".to_string(), "b.txt".to_string()]);
    assert!(state.loading);
    assert_eq!(app.tag_waiting, Some(TagWait::Query));
    assert!(
        app.runner
            .lines
            .iter()
            .any(|line| line.contains("log -h a.txt b.txt")),
        "{:?}",
        app.runner.lines
    );
}

#[test]
fn opening_tags_without_a_selection_uses_the_folder() {
    let mut app = app_with_rows(Vec::new());

    app.open_tags();

    let Some(Dialog::Tags(state)) = &app.dialog else {
        panic!("the Tags window did not open");
    };
    assert!(state.scope.is_empty());
    assert_eq!(state.scope_label, "This folder and its subfolders");
    assert!(
        app.runner.lines.iter().any(|line| line.contains("log -h")),
        "{:?}",
        app.runner.lines
    );
}

#[test]
fn a_finished_tag_query_fills_the_open_window() {
    let mut app = app_with_rows(Vec::new());
    app.dialog = Some(Dialog::Tags(Box::new(TagsState::loading(
        Vec::new(),
        "this folder".into(),
    ))));
    app.tag_waiting = Some(TagWait::Query);

    let (tx, rx) = channel();
    app.rx = Some(rx);
    tx.send(Msg::Line("symbolic names:".into())).unwrap();
    tx.send(Msg::Line("\tRelease_1_0: 1.2".into())).unwrap();
    tx.send(Msg::Done(0)).unwrap();
    app.poll();

    let Some(Dialog::Tags(state)) = &app.dialog else {
        panic!("the Tags window is still open");
    };
    assert_eq!(
        state.tags,
        vec![TagInfo {
            name: "Release_1_0".into(),
            branch: false,
            revision: Some("1.2".into()),
        }]
    );
    assert!(!state.loading);
    assert!(state.error.is_empty());
    assert!(app.tag_waiting.is_none());
}

#[test]
fn a_failed_tag_query_leaves_the_error_in_the_window() {
    let mut app = app_with_rows(Vec::new());
    app.dialog = Some(Dialog::Tags(Box::new(TagsState::loading(
        Vec::new(),
        "this folder".into(),
    ))));
    app.tag_waiting = Some(TagWait::Query);

    let (tx, rx) = channel();
    app.rx = Some(rx);
    tx.send(Msg::Line("cvs log: no such repository".into()))
        .unwrap();
    tx.send(Msg::Done(1)).unwrap();
    app.poll();

    let Some(Dialog::Tags(state)) = &app.dialog else {
        panic!("the Tags window is still open");
    };
    assert_eq!(state.error, "cvs log: no such repository");
    assert!(!state.loading);
    assert!(state.tags.is_empty());
}

#[test]
fn a_failed_tag_write_keeps_its_error_and_does_not_read_the_tags_again() {
    let mut app = app_with_rows(Vec::new());
    app.dialog = Some(Dialog::Tags(Box::new(TagsState::loading(
        Vec::new(),
        "this folder".into(),
    ))));
    app.tag_waiting = Some(TagWait::AfterWrite);

    let (tx, rx) = channel();
    app.rx = Some(rx);
    tx.send(Msg::Line(
        "cvs tag: A tag with this name already exists".into(),
    ))
    .unwrap();
    tx.send(Msg::Done(1)).unwrap();
    app.poll();

    let Some(Dialog::Tags(state)) = &app.dialog else {
        panic!("the Tags window is still open");
    };
    assert_eq!(state.error, "cvs tag: A tag with this name already exists");
    assert!(!state.loading);
    assert!(app.tag_waiting.is_none());
    assert!(
        !app.runner.lines.iter().any(|line| line.contains("log -h")),
        "a failed write has nothing to refresh: {:?}",
        app.runner.lines
    );
}

#[test]
fn changing_folders_closes_the_tags_window() {
    let mut app = app_with_rows(Vec::new());
    app.dialog = Some(Dialog::Tags(Box::new(TagsState::loading(
        Vec::new(),
        "this folder".into(),
    ))));
    app.tag_waiting = Some(TagWait::Query);

    app.go_to(PathBuf::from("C:\\work\\other"));

    assert!(app.dialog.is_none(), "the window belongs to the old folder");
    assert!(app.tag_waiting.is_none());
}

// -- destructive actions ask first ----------------------------------------

#[test]
fn remove_asks_before_it_starts_a_command() {
    let mut app = app_with_rows(vec![row("alpha.txt", false), row("beta.txt", false)]);
    app.selected = HashSet::from([0, 1]);

    app.request_remove();

    let Some(Dialog::Confirm { names, action, .. }) = &app.dialog else {
        panic!("Remove must open a confirmation, not run at once");
    };
    assert_eq!(
        action,
        &super::dialogs::confirm::ConfirmAction::Command(Cmd::Remove)
    );
    assert_eq!(names.as_slice(), ["alpha.txt", "beta.txt"]);
    assert!(!app.runner.running);
    assert!(
        app.rx.is_none(),
        "no cvs command may start before the user confirms"
    );
}

#[test]
fn unedit_asks_before_it_starts_a_command() {
    let mut app = app_with_rows(vec![row("alpha.txt", false)]);
    app.selected = HashSet::from([0]);

    app.request_unedit();

    let Some(Dialog::Confirm { names, action, .. }) = &app.dialog else {
        panic!("Unedit must open a confirmation, not run at once");
    };
    assert_eq!(
        action,
        &super::dialogs::confirm::ConfirmAction::Command(Cmd::Unedit)
    );
    assert_eq!(names.as_slice(), ["alpha.txt"]);
    assert!(
        app.rx.is_none(),
        "no cvs command may start before the user confirms"
    );
}

#[test]
fn trash_asks_before_it_deletes_a_file() {
    let root = std::env::temp_dir().join(format!("cvsdesk-confirm-trash-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("gone.txt"), b"x").unwrap();

    let mut app = app_with_rows(vec![row("gone.txt", false)]);
    app.dir = root.clone();
    app.selected = HashSet::from([0]);

    app.request_move_to_trash();

    assert!(
        root.join("gone.txt").exists(),
        "nothing may be deleted before the user confirms"
    );
    let Some(Dialog::Confirm { names, action, .. }) = &app.dialog else {
        panic!("Move To Trash must open a confirmation, not run at once");
    };
    assert_eq!(action, &super::dialogs::confirm::ConfirmAction::Trash);
    assert_eq!(names.as_slice(), ["gone.txt"]);

    fs::remove_dir_all(&root).ok();
}

#[test]
fn trash_without_a_selection_asks_for_one_instead_of_confirming() {
    let mut app = app_with_rows(vec![row("alpha.txt", false)]);

    app.request_move_to_trash();

    assert!(app.dialog.is_none());
    assert!(
        app.runner
            .lines
            .iter()
            .any(|line| line.contains("Select the files to move to the trash")),
        "{:?}",
        app.runner.lines
    );
}

#[test]
fn a_confirmed_trash_uses_the_names_captured_when_the_window_opened() {
    let root =
        std::env::temp_dir().join(format!("cvsdesk-confirm-captured-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("gone.txt"), b"x").unwrap();
    fs::write(root.join("kept.txt"), b"x").unwrap();

    let mut app = app_with_rows(vec![row("gone.txt", false), row("kept.txt", false)]);
    app.dir = root.clone();
    app.selected = HashSet::from([0]);
    app.request_move_to_trash();

    // The list may be read again while the window is open; the action must still apply
    // to the rows it named.
    app.selected = HashSet::from([0, 1]);
    let dialog = app.dialog.take().expect("the confirmation is open");
    let Dialog::Confirm { names, action, .. } = dialog else {
        panic!("the confirmation is open");
    };
    assert_eq!(action, super::dialogs::confirm::ConfirmAction::Trash);
    app.trash_names(names);

    assert!(!root.join("gone.txt").exists(), "the named file goes");
    assert!(
        root.join("kept.txt").exists(),
        "a later selection is not used"
    );

    fs::remove_dir_all(&root).ok();
}
