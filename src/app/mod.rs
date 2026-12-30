//! The window's state and lifetime: the folder it shows, the command it runs and the
//! worker threads that feed both.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::time::Instant;

use cvsdesk::cvs::{CommandRequest, Msg, Runner};
#[cfg(debug_assertions)]
use cvsdesk::demo;
use cvsdesk::entries::{self, Row, State};
use cvsdesk::prefs::Prefs;
use cvsdesk::server_cache;

use crate::app::dialogs::checkout::{CheckoutMemory, PendingCheckout};
#[cfg(debug_assertions)]
use crate::app::dialogs::history::HistoryState;
#[cfg(debug_assertions)]
use crate::app::dialogs::tags::TagsState;
use crate::app::dialogs::Dialog;
use crate::app::files::{Filters, SortKey};
pub(crate) use crate::app::i18n::Language;
use crate::app::i18n::{entry_note, trf, Notice};
#[cfg(debug_assertions)]
use crate::app::shot::ShotJob;

mod actions;
mod dev;
mod dialogs;
mod feedback;
mod files;
mod i18n;
mod nav;
mod remote;
mod shell;
#[cfg(debug_assertions)]
mod shot;
mod trash;
mod ui;
mod update;
mod version_loader;

pub(crate) use dev::DevStartup;

#[cfg(test)]
mod tests;

/// How many uncaptured GPU errors this run has already reported. A broken pipeline repaints
/// every frame, so without a cap one failure would fill the log in seconds.
static GPU_ERRORS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Which pane at the bottom shows what.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum OutputKind {
    Console,
    Status,
    Annotate,
    Editors,
}

/// How much of the repository's own folder listing the window knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RemoteState {
    Off,
    Loading,
    Ready,
    Stopped,
    Failed,
}

impl OutputKind {
    fn title(self, lang: i18n::Language) -> &'static str {
        use i18n::tr;
        match self {
            OutputKind::Console => tr(lang, "Console", "控制台"),
            OutputKind::Status => tr(lang, "Status", "状态"),
            OutputKind::Annotate => tr(lang, "Annotate", "逐行标注"),
            OutputKind::Editors => tr(lang, "Editors & Watchers", "编辑者与监视者"),
        }
    }

    /// A stable id for egui state: the visible title changes with the language, but the
    /// pane's selection and focus must survive a language switch.
    fn key(self) -> &'static str {
        match self {
            OutputKind::Console => "console",
            OutputKind::Status => "status",
            OutputKind::Annotate => "annotate",
            OutputKind::Editors => "editors",
        }
    }
}

/// What the Tags window is waiting for when a cvs command finishes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum TagWait {
    /// A `cvs log -h` reply: fill or refresh the window's list.
    Query,
    /// A create or delete command: when it ends, read the tags again.
    AfterWrite,
    /// A `cvs log -r<tag>` reply: fill the selected row's details.
    Detail { tag: String },
}

/// A command that stopped for a missing pserver password, kept for a retry after login.
#[derive(Clone, Debug)]
pub(crate) struct RetryAfterLogin {
    pub dir: PathBuf,
    pub request: CommandRequest,
}

/// Why a login command is running: a checkout waiting for its password, a module list, or
/// the credentials window.
#[derive(Clone, Debug)]
pub(super) enum LoginPurpose {
    Checkout,
    Modules { root: String },
    Credentials { retry: Option<RetryAfterLogin> },
}

/// The file whose log reply will fill the File History window.
pub(super) struct HistoryWait {
    pub dir: PathBuf,
    pub root: String,
    pub file: String,
    pub working: String,
    pub working_state: State,
    /// True when an open File History window asked for a refresh.
    pub refresh: bool,
    /// True when the reply should open only the Diff window, as the file menu's Diff
    /// does, instead of the File History window.
    pub open_diff: bool,
}

/// The file menu action that has to wait for a server-only file to reach the working copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AfterGet {
    Open,
    Diff,
    History,
    Status,
    Update,
}

/// A server-only file was picked with an action that needs a working copy. cvs cannot
/// name a file that is not in `CVS/Entries`, so the fetch writes one placeholder record
/// and updates that name. cvs treats the missing file as lost, checks out the revision
/// the folder selects, and replaces the placeholder with the revision and keyword mode it
/// used.
#[derive(Clone, Debug)]
pub(super) struct GetThen {
    pub dir: PathBuf,
    pub file: String,
    pub act: AfterGet,
    /// True once the temporary `Entries` record was written, so a failed fetch can take
    /// it back instead of leaving a file the working copy claims to have.
    pub added: bool,
}

pub(crate) struct App {
    dir: PathBuf,
    /// True while a folder is on screen. A first start with no folder has `false`:
    /// `dir` is empty and every folder command is unavailable until one is opened.
    has_folder: bool,
    /// What the address bar shows. Kept in step with `dir`, and editable by the user.
    address: String,
    /// Why the typed path could not be opened; shown under the address field until the
    /// user edits it, cancels, or opens a valid path.
    address_error: Option<i18n::Notice>,
    /// True while the address bar is a text field taking the keyboard; false while it
    /// shows the readable tail of the current path.
    address_editing: bool,
    /// A click on the address label asks the field to take the keyboard. The request is
    /// made on the frame that draws the field, not on the click frame: AccessKit is given
    /// the focused id at the end of every frame, and a focus id that the same frame never
    /// drew is a contract violation its consumer panics on.
    focus_address: bool,
    /// The folders visited, so Back and Forward can walk them.
    history: nav::History,
    rows: Vec<Row>,
    notes: Vec<String>,
    has_cvs: bool,
    root: String,
    repository: String,
    /// The first line of `CVS/Tag`, e.g. `TBRANCH`: the folder's sticky tag. Empty means
    /// the folder follows HEAD.
    sticky: String,
    /// `CVS/Entries.Static` is present: this folder was checked out without all of its
    /// repository files. It is context, not an error.
    partial_checkout: bool,
    selected: HashSet<usize>,
    /// The row a Shift-click extends from: the last row picked by a plain or Ctrl
    /// click. Cleared when the selection is cleared or the folder is read again.
    anchor: Option<usize>,
    filters: Filters,
    /// True while the filter bar above the list is unfolded. The bar starts folded
    /// into the funnel button at the right of the nav bar, so it only takes a row
    /// when the user asks for it.
    filters_open: bool,
    /// What the search box above the list is looking for. Empty shows everything.
    search: String,
    /// True while the search field is open in the nav bar. Closing it clears `search`,
    /// so a collapsed box never hides a filter.
    search_open: bool,
    /// Set by the View menu, so the next frame hands the keyboard to the
    /// search box even though the request came before the box was drawn.
    focus_search: bool,
    sort: SortKey,
    sort_asc: bool,
    /// The display order: indices into `rows`, filtered and sorted. Rebuilt only when
    /// `order_dirty` says the rows, filters or sort column changed - not on every frame.
    order: Vec<usize>,
    order_dirty: bool,
    /// The per-state counts shown in the status bar, computed when the rows change.
    counts: Vec<(State, usize)>,
    runner: Runner,
    rx: Option<Receiver<Msg>>,
    /// The number of the last command started, so its log lines can be put in order, and
    /// when it started, so the closing line can say how long it took.
    cmd_seq: u64,
    run_started: Option<Instant>,
    /// A folder read running on a worker thread: the path it is reading and the channel
    /// that carries the finished rows back. Reading 15,000 entries must not freeze the window.
    load_rx: Option<Receiver<(PathBuf, entries::Loaded)>>,
    loading: Option<PathBuf>,
    load_started: Option<Instant>,
    /// The repository-name listing running beside the folder read.
    remote: Option<remote::Loader>,
    remote_state: RemoteState,
    /// Tests keep the network out; the window turns this on.
    remote_enabled: bool,
    remote_seq: u64,
    remote_lines: Vec<String>,
    /// Reads the running file listing's lines as they arrive, so names can appear before
    /// `rlog` has finished. A folder scan keeps its lines for `parse_update_dirs` instead.
    remote_parser: Option<cvsdesk::remote::Parser>,
    /// Names the parser found that the list has not taken yet.
    remote_pending: Vec<cvsdesk::remote::Found>,
    /// When the pending names were last merged, so a fast server cannot rebuild the
    /// list on every line.
    remote_last_merge: Instant,
    /// Direct repository names found so far, for the progress label.
    remote_found: usize,
    /// Set by Refresh server list: after the files are read, list the direct subfolders
    /// again to find folders that are new on the server.
    remote_folders_after: bool,
    /// The last complete or partial listing for each folder, kept for this run and the
    /// next ones. A `Cache` loaded from disk starts with the last week's names.
    remote_cache: remote::Cache,
    /// Background scans that outlived the folder they were started in.
    remote_done_tx: Sender<remote::Finished>,
    remote_done_rx: Receiver<remote::Finished>,
    detached: Vec<remote::Detached>,
    /// When the cache file was last written, so one scan does not write it every time.
    cache_saved: Instant,
    /// True when the running command can change the names the repository holds.
    names_after_command: bool,
    /// The row at the top of the list and the pixels of it above the viewport. A batch
    /// of names restores this row instead of moving what the reader is looking at.
    list_anchor: Option<(String, f32)>,
    /// Set when the next frame must restore `list_anchor`.
    pending_scroll: Option<(String, f32)>,
    /// True while the pointer is down or the wheel is moving. Name merges wait for a
    /// quiet frame, so the list never changes under an active pointer.
    list_interacting: bool,
    /// True when the read in flight was started to show a command's changes in place:
    /// the rows on screen stay until the new ones arrive, and the selection follows its
    /// names instead of being cleared.
    refresh_in_place: bool,
    /// True when the running command can change the working copy. The folder is read
    /// again only then; a query such as Log or Status leaves the list untouched.
    refresh_after_command: bool,
    /// The folder a checkout is expected to create. cvs succeeds, it is shown; any
    /// other command clears it, so an old value can never open the wrong folder.
    checkout_waiting: Option<PathBuf>,
    /// A checkout waiting for its login, or for a retry after a failure.
    pending_checkout: Option<PendingCheckout>,
    /// The login command that will resume a checkout or a module list.
    login_purpose: Option<LoginPurpose>,
    /// A foreground command kept for a retry when it stops for a missing password.
    last_command: Option<RetryAfterLogin>,
    /// The root whose `.cvspass` state the status bar key shows.
    credentials_root: String,
    /// Whether `credentials_root` has a saved password.
    credentials_saved: bool,
    /// A `checkout -c` reply is expected in the Console.
    module_list_waiting: bool,
    /// The fields of the last successful checkout, offered again for the same root.
    last_checkout: Option<CheckoutMemory>,
    pending: Vec<String>,
    captured: Vec<String>,
    /// The last finished reply of each pane that keeps one. Switching tabs shows what
    /// that pane last reported instead of the newest command's reply.
    pane_output: HashMap<OutputKind, Vec<String>>,
    /// The pane the running command reports into. While it runs, only that pane follows
    /// its output.
    running_kind: Option<OutputKind>,
    /// The file whose `cvs log` was asked for the File History or Diff window. When the
    /// command finishes, the captured log is parsed and the window opens or refreshes.
    history_waiting: Option<HistoryWait>,
    /// What the Tags window asked cvs for. Cleared when the window closes.
    tag_waiting: Option<TagWait>,
    /// A file menu action waiting for the server-only file it needs to be fetched.
    get_then: Option<GetThen>,
    /// The action once its file is in the working copy. It runs after the poll that
    /// ended the fetch, never inside that command's own finish path.
    after_get: Option<GetThen>,
    output: OutputKind,
    /// What the reader selected in the output pane in the last frame. Copy takes it when
    /// it is there, and while it is there the console stops following new output.
    output_selection: Option<String>,
    prefs: Prefs,
    /// The interface language last saved by the user, or the Windows display language on
    /// a first start. Changing it re-renders every stored notice on the next frame.
    lang: i18n::Language,
    dialog: Option<Dialog>,
    /// The update window's run, when it is open or an update waits for its restart.
    update: Option<update::Job>,
    /// Data for the status bar, never a pre-rendered sentence, so a language change also
    /// changes a message that is already on screen.
    status: Option<i18n::Notice>,
    /// The latest action result shown by the message bar above the status bar.
    notice: Option<feedback::OperationNotice>,
    /// Set when the user stops a running command, so its killed exit code is not
    /// reported as an error.
    stop_requested: bool,
    /// The photograph a development build was asked to take.
    #[cfg(debug_assertions)]
    shot: Option<ShotJob>,
}

impl App {
    pub(crate) fn new(
        cc: &eframe::CreationContext<'_>,
        start: Option<PathBuf>,
        dev: DevStartup,
    ) -> Self {
        #[cfg(not(debug_assertions))]
        let _ = dev;
        // wgpu's default handler panics on every uncaptured error. A second window
        // reconfigures its surface from a resize event, and the OpenGL backend can lose
        // the GPU-idle race there; log it and let the painter recover on the next frame.
        if let Some(render_state) = &cc.wgpu_render_state {
            let repaint = cc.egui_ctx.clone();
            render_state
                .device
                .on_uncaptured_error(std::sync::Arc::new(move |error| {
                    let seen = GPU_ERRORS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if seen < 3 {
                        log::error!(
                            target: "cvsdesk::gpu",
                            "uncaptured error n={} message={}",
                            seen,
                            cvsdesk::diag::scalar(&error.to_string())
                        );
                    } else if seen == 3 {
                        log::error!(
                            target: "cvsdesk::gpu",
                            "uncaptured error further=suppressed"
                        );
                    }
                    // A failed surface configure is recovered by the next paint, which
                    // reconfigures or recreates the surface it finds out of date.
                    repaint.request_repaint();
                }));
        }

        ui::fonts::install(&cc.egui_ctx);

        // egui keeps a style per theme and chooses one from the system theme after
        // creation, so the frame must be written into both or half of it falls back
        // to egui's defaults.
        cc.egui_ctx.all_styles_mut(|style| {
            style.spacing.item_spacing = egui::vec2(6.0, 4.0);
            style.spacing.button_padding = egui::vec2(6.0, 3.0);
            style.visuals = egui::Visuals::light();
        });
        ui::typography::install(&cc.egui_ctx);

        // One place owns the program's temporary folders: a crashed full-file diff
        // must not leave a revision checkout behind forever.
        match cvsdesk::temp::cleanup_stale() {
            Ok(removed) if removed > 0 => {
                log::info!(
                    target: "cvsdesk::startup",
                    "temp cleanup removed={}",
                    removed
                );
            }
            Ok(_) => {}
            Err(error) => log::warn!(
                target: "cvsdesk::startup",
                "temp cleanup result=error {}",
                cvsdesk::diag::io_error(&error)
            ),
        }

        // An update keeps the image it replaced until the next start: Windows cannot
        // delete a running file. This start deletes it, along with any copy an
        // interrupted install left behind. Only a portable copy replaces its own files;
        // an installed copy leaves this to its setup, and its folder is not writable.
        if cvsdesk::layout::install().is_portable() {
            if let Some(dir) = std::env::current_exe()
                .ok()
                .and_then(|exe| exe.parent().map(std::path::Path::to_path_buf))
            {
                match cvsdesk::update::cleanup(&dir) {
                    Ok(0) => {}
                    Ok(removed) => {
                        log::info!(target: "cvsdesk::update", "phase=cleanup removed={removed}")
                    }
                    Err(error) => log::warn!(
                        target: "cvsdesk::update",
                        "phase=cleanup result=error {}",
                        cvsdesk::diag::scalar(&error)
                    ),
                }
            }
        }

        let mut prefs = Prefs::load().unwrap_or_default();
        if prefs.log_debug && cvsdesk::diag::enable_debug_unless_explicit() {
            log::info!(target: "cvsdesk::settings", "level=debug source=preference");
        }
        // The names a previous run read are the first thing a folder shows; a folder older
        // than a week is forgotten by the cache itself. The window tests never read the
        // user's real cache file.
        let remote_cache = if cfg!(test) {
            server_cache::Cache::default()
        } else {
            server_cache::Cache::load(&server_cache::cache_file(), server_cache::now())
        };
        let (remote_done_tx, remote_done_rx) = channel();
        // A photograph or a development dialog must not show whatever this machine opened
        // last, and its path must not name the account that ran it. The documented
        // screenshot command points TEMP at a fictional folder; the sample working copy is
        // written there instead. A release build has none of these switches and never
        // creates the sample folder.
        #[cfg(debug_assertions)]
        let sample_start = if dev.shot.is_some()
            || dev.history
            || dev.diff
            || dev.checkout
            || dev.credentials
            || dev.tags
        {
            Some(demo::ensure())
        } else {
            None
        };
        #[cfg(not(debug_assertions))]
        let sample_start: Option<PathBuf> = None;
        let had_last = !prefs.last_dir.trim().is_empty();
        let legacy_sample = legacy_sample_dir();
        let (dir, source) = start_folder(start, sample_start, &legacy_sample, &mut prefs);
        if source == "none" && had_last {
            // The saved folder was gone or was the old generated sample: clear the key so
            // the stale path is never reopened or written back.
            let _ = Prefs::forget_last_dir();
        }
        log::info!(target: "cvsdesk::startup", "start folder source={}", source);
        let has_folder = dir.is_some();
        let dir = dir.unwrap_or_default();
        if has_folder {
            prefs.last_dir = dir.display().to_string();
        } else {
            prefs.last_dir.clear();
        }
        let filters = Filters::from_view(&prefs.view);
        let sort = SortKey::from_token(&prefs.view.sort);
        let sort_asc = prefs.view.sort_ascending;
        // A development switch wins for this run only, then a saved choice, then the
        // Windows display language.
        #[cfg(debug_assertions)]
        let forced_lang = dev.lang;
        #[cfg(not(debug_assertions))]
        let forced_lang: Option<Language> = None;
        let lang = forced_lang
            .or_else(i18n::load_saved_language)
            .unwrap_or_else(Language::system_ui);

        let mut app = Self {
            address: if has_folder {
                dir.display().to_string()
            } else {
                String::new()
            },
            address_error: None,
            address_editing: false,
            focus_address: false,
            history: if has_folder {
                nav::History::new(dir.clone())
            } else {
                nav::History::empty()
            },
            dir: dir.clone(),
            has_folder,
            rows: Vec::new(),
            notes: Vec::new(),
            has_cvs: false,
            root: String::new(),
            repository: String::new(),
            sticky: String::new(),
            partial_checkout: false,
            selected: HashSet::new(),
            anchor: None,
            filters,
            filters_open: false,
            search: String::new(),
            search_open: false,
            focus_search: false,
            sort,
            sort_asc,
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
            remote_enabled: true,
            remote_seq: 0,
            remote_lines: Vec::new(),
            remote_parser: None,
            remote_pending: Vec::new(),
            remote_last_merge: Instant::now(),
            remote_found: 0,
            remote_folders_after: false,
            remote_cache,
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
            pane_output: HashMap::new(),
            running_kind: None,
            history_waiting: None,
            tag_waiting: None,
            get_then: None,
            after_get: None,
            output: OutputKind::Console,
            output_selection: None,
            prefs,
            lang,
            dialog: None,
            update: None,
            status: None,
            notice: None,
            stop_requested: false,
            #[cfg(debug_assertions)]
            shot: dev.shot.clone().map(|p| ShotJob {
                path: PathBuf::from(p),
                frames: 0,
                requested: false,
                image: Default::default(),
            }),
        };
        if app.has_folder {
            app.reload();
        }
        let lang = app.lang;
        app.runner
            .lines
            .push(i18n::tr(lang, "CVS Desk ready.", "CVS Desk 已就绪。").to_string());
        if app.has_folder {
            let folder = app.dir.display().to_string();
            app.runner.lines.push(trf!(
                lang,
                "Folder: {folder}",
                "文件夹：{folder}",
                folder = folder
            ));
        }
        #[cfg(debug_assertions)]
        if dev.history {
            let log: Vec<String> = demo::SAMPLE_LOG.lines().map(|l| l.to_string()).collect();
            let history = cvsdesk::history::History::parse("main.c", &log);
            app.dialog = Some(Dialog::History(Box::new(HistoryState::demo(
                app.dir.clone(),
                app.root.clone(),
                "main.c".into(),
                "1.5".into(),
                history,
            ))));
            app.set_status(Notice::tr(
                "File History of a saved cvs log reply",
                "来自已保存 cvs log 回复的文件历史",
            ));
        }
        #[cfg(debug_assertions)]
        if dev.diff {
            let log: Vec<String> = demo::SAMPLE_LOG.lines().map(|l| l.to_string()).collect();
            let history = cvsdesk::history::History::parse("main.c", &log);
            app.dialog = Some(Dialog::Diff(Box::new(HistoryState::demo_diff(
                app.dir.clone(),
                app.root.clone(),
                "main.c".into(),
                "1.5".into(),
                history,
            ))));
            app.set_status(Notice::tr(
                "Diff of a saved cvs log reply",
                "来自已保存 cvs log 回复的差异",
            ));
        }
        #[cfg(debug_assertions)]
        if dev.prefs {
            // A check photographs fictional repositories, never the saved roots of the
            // machine that ran it.
            let mut draft = app.prefs.clone();
            draft.recent_roots = vec![
                ":pserver:ann@host:/repo".into(),
                ":pserver:bob@host:/repo2".into(),
            ];
            app.dialog = Some(Dialog::Preferences {
                tab: 0,
                draft: Box::new(draft),
                language: app.lang,
            });
        }
        #[cfg(debug_assertions)]
        if dev.checkout {
            let mut dialog = crate::app::dialogs::checkout::CheckoutDialog::new(
                "release_1_4",
                false,
                ":pserver:ann@host:/repo".to_string(),
            );
            dialog.module = "sampleproj".into();
            if let Some(last) = &app.last_checkout {
                last.restore(&mut dialog);
            }
            app.dialog = Some(Dialog::Checkout(Box::new(dialog)));
        }
        #[cfg(debug_assertions)]
        if dev.credentials {
            let state = crate::app::dialogs::credentials::CredentialsState::new(
                ":pserver:ann@host:/repo".to_string(),
                app.dir.clone(),
                None,
            );
            app.dialog = Some(Dialog::Credentials(Box::new(state)));
        }
        #[cfg(debug_assertions)]
        if dev.tags {
            let log: Vec<String> = demo::SAMPLE_TAGS_LOG
                .lines()
                .map(|line| line.to_string())
                .collect();
            app.dialog = Some(Dialog::Tags(Box::new(TagsState {
                scope: Vec::new(),
                scope_label: i18n::tr(app.lang, "sample file main.c", "示例文件 main.c").into(),
                tags: cvsdesk::tags::parse_log(&log),
                name: String::new(),
                branch: false,
                selected: Some("release_1_4".into()),
                confirm: None,
                detail: Some(cvsdesk::tags::TagDetail {
                    revision: "1.4".into(),
                    author: "ann".into(),
                    date_time: "2026-11-21 16:20:02".into(),
                    message: "Add the sample project".into(),
                }),
                detail_loading: false,
                detail_error: String::new(),
                loading: false,
                focus_name: false,
                error: String::new(),
            })));
            app.set_status(Notice::tr(
                "Tags of a saved cvs log reply",
                "来自已保存 cvs log 回复的标签",
            ));
        }
        #[cfg(debug_assertions)]
        if dev.about {
            app.dialog = Some(Dialog::About);
        }
        #[cfg(debug_assertions)]
        if dev.update {
            app.update = Some(update::Job::demo());
            app.dialog = Some(Dialog::Update);
        }
        app
    }

    /// Put a structured notice in the status bar. The text is rendered when the bar is
    /// drawn, so changing the language changes a message that is already there.
    pub(crate) fn set_status(&mut self, notice: i18n::Notice) {
        self.status = Some(notice);
    }

    /// The status bar text in the current language. Empty when nothing has been said.
    #[cfg(test)]
    pub(crate) fn status_text(&self) -> String {
        self.status
            .as_ref()
            .map(|notice| notice.text(self.lang))
            .unwrap_or_default()
    }

    // -- reading the folder -------------------------------------------------

    /// Read another folder from scratch. Only a folder change and an explicit Reload use
    /// this: the old rows go first so they can never be shown under the new address.
    fn reload(&mut self) {
        if !self.has_folder {
            return;
        }
        self.leave_remote();
        self.rows.clear();
        self.notes.clear();
        // The old root must never label the folder being read; it comes back with the
        // rows when the read finishes.
        self.root.clear();
        self.repository.clear();
        self.sticky.clear();
        self.partial_checkout = false;
        self.selected.clear();
        self.anchor = None;
        self.order.clear();
        self.order_dirty = true;
        self.counts.clear();
        self.set_status(Notice::tr("Reading folder…", "正在读取文件夹…"));
        self.read_folder(false);
    }

    /// Read the folder again after a command changed it. Unlike `reload`, the rows on
    /// screen stay while the read runs and the selection follows its names into the new
    /// list, so a command never looks like a folder change: no blank list, no jump to the
    /// top, no lost selection.
    fn refresh(&mut self) {
        if !self.has_folder {
            return;
        }
        self.read_folder(true);
    }

    /// Start reading the working folder on a worker thread. The window stays responsive;
    /// `poll_load` puts the result on screen when it arrives.
    fn read_folder(&mut self, in_place: bool) {
        if !self.has_folder {
            return;
        }
        let dir = self.dir.clone();
        self.refresh_in_place = in_place;
        self.load_started = Some(Instant::now());
        log::debug!(
            target: "cvsdesk::folder",
            "phase=read-start in_place={}",
            in_place
        );
        let (tx, rx) = channel();
        self.load_rx = Some(rx);
        self.loading = Some(dir.clone());
        std::thread::spawn(move || {
            if let Some(repair) = cvsdesk::cvs_client::work::dir::repair_repository(&dir) {
                log::info!(
                    target: "cvsdesk::folder",
                    "phase=repository-repair path={} from={} to={}",
                    cvsdesk::diag::file_name(
                        repair
                            .path
                            .file_name()
                            .and_then(|name| name.to_str())
                            .unwrap_or("Repository")
                    ),
                    repair.from,
                    repair.to
                );
            }
            let loaded = entries::load(&dir);
            let _ = tx.send((dir, loaded));
        });
    }

    /// Take a finished folder read, unless the user already moved to another folder.
    fn apply_load_result(&mut self, dir: PathBuf, loaded: entries::Loaded) {
        if dir != self.dir {
            return;
        }
        self.apply_loaded(loaded);
    }

    /// The same for a read that was meant to show a command's changes in place.
    fn apply_refresh_result(&mut self, dir: PathBuf, loaded: entries::Loaded) {
        if dir != self.dir {
            return;
        }
        let selected: HashSet<String> = self
            .selected
            .iter()
            .filter_map(|index| self.rows.get(*index))
            .map(|row| row.name.clone())
            .collect();
        let anchor = self
            .anchor
            .and_then(|index| self.rows.get(index))
            .map(|row| row.name.clone());

        self.install_loaded(loaded);

        self.selected = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| selected.contains(&row.name))
            .map(|(index, _)| index)
            .collect();
        self.anchor = anchor.and_then(|name| self.rows.iter().position(|row| row.name == name));
    }

    fn poll_load(&mut self) {
        let event = self.load_rx.as_ref().map(|rx| rx.try_recv());
        match event {
            Some(Ok((dir, loaded))) => {
                self.load_rx = None;
                let elapsed = self
                    .load_started
                    .take()
                    .map(|started| started.elapsed().as_millis())
                    .unwrap_or(0);
                let stale = dir != self.dir;
                let rows = loaded.rows.len();
                let notes = loaded.notes.len();
                let has_cvs = loaded.has_cvs;
                let partial = loaded.partial_checkout;
                if std::mem::take(&mut self.refresh_in_place) {
                    self.apply_refresh_result(dir, loaded);
                } else {
                    self.apply_load_result(dir, loaded);
                }
                if stale {
                    log::debug!(
                        target: "cvsdesk::folder",
                        "phase=read-end result=stale elapsed_ms={}",
                        elapsed
                    );
                } else {
                    log::info!(
                        target: "cvsdesk::folder",
                        "phase=read-end rows={} notes={} cvs={} partial={} elapsed_ms={}",
                        rows,
                        notes,
                        has_cvs,
                        partial,
                        elapsed
                    );
                }
            }
            Some(Err(TryRecvError::Disconnected)) => {
                self.load_rx = None;
                self.loading = None;
                self.refresh_in_place = false;
                self.load_started = None;
                log::error!(
                    target: "cvsdesk::folder",
                    "phase=read-end result=worker-vanished"
                );
                self.notify_error(Notice::tr("Could not read this folder", "无法读取此文件夹"));
            }
            _ => {}
        }
    }

    /// Put a fresh folder read on screen and drop what the old folder had selected.
    fn apply_loaded(&mut self, loaded: entries::Loaded) {
        self.install_loaded(loaded);
        self.selected.clear();
        self.anchor = None;
    }

    /// Put a folder read on screen. The one place rows, notes and counts are replaced, so
    /// the cached display order and the status counts are invalidated together.
    fn install_loaded(&mut self, loaded: entries::Loaded) {
        self.loading = None;
        let lang = self.lang;
        self.rows = loaded.rows;
        self.notes = loaded
            .notes
            .iter()
            .map(|note| entry_note(note, lang))
            .collect();
        self.has_cvs = loaded.has_cvs;
        self.root = loaded.root;
        self.repository = loaded.repository;
        self.sticky = loaded.sticky;
        self.partial_checkout = loaded.partial_checkout;
        self.order_dirty = true;
        self.counts = self.count_states();
        for n in &self.notes {
            if !self.runner.lines.iter().any(|l| l == n) {
                self.runner.lines.push(n.clone());
            }
        }
        let files = self.rows.iter().filter(|r| !r.is_dir).count();
        self.set_status(Notice::new(move |lang| match lang {
            Language::En if files == 1 => {
                trf!(lang, "1 file in this folder", "此文件夹中有 1 个文件")
            }
            _ => trf!(
                lang,
                "{count} files in this folder",
                "此文件夹中有 {count} 个文件",
                count = files
            ),
        }));
        self.start_remote_listing();
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll();
        let now = Instant::now();
        self.expire_notice(now);
        if let Some(deadline) = self.notice_deadline() {
            ctx.request_repaint_after(deadline.saturating_duration_since(now));
        }
        self.save_server_cache_if_due();
        #[cfg(debug_assertions)]
        self.shot_tick(ctx);
        if self.loading.is_some()
            || self.remote.is_some()
            || self.remote_state == RemoteState::Loading
            || self.runner.running
            || self.update.as_ref().is_some_and(update::Job::running)
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.ui_frame(ui, frame);
    }

    /// Keep the folder on screen for the next start. A photograph is taken by a check,
    /// not by the user, so a `--screenshot` run must not decide what opens next time.
    fn on_exit(&mut self) {
        if !self.taking_shot() {
            self.sync_view_prefs();
            if self.has_folder {
                let _ = Prefs::remember_last_dir(&self.dir);
            }
            let _ = self.prefs.remember_view();
            let _ = self.prefs.remember_roots();
            self.save_server_cache_now();
        }
    }
}

/// The folder the old releases generated on first start. A saved path naming it is not a
/// user's working copy: it is removed and treated as "no folder open".
fn legacy_sample_dir() -> PathBuf {
    std::env::temp_dir().join("cvsdesk-sample")
}

/// Pick the folder for a start, or `None` for the empty start page. An argument wins over
/// a development sample, which wins over the remembered folder. A remembered path that is
/// the old generated sample is removed instead of reopened.
fn start_folder(
    argument: Option<PathBuf>,
    sample: Option<PathBuf>,
    legacy_sample: &Path,
    prefs: &mut Prefs,
) -> (Option<PathBuf>, &'static str) {
    if let Some(dir) = argument {
        return (Some(dir), "argument");
    }
    if let Some(dir) = sample {
        return (Some(dir), "demo");
    }
    match prefs.last_folder() {
        Some(dir) if same_folder(&dir, legacy_sample) => {
            let _ = std::fs::remove_dir_all(&dir);
            prefs.last_dir.clear();
            (None, "none")
        }
        Some(dir) => (Some(dir), "last"),
        None => {
            prefs.last_dir.clear();
            (None, "none")
        }
    }
}

fn same_folder(left: &Path, right: &Path) -> bool {
    fn normalized(path: &Path) -> String {
        path.display()
            .to_string()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_ascii_lowercase()
    }
    normalized(left) == normalized(right)
}

/// The folder dialogs and checkout start from when the window has no folder of its own.
fn default_base_dir() -> PathBuf {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from);
    if let Some(home) = home {
        let documents = home.join("Documents");
        if documents.is_dir() {
            return documents;
        }
        if home.is_dir() {
            return home;
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

impl App {
    /// The folder this window acts on, or the user's documents folder for a dialog that
    /// may start before any working copy is open.
    pub(super) fn base_dir(&self) -> PathBuf {
        if self.has_folder {
            self.dir.clone()
        } else {
            default_base_dir()
        }
    }

    /// True while a development check is photographing the window.
    #[cfg(debug_assertions)]
    fn taking_shot(&self) -> bool {
        self.shot.is_some()
    }

    /// A release build never takes a photograph.
    #[cfg(not(debug_assertions))]
    fn taking_shot(&self) -> bool {
        false
    }
}

/// The system fonts the window would use, for `--font-info`.
#[cfg(debug_assertions)]
pub(crate) fn font_report() -> Vec<String> {
    ui::fonts::report()
}
