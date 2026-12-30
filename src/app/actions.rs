//! Running cvs, polling its output, and the actions the menus call.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, TryRecvError};
use std::time::Instant;

use cvsdesk::cvs::{Cmd, CommandRequest, Msg};
use cvsdesk::cvs_client::work::codec;
use cvsdesk::cvs_client::work::entries::{Entries, Entry, EntryLine};
use cvsdesk::entries::{Origin, State};
use cvsdesk::history::History;

use crate::app::dialogs::checkout;
use crate::app::dialogs::confirm::ConfirmAction;
use crate::app::dialogs::credentials;
use crate::app::dialogs::history::HistoryState;
use crate::app::dialogs::tags::TagsState;
use crate::app::dialogs::Dialog;
use crate::app::i18n::{tr, trf, Language, Notice};
use crate::app::{
    AfterGet, App, GetThen, HistoryWait, LoginPurpose, OutputKind, RetryAfterLogin, TagWait,
};

impl App {
    // -- running commands ---------------------------------------------------

    pub(super) fn start(&mut self, req: CommandRequest, kind: OutputKind) -> bool {
        // With no folder open only a login or module list reaches here (from Checkout);
        // it needs a real working directory, so use the same neutral base as the dialog.
        let dir = self.base_dir();
        self.start_in(dir, req, kind)
    }

    /// Start one command in `dir` instead of the folder the window is showing. File
    /// History keeps the folder it was opened from, so browsing elsewhere must not
    /// change where its refresh or diff preview runs.
    pub(super) fn start_in(
        &mut self,
        dir: PathBuf,
        mut req: CommandRequest,
        kind: OutputKind,
    ) -> bool {
        if self.runner.running {
            log::debug!(
                target: "cvsdesk::command",
                "phase=refused reason=busy from=start"
            );
            self.runner.lines.push(
                tr(
                    self.lang,
                    "Error : cvs is already running !",
                    "错误：cvs 已在运行！",
                )
                .to_string(),
            );
            self.output = OutputKind::Console;
            return false;
        }
        self.cmd_seq += 1;
        let id = self.cmd_seq;
        self.stop_requested = false;
        self.history_waiting = None;
        self.checkout_waiting = None;
        self.pending_checkout = None;
        self.login_purpose = None;
        self.last_command = None;
        self.module_list_waiting = false;
        // A new command replaces whatever the file menu was waiting to run.
        self.get_then = None;
        self.after_get = None;
        req.prune = self.prefs.prune;
        let password = req.password.clone();
        let root = self.root_for(&req);
        self.last_command = retry_for(&req, &dir, &self.dir, root.clone());
        let globals = self.prefs.globals();
        let args = req.to_args(&root, &globals);
        let line = req.to_line("cvs", &root, &globals);
        self.pending.clear();
        self.captured.clear();
        self.output = kind;
        let (tx, rx) = channel();
        self.rx = Some(rx);
        let refresh = req.refresh || req.cmd.changes_working_copy();
        let names_may_change = req.cmd.changes_server_names() || req.raw_args.is_some();
        let what = if req.raw_args.is_some() {
            "raw"
        } else {
            req.cmd.name()
        };
        log::info!(
            target: "cvsdesk::command",
            "id={} cmd={} phase=start files={} arg_count={} root={} raw={} refresh={}",
            id,
            what,
            req.files.len(),
            args.len(),
            if root.trim().is_empty() { "none" } else { "set" },
            req.raw_args.is_some(),
            refresh
        );
        self.run_started = Some(Instant::now());
        let started = self.runner.start(&dir, args, password, line, move |m| {
            let _ = tx.send(m);
        });
        if !started {
            // No worker was spawned, so there will never be a message on this channel.
            self.rx = None;
            self.run_started = None;
            log::warn!(
                target: "cvsdesk::command",
                "id={} phase=refused reason=empty-command",
                id
            );
        }
        self.running_kind = started.then_some(kind);
        self.refresh_after_command = started && refresh;
        self.names_after_command = started && names_may_change;
        started
    }

    /// The root one command runs against: the one the request named, else the folder's
    /// own `CVS/Root`. An empty string means cvs runs without `-d`.
    pub(super) fn root_for(&self, req: &CommandRequest) -> String {
        req.root.clone().unwrap_or_else(|| self.root.clone())
    }

    /// The root Checkout and Import open with: the working copy's root when there is one,
    /// otherwise the root used last, otherwise the old single-root setting.
    pub(super) fn default_connection(&self) -> String {
        if !self.root.trim().is_empty() {
            return self.root.clone();
        }
        if let Some(root) = self.prefs.recent_roots.first() {
            return root.clone();
        }
        self.prefs.cvsroot.trim().to_string()
    }

    /// Whether the open folder is a pserver working copy, so credentials apply to it.
    pub(super) fn root_is_pserver(&self) -> bool {
        !self.root.trim().is_empty()
            && cvsdesk::entries::parse_cvsroot(&self.root).0 == cvsdesk::entries::ConnKind::Pserver
    }

    /// Re-read whether the open folder's root has a saved password, once per root change.
    pub(super) fn refresh_credentials(&mut self) {
        let root = cvsdesk::entries::clean_root(&self.root);
        if root == self.credentials_root {
            return;
        }
        self.credentials_root = root.clone();
        self.credentials_saved = if root.trim().is_empty() || !self.root_is_pserver() {
            false
        } else {
            cvsdesk::cvs_client::passfile::scrambled_for(&root).is_some()
                || cvsdesk::cvs_client::registry::scrambled_for(&root).is_some()
        };
    }

    pub(super) fn open_commit_dialog(&mut self, text: String) {
        if self.selection_is_all_remote() {
            self.notify_warning(selected_on_server());
            return;
        }
        if !self.selected.is_empty() && self.selected_local_names().is_empty() {
            self.notify_warning(selected_hidden());
            return;
        }
        if self.selected.is_empty() && self.has_active_filter() {
            self.notify_warning(Notice::tr(
                "Select files, or clear the filter to commit this folder",
                "请选择文件，或清除筛选以提交此文件夹",
            ));
            return;
        }
        self.open_dialog(Dialog::Commit { text, force: false });
    }

    pub(super) fn cvs_command(&mut self, cmd: Cmd) {
        if self.selection_is_all_remote() {
            self.notify_warning(selected_on_server());
            return;
        }
        if !self.selected.is_empty() && self.selected_local_names().is_empty() {
            self.notify_warning(selected_hidden());
            return;
        }
        let files = self.selected_local_names();
        self.cvs_command_names(cmd, files);
    }

    /// The same command with an explicit file list. The file menu's wait-for-fetch path
    /// names its file directly, because the row list is read again while the fetch runs.
    pub(super) fn cvs_command_names(&mut self, cmd: Cmd, files: Vec<String>) {
        let mut req = CommandRequest::new(cmd.clone());
        req.files = files;
        if cmd == Cmd::QueryUpdate {
            req.query = true;
        }
        if cmd == Cmd::Checkout {
            req.readonly = true;
        }
        let kind = match cmd {
            Cmd::Status | Cmd::WatchOn | Cmd::WatchOff => OutputKind::Status,
            Cmd::Annotate => OutputKind::Annotate,
            Cmd::Editors | Cmd::Watchers => OutputKind::Editors,
            _ => OutputKind::Console,
        };
        self.start(req, kind);
    }

    pub(super) fn request_remove(&mut self) {
        self.request_command_confirmation(Cmd::Remove);
    }

    pub(super) fn request_unedit(&mut self) {
        self.request_command_confirmation(Cmd::Unedit);
    }

    /// Ask before a cvs command deletes files or throws away local changes. The names are
    /// captured now, so a folder read that finishes while the window is open cannot make
    /// the command act on a different selection.
    fn request_command_confirmation(&mut self, cmd: Cmd) {
        let lang = self.lang;
        if self.selection_is_all_remote() {
            self.notify_warning(selected_on_server());
            return;
        }
        let files = self.selected_local_names();
        if !self.selected.is_empty() && files.is_empty() {
            self.notify_warning(selected_hidden());
            return;
        }
        if files.is_empty() {
            // Nothing to confirm: let cvs report the empty request as it always has.
            self.cvs_command_names(cmd, files);
            return;
        }
        let count = count_files(lang, files.len());
        let (title, message, confirm_label) = match cmd {
            Cmd::Remove => (
                trf!(
                    lang,
                    "Remove {count}?",
                    "要移除 {count}吗？",
                    count = count
                ),
                tr(
                    lang,
                    "cvs will delete these files from the working copy and mark them as removed. Commit the removal to tell the server.",
                    "cvs 会从工作副本中删除这些文件并将其标记为已移除。提交这次移除后才会通知服务器。",
                )
                .to_string(),
                tr(lang, "Remove", "移除").to_string(),
            ),
            Cmd::Unedit => (
                trf!(
                    lang,
                    "Discard local edits to {count}?",
                    "要放弃 {count}的本地修改吗？",
                    count = count
                ),
                tr(
                    lang,
                    "Local changes to these files will be discarded and they will stop being marked as edited. This cannot be undone.",
                    "这些文件的本地修改将被丢弃，并且不再标记为处于编辑状态。此操作无法撤销。",
                )
                .to_string(),
                tr(lang, "Unedit", "取消保留编辑").to_string(),
            ),
            _ => return,
        };
        self.open_dialog(Dialog::Confirm {
            title,
            message,
            confirm_label,
            names: files,
            action: ConfirmAction::Command(cmd),
        });
    }

    pub(super) fn request_move_to_trash(&mut self) {
        let lang = self.lang;
        if self.selection_is_all_remote() {
            self.notify_warning(Notice::tr(
                "The selected rows are on the server; nothing local to delete",
                "所选行位于服务器上；本地没有可删除的内容",
            ));
            return;
        }
        let names = self.selected_local_names();
        if names.is_empty() {
            self.runner.lines.push(
                tr(
                    lang,
                    "Select the files to move to the trash first.",
                    "请先选择要移到回收站的文件。",
                )
                .to_string(),
            );
            return;
        }
        let count = count_items(lang, names.len());
        self.open_dialog(Dialog::Confirm {
            title: trf!(
                lang,
                "Move {count} to the Trash?",
                "要将 {count}移到回收站吗？",
                count = count
            ),
            message: tr(
                lang,
                "These files and folders will be moved to the Windows Trash. You can restore them from there until the Trash is emptied.",
                "这些文件和文件夹将被移到 Windows 回收站。在清空回收站之前，你可以从回收站中还原它们。",
            )
            .to_string(),
            confirm_label: tr(lang, "Move to Trash", "移到回收站").to_string(),
            names,
            action: ConfirmAction::Trash,
        });
    }

    /// Update the selected items, or this folder and its subfolders when nothing is
    /// selected. A server-only folder gets an empty working-folder skeleton and a
    /// server-only file gets a placeholder record first, so `cvs update -d` fetches them
    /// the same way it updates local items. `-d` also creates the subfolders a shallow
    /// checkout left on the server.
    pub(super) fn update_whole_folder(&mut self) {
        let targets = self.selected_visible_targets();
        if !self.selected.is_empty() && targets.is_empty() {
            self.notify_warning(selected_hidden());
            return;
        }
        if self.partial_checkout
            && targets
                .iter()
                .any(|(_, origin, _)| *origin == Origin::Remote)
        {
            self.notify_warning(partial_checkout_notice());
            return;
        }
        let mut added_entries = Vec::new();
        for (name, origin, is_dir) in &targets {
            if *origin != Origin::Remote {
                continue;
            }
            let prepared = if *is_dir {
                cvsdesk::cvs_client::work::skeleton::ensure_child(&self.dir, name)
                    .map(|_| false)
                    .map_err(|error| error.to_string())
            } else {
                write_remote_entry(&self.dir, name, "1.1", "")
            };
            match prepared {
                Ok(true) => added_entries.push(name.clone()),
                Ok(false) => {}
                Err(detail) => {
                    for added in &added_entries {
                        let _ = remove_remote_entry(&self.dir, added);
                    }
                    let notice = if *is_dir {
                        Notice::new(move |lang| {
                            trf!(
                                lang,
                                "Could not create folder: {detail}",
                                "无法创建文件夹：{detail}",
                                detail = detail
                            )
                        })
                    } else {
                        let file = name.clone();
                        Notice::new(move |lang| {
                            trf!(
                                lang,
                                "Could not write “{file}” into CVS/Entries: {detail}",
                                "无法将“{file}”写入 CVS/Entries：{detail}",
                                file = file,
                                detail = detail
                            )
                        })
                    };
                    self.notify_error(notice);
                    return;
                }
            }
        }
        let mut req = CommandRequest::new(Cmd::Update);
        req.files = targets.into_iter().map(|(name, _, _)| name).collect();
        req.extra = vec!["-d".to_string()];
        if !self.start(req, OutputKind::Console) {
            for added in &added_entries {
                let _ = remove_remote_entry(&self.dir, added);
            }
        }
    }

    /// Read one file's log and open or refresh its window when the reply arrives. The
    /// bottom pane keeps whatever the user was reading.
    pub(super) fn request_history(
        &mut self,
        dir: PathBuf,
        root: String,
        file: String,
        working: String,
        working_state: State,
        refresh: bool,
        open_diff: bool,
    ) {
        if root.trim().is_empty() {
            self.notify_warning(Notice::tr(
                "This folder is not a CVS working copy",
                "此文件夹不是 CVS 工作副本",
            ));
            return;
        }
        if self.runner.running {
            log::debug!(
                target: "cvsdesk::command",
                "phase=refused reason=busy from=history"
            );
            self.runner.lines.push(
                tr(
                    self.lang,
                    "Error : cvs is already running !",
                    "错误：cvs 已在运行！",
                )
                .to_string(),
            );
            self.output = OutputKind::Console;
            return;
        }
        let mut req = CommandRequest::new(Cmd::Log);
        req.files = vec![file.clone()];
        req.root = Some(root.clone());
        let previous = self.output;
        if !self.start_in(dir.clone(), req, OutputKind::Console) {
            return;
        }
        // The reply belongs to the File History window, not to a pane.
        self.running_kind = None;
        self.output = previous;
        if refresh {
            if let Some(Dialog::History(state)) = self.dialog.as_mut() {
                state.set_error(String::new());
                state.set_loading(true);
            }
        }
        self.notify_busy(if open_diff {
            Notice::new({
                let file = file.clone();
                move |lang| {
                    trf!(
                        lang,
                        "Reading diff of “{file}”",
                        "正在读取“{file}”的差异",
                        file = file
                    )
                }
            })
        } else {
            Notice::new({
                let file = file.clone();
                move |lang| {
                    trf!(
                        lang,
                        "Reading history of “{file}”",
                        "正在读取“{file}”的历史记录",
                        file = file
                    )
                }
            })
        });
        self.history_waiting = Some(HistoryWait {
            dir,
            root,
            file,
            working,
            working_state,
            refresh,
            open_diff,
        });
    }

    /// The Query > File History entry: it needs exactly one selected file.
    pub(super) fn history_selected(&mut self) {
        if self.selected.len() != 1 {
            self.notify_warning(Notice::tr(
                "Select one file to see its history",
                "请选择一个文件以查看其历史记录",
            ));
            return;
        }
        let Some(&index) = self.selected.iter().next() else {
            return;
        };
        let Some(row) = self.rows.get(index) else {
            return;
        };
        if row.is_dir {
            self.notify_warning(Notice::tr(
                "File History needs a file, not a folder",
                "文件历史需要选择文件，而不是文件夹",
            ));
            return;
        }
        if row.origin == cvsdesk::entries::Origin::Remote {
            self.notify_warning(Notice::tr(
                "The selected file is on the server; check it out first",
                "所选文件位于服务器上；请先检出",
            ));
            return;
        }
        self.request_history(
            self.dir.clone(),
            self.root.clone(),
            row.name.clone(),
            row.revision.clone(),
            row.state,
            false,
            false,
        );
    }

    /// The file menu's Diff: one local file, read its log, then open the Diff window
    /// with the working revision compared against the file on disk. The File History
    /// list stays closed, so the user lands on the comparison at once.
    pub(super) fn diff_selected_file(&mut self) {
        if self.selection_is_all_remote() {
            self.notify_warning(selected_on_server());
            return;
        }
        if self.selected.len() != 1 {
            self.notify_warning(Notice::tr(
                "Diff compares one file at a time",
                "差异比较一次只能处理一个文件",
            ));
            return;
        }
        let Some(&index) = self.selected.iter().next() else {
            return;
        };
        let Some(row) = self.rows.get(index) else {
            return;
        };
        if row.is_dir {
            self.notify_warning(Notice::tr(
                "Diff needs a file, not a folder",
                "差异比较需要选择文件，而不是文件夹",
            ));
            return;
        }
        if row.origin == cvsdesk::entries::Origin::Remote {
            self.notify_warning(Notice::tr(
                "The selected file is on the server; check it out first",
                "所选文件位于服务器上；请先检出",
            ));
            return;
        }
        if !self
            .selected_local_names()
            .iter()
            .any(|name| name == &row.name)
        {
            self.notify_warning(Notice::tr(
                "The selected row is hidden by the current filter; clear it or select a visible row",
                "所选行已被当前筛选隐藏；请清除筛选或选择可见的行",
            ));
            return;
        }
        self.request_history(
            self.dir.clone(),
            self.root.clone(),
            row.name.clone(),
            row.revision.clone(),
            row.state,
            false,
            true,
        );
    }

    /// What a file-menu action on `index` needs: a fetch of that one server-only file,
    /// nothing extra, or the reason it cannot run. cvs cannot name a file that is not in
    /// `CVS/Entries`, so the fetch writes that one record. The action therefore applies
    /// to the row the menu was opened on, not the selection.
    pub(super) fn plan_get(&self, act: AfterGet, index: usize) -> Result<Option<GetThen>, Notice> {
        let Some(row) = self.rows.get(index) else {
            return Err(Notice::tr(
                "The selected row is no longer in the list",
                "所选行已不在列表中",
            ));
        };
        if row.is_dir || row.origin != Origin::Remote {
            return Ok(None);
        }
        if self.repository.trim().is_empty() {
            return Err(Notice::tr(
                "This folder is not a CVS working copy",
                "此文件夹不是 CVS 工作副本",
            ));
        }
        if self.partial_checkout {
            return Err(partial_checkout_notice());
        }
        if act == AfterGet::Diff && self.selected.len() != 1 {
            return Err(Notice::tr(
                "Diff compares one file at a time",
                "差异比较一次只能处理一个文件",
            ));
        }
        Ok(Some(GetThen {
            dir: self.dir.clone(),
            file: row.name.clone(),
            act,
            added: false,
        }))
    }

    /// Write the one `Entries` record the client needs before it will name a server-only
    /// file, then update that name. The record's revision is only a placeholder: cvs
    /// treats a missing working file as lost, checks out the revision the folder selects,
    /// and replaces the record with the revision and keyword mode the server reports.
    pub(super) fn start_get(&mut self, mut plan: GetThen) {
        if plan.dir != self.dir {
            self.notify_warning(folder_changed());
            return;
        }
        if plan.dir.join(&plan.file).is_file() {
            let file = plan.file.clone();
            self.notify_warning(Notice::new(move |lang| {
                trf!(
                    lang,
                    "“{file}” is already in this folder",
                    "“{file}”已存在于当前文件夹中",
                    file = file
                )
            }));
            self.refresh();
            return;
        }
        match write_remote_entry(&plan.dir, &plan.file, "1.1", "") {
            Ok(added) => {
                plan.added = added;
                self.start_fetch(plan);
            }
            Err(error) => {
                log::warn!(
                    target: "cvsdesk::ui",
                    "action=get-then result=entries-error"
                );
                let file = plan.file;
                let detail = error.to_string();
                self.notify_error(Notice::new(move |lang| {
                    trf!(
                        lang,
                        "Could not write “{file}” into CVS/Entries: {detail}",
                        "无法将“{file}”写入 CVS/Entries：{detail}",
                        file = file,
                        detail = detail
                    )
                }));
            }
        }
    }

    /// Queue the fetch a server-only row needs. False means the action can run now.
    pub(super) fn fetch_first(&mut self, action: AfterGet, index: usize) -> bool {
        match self.plan_get(action, index) {
            Ok(Some(plan)) => {
                self.start_get(plan);
                true
            }
            Ok(None) => false,
            Err(notice) => {
                self.notify_warning(notice);
                true
            }
        }
    }

    /// Start `update <file>` for the record just written. The record is taken back if the
    /// command cannot start, so a stalled fetch leaves no phantom file.
    pub(super) fn start_fetch(&mut self, plan: GetThen) -> bool {
        if plan.dir != self.dir {
            rollback_entry(&plan);
            self.notify_warning(folder_changed());
            return false;
        }
        let mut req = CommandRequest::new(Cmd::Update);
        req.files = vec![plan.file.clone()];
        let file = plan.file.clone();
        self.notify_busy(Notice::new(move |lang| {
            trf!(
                lang,
                "Getting “{file}” from the server…",
                "正在从服务器获取“{file}”…",
                file = file
            )
        }));
        if self.start_in(plan.dir.clone(), req, OutputKind::Console) {
            // Fetching one file that is already on the server cannot change the names
            // the repository holds. Keep the cached listing, so the refresh after the
            // command does not read the folder's names again.
            self.names_after_command = false;
            self.get_then = Some(plan);
            true
        } else {
            rollback_entry(&plan);
            false
        }
    }

    /// Run the action that waited for its file. The fetch's own reply has already been
    /// taken apart, so this runs at the end of the poll, never inside that command's
    /// finish path.
    fn run_after_get(&mut self) {
        let Some(plan) = self.after_get.take() else {
            return;
        };
        if plan.dir != self.dir {
            self.notify_warning(folder_changed());
            return;
        }
        match plan.act {
            AfterGet::Open => {
                let file = plan.file.clone();
                self.notify_info(Notice::new(move |lang| {
                    trf!(lang, "Opening “{file}”", "正在打开“{file}”", file = file)
                }));
                self.open_names(&[plan.file]);
            }
            AfterGet::Status => {
                let file = plan.file.clone();
                self.notify_busy(Notice::new(move |lang| {
                    trf!(
                        lang,
                        "Reading status of “{file}”",
                        "正在读取“{file}”的状态",
                        file = file
                    )
                }));
                self.cvs_command_names(Cmd::Status, vec![plan.file]);
            }
            AfterGet::Update => {
                let file = plan.file;
                self.notify_success(Notice::new(move |lang| {
                    trf!(lang, "Fetched “{file}”", "已获取“{file}”", file = file)
                }));
            }
            AfterGet::Diff | AfterGet::History => {
                let file = plan.file;
                let Some((revision, state)) = working_record(&plan.dir, &file) else {
                    self.notify_warning(Notice::new(move |lang| {
                        trf!(
                            lang,
                            "“{file}” is not in the working copy",
                            "工作副本中没有“{file}”",
                            file = file
                        )
                    }));
                    return;
                };
                self.request_history(
                    plan.dir,
                    self.root.clone(),
                    file,
                    revision,
                    state,
                    false,
                    plan.act == AfterGet::Diff,
                );
            }
        }
    }

    /// Open the Tags window for the selected items, or for the current folder when
    /// nothing is selected. The window appears at once and its list follows the reply.
    pub(super) fn open_tags(&mut self) {
        if self.runner.running {
            log::debug!(
                target: "cvsdesk::command",
                "phase=refused reason=busy from=tags-open"
            );
            self.notify_warning(Notice::tr(
                "Stop cvs before managing tags",
                "请先停止 cvs，再管理标签",
            ));
            return;
        }
        if !self.has_cvs {
            self.notify_warning(Notice::tr(
                "This folder is not a CVS working copy",
                "此文件夹不是 CVS 工作副本",
            ));
            return;
        }
        if self.selection_is_all_remote() {
            self.notify_warning(selected_on_server());
            return;
        }
        let scope = self.selected_local_names();
        if !self.selected.is_empty() && scope.is_empty() {
            self.notify_warning(selected_hidden());
            return;
        }
        let label = if scope.is_empty() {
            tr(
                self.lang,
                "This folder and its subfolders",
                "此文件夹及其子文件夹",
            )
            .to_string()
        } else {
            trf!(
                self.lang,
                "{count} selected item(s)",
                "已选择 {count} 项",
                count = scope.len()
            )
        };
        self.dialog = Some(Dialog::Tags(Box::new(TagsState::loading(scope, label))));
        self.request_tags();
    }

    /// Ask for the tag list. `poll` parses the captured reply into the open window.
    pub(super) fn request_tags(&mut self) {
        if self.runner.running {
            log::debug!(
                target: "cvsdesk::command",
                "phase=refused reason=busy from=tags-refresh"
            );
            if let Some(Dialog::Tags(state)) = self.dialog.as_mut() {
                state.loading = false;
                state.error = tr(
                    self.lang,
                    "Another cvs command is running",
                    "另一个 cvs 命令正在运行",
                )
                .to_string();
            }
            return;
        }
        let scope = match self.dialog.as_ref() {
            Some(Dialog::Tags(state)) => state.scope.clone(),
            _ => return,
        };
        let mut req = CommandRequest::new(Cmd::Log);
        req.files = scope;
        req.extra = vec!["-h".into()];
        self.tag_waiting = Some(TagWait::Query);
        let previous = self.output;
        self.start(req, OutputKind::Console);
        // Reading tags is a background detail; leave the pane the user was reading on screen.
        self.running_kind = None;
        self.output = previous;
        if let Some(Dialog::Tags(state)) = self.dialog.as_mut() {
            state.loading = true;
            state.error.clear();
        }
    }

    pub(super) fn poll(&mut self) {
        self.poll_load();
        self.poll_remote();
        self.poll_update();
        let lang = self.lang;
        let mut msgs = Vec::new();
        let mut vanished = false;
        if let Some(rx) = &self.rx {
            loop {
                match rx.try_recv() {
                    Ok(m) => msgs.push(m),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        vanished = true;
                        break;
                    }
                }
            }
        }
        // A worker that died without a `Done` must not leave the window saying "cvs
        // running" forever. Report it as a failed command and let the usual finish path
        // clear every window that was waiting on it.
        if vanished && !msgs.iter().any(|m| matches!(m, Msg::Done(_))) {
            log::error!(
                target: "cvsdesk::command",
                "id={} phase=worker result=vanished",
                self.cmd_seq
            );
            msgs.push(Msg::Line(
                tr(
                    lang,
                    "The cvs worker stopped without reporting a result.",
                    "cvs 工作线程未报告结果就停止了。",
                )
                .into(),
            ));
            msgs.push(Msg::Done(1));
        }
        let mut finished = false;
        let mut exit_code: Option<i32> = None;
        let mut stopped = false;
        for m in msgs {
            match m {
                Msg::Line(l) => {
                    self.runner.lines.push(l.clone());
                    self.pending.push(l);
                }
                Msg::Done(code) => {
                    finished = true;
                    exit_code = Some(code);
                    // A command this program stopped on request is stopped, not failed.
                    if self.stop_requested {
                        stopped = true;
                        self.stop_requested = false;
                        self.runner
                            .lines
                            .push(tr(lang, "Stopped.", "已停止。").into());
                    } else if code != 0 {
                        self.runner.lines.push(trf!(
                            lang,
                            "cvs returned an non-zero error code ({code})",
                            "cvs 返回了非零错误码（{code}）",
                            code = code
                        ));
                    }
                    self.runner.finish(code);
                }
            }
        }
        if finished {
            self.clear_busy_notice();
            let kind = self.running_kind.take();
            let output = std::mem::take(&mut self.pending);
            // A history or tag read runs for another window, not for the pane: its reply
            // must not replace what the reader was looking at.
            let background = self.history_waiting.is_some() || self.tag_waiting.is_some();
            self.captured = output.clone();
            if !background {
                if let Some(kind) = kind {
                    self.pane_output.insert(kind, output);
                }
            }
            self.rx = None;
            // Capture the finished command's own flags before a follow-up command (a login
            // that resumes a checkout, or a tag query) replaces them.
            let refresh = std::mem::take(&mut self.refresh_after_command);
            let names_changed = std::mem::take(&mut self.names_after_command);
            let elapsed = self
                .run_started
                .take()
                .map(|started| started.elapsed().as_millis())
                .unwrap_or(0);
            let login_purpose = self.login_purpose.take();
            let module_list = std::mem::take(&mut self.module_list_waiting);
            let checkout_dir = self.checkout_waiting.take();
            let had_login = login_purpose.is_some();
            let had_checkout = checkout_dir.is_some();
            let mut moved = false;
            let mut checkout_failed = false;
            if let Some(purpose) = login_purpose {
                let ok = exit_code == Some(0) && !stopped;
                match purpose {
                    LoginPurpose::Checkout => {
                        if ok {
                            if let Some(pending) = self.pending_checkout.take() {
                                if let Some(pending) = checkout::start_pending(self, pending) {
                                    checkout::reopen(
                                        self,
                                        pending,
                                        tr(
                                            lang,
                                            "Could not start the checkout. See the Console.",
                                            "无法启动检出。请查看控制台。",
                                        )
                                        .to_string(),
                                    );
                                    checkout_failed = true;
                                    self.notify_error(Notice::tr(
                                        "Could not start the checkout",
                                        "无法启动检出",
                                    ));
                                }
                            }
                            self.credentials_root.clear();
                        } else {
                            let message = if stopped {
                                "Stopped.".to_string()
                            } else {
                                command_error(&self.captured, lang)
                            };
                            let lower = message.to_ascii_lowercase();
                            let save_failure = lower.contains("home directory")
                                || lower.contains("cvspass")
                                || lower.contains("permission denied")
                                || lower.contains("access is denied");
                            if let Some(pending) = self.pending_checkout.take() {
                                let warning = if stopped {
                                    tr(
                                        lang,
                                        "Login stopped. The checkout has not run.",
                                        "登录已停止，检出尚未执行。",
                                    )
                                    .to_string()
                                } else if save_failure {
                                    trf!(
                                        lang,
                                        "The server accepted the password, but cvs could not save it in .cvspass. Check that your home folder is writable, then try again. ({message})",
                                        "服务器接受了密码，但 cvs 无法将其保存在 .cvspass 中。请检查主文件夹是否可写，然后重试。（{message}）",
                                        message = message
                                    )
                                } else {
                                    trf!(
                                        lang,
                                        "Login failed: {message}",
                                        "登录失败：{message}",
                                        message = message
                                    )
                                };
                                checkout::reopen(self, pending, warning);
                            }
                            checkout_failed = true;
                            if stopped {
                                self.notify_info(Notice::tr("Login stopped", "登录已停止"));
                            } else {
                                self.notify_error(Notice::tr(
                                    "Login failed — see the Checkout window",
                                    "登录失败——请查看“检出”窗口",
                                ));
                            }
                        }
                    }
                    LoginPurpose::Modules { root } => {
                        if ok {
                            if !checkout::start_module_list(self, root) {
                                checkout::warn_dialog(
                                    self,
                                    tr(
                                        lang,
                                        "Could not start the module list. See the Console.",
                                        "无法启动模块列表读取。请查看控制台。",
                                    ),
                                );
                            }
                            self.credentials_root.clear();
                        } else {
                            let message = if stopped {
                                tr(lang, "Stopped.", "已停止。").to_string()
                            } else {
                                command_error(&self.captured, lang)
                            };
                            let warning = if stopped {
                                tr(
                                    lang,
                                    "Login stopped. The module list has not run.",
                                    "登录已停止，模块列表尚未读取。",
                                )
                                .to_string()
                            } else {
                                trf!(
                                    lang,
                                    "Login failed: {message}",
                                    "登录失败：{message}",
                                    message = message
                                )
                            };
                            checkout::warn_dialog(self, warning);
                            if stopped {
                                self.notify_info(Notice::tr("Login stopped", "登录已停止"));
                            } else {
                                self.notify_error(Notice::tr(
                                    "Login failed — see the Checkout window",
                                    "登录失败——请查看“检出”窗口",
                                ));
                            }
                        }
                    }
                    LoginPurpose::Credentials { retry } => {
                        if ok {
                            if let Some(retry) = retry {
                                if matches!(self.dialog, Some(Dialog::Credentials(_))) {
                                    self.dialog = None;
                                }
                                let dir = retry.dir.clone();
                                let request = retry.request.clone();
                                if self.start_in(dir, request, OutputKind::Console) {
                                    self.notify_busy(Notice::tr("Retrying…", "正在重试…"));
                                } else {
                                    credentials::open_retry(self, retry);
                                    if let Some(Dialog::Credentials(state)) = self.dialog.as_mut() {
                                        state.warning = tr(
                                            lang,
                                            "Could not start the command. See the Console.",
                                            "无法启动命令。请查看控制台。",
                                        )
                                        .into();
                                    }
                                }
                            } else {
                                if matches!(self.dialog, Some(Dialog::Credentials(_))) {
                                    self.dialog = None;
                                }
                                self.notify_success(Notice::tr("Logged in", "已登录"));
                            }
                            self.credentials_root.clear();
                        } else {
                            let message = if stopped {
                                tr(lang, "Stopped.", "已停止。").to_string()
                            } else {
                                command_error(&self.captured, lang)
                            };
                            if let Some(Dialog::Credentials(state)) = self.dialog.as_mut() {
                                state.warning = if stopped {
                                    tr(lang, "Login stopped.", "登录已停止。").to_string()
                                } else {
                                    trf!(
                                        lang,
                                        "Login failed: {message}",
                                        "登录失败：{message}",
                                        message = message
                                    )
                                };
                            }
                            if stopped {
                                self.notify_info(Notice::tr("Login stopped", "登录已停止"));
                            } else {
                                self.notify_error(Notice::tr("Login failed", "登录失败"));
                            }
                        }
                    }
                }
            }
            // A checkout that worked has created a folder worth showing. Anything else
            // that just ended leaves the window where it is.
            if let Some(dir) = checkout_dir {
                let ok = exit_code == Some(0) && dir.is_dir();
                log::info!(
                    target: "cvsdesk::command",
                    "id={} checkout result={} code={}",
                    self.cmd_seq,
                    if ok { "ok" } else { "failed" },
                    exit_code.unwrap_or(-1)
                );
                if ok {
                    let last = self
                        .pending_checkout
                        .as_ref()
                        .map(|pending| pending.memory());
                    if let Some(last) = last {
                        self.last_checkout = Some(last);
                    }
                    self.pending_checkout = None;
                    self.go_to(dir);
                    let path = self.dir.display().to_string();
                    self.notify_success(Notice::new(move |lang| {
                        trf!(
                            lang,
                            "Checked out into {path}",
                            "已检出到 {path}",
                            path = path
                        )
                    }));
                    moved = true;
                } else {
                    checkout_failed = true;
                    let message = if stopped {
                        "Stopped.".to_string()
                    } else {
                        command_error(&self.captured, lang)
                    };
                    if let Some(pending) = self.pending_checkout.take() {
                        let warning = if stopped {
                            tr(
                                lang,
                                "Checkout stopped. The folder may be partial; click Checkout to retry.",
                                "检出已停止。文件夹可能不完整；请点击“检出”重试。",
                            )
                            .to_string()
                        } else if needs_password(&message) {
                            trf!(
                                lang,
                                "No saved password for this root. Enter the password above and click Checkout again. ({message})",
                                "此根路径没有已保存的密码。请在上方输入密码，然后再次点击“检出”。（{message}）",
                                message = message
                            )
                        } else {
                            trf!(
                                lang,
                                "Checkout failed: {message}",
                                "检出失败：{message}",
                                message = message
                            )
                        };
                        checkout::reopen(self, pending, warning);
                        if stopped {
                            self.notify_info(Notice::tr("Checkout stopped", "检出已停止"));
                        } else {
                            self.notify_error(Notice::tr(
                                "Checkout failed — see the Checkout window",
                                "检出失败——请查看“检出”窗口",
                            ));
                        }
                    }
                }
            }
            if module_list {
                if stopped {
                    checkout::warn_dialog(
                        self,
                        tr(lang, "Module list stopped.", "模块列表读取已停止。"),
                    );
                    self.notify_info(Notice::tr("Module list stopped", "模块列表读取已停止"));
                } else if exit_code == Some(0) {
                    checkout::warn_dialog(self, "");
                    self.notify_info(Notice::tr(
                        "Module list is in the Console",
                        "模块列表已显示在控制台中",
                    ));
                } else {
                    let message = command_error(&self.captured, lang);
                    checkout::warn_dialog(
                        self,
                        trf!(
                            lang,
                            "Could not list modules: {message}",
                            "无法列出模块：{message}",
                            message = message
                        ),
                    );
                    self.notify_error_console(Notice::tr(
                        "Could not list modules — see the Console",
                        "无法列出模块——请查看控制台",
                    ));
                }
            }
            // A normal command that stopped before its request began for a missing or
            // wrong password gets the credentials window, and the request runs again
            // after the login. Checkout, a login and a module list handle their own.
            if !stopped
                && exit_code != Some(0)
                && !background
                && !had_login
                && !had_checkout
                && !module_list
                && self.dialog.is_none()
            {
                let message = command_error(&self.captured, lang);
                if needs_password(&message) {
                    if let Some(retry) = self.last_command.take() {
                        credentials::open_retry(self, retry);
                    }
                }
            }
            if let Some(wait) = self.history_waiting.take() {
                let history = History::parse(&wait.file, &self.captured);
                let error = first_error(&self.captured, lang);
                log::info!(
                    target: "cvsdesk::history",
                    "id={} revisions={} tags={} error={}",
                    self.cmd_seq,
                    history.revisions.len(),
                    history.tags.len(),
                    !error.is_empty()
                );
                if history.revisions.is_empty() {
                    let message = if error.is_empty() {
                        tr(lang, "No revisions returned", "未返回任何修订版本").to_string()
                    } else {
                        error
                    };
                    if wait.refresh {
                        if let Some(Dialog::History(state)) = self.dialog.as_mut() {
                            if state.file() == wait.file {
                                state.set_error(message);
                            }
                        }
                    } else {
                        let file = wait.file.clone();
                        self.notify_error(Notice::new(move |lang| {
                            trf!(
                                lang,
                                "No history for “{file}”: {message}",
                                "没有“{file}”的历史记录：{message}",
                                file = file,
                                message = message
                            )
                        }));
                    }
                } else if wait.refresh {
                    if let Some(Dialog::History(state)) = self.dialog.as_mut() {
                        if state.file() == wait.file {
                            state.replace_history(history, wait.working, wait.working_state);
                        }
                    }
                } else {
                    let mut state = HistoryState::new(
                        wait.dir,
                        wait.root,
                        wait.file,
                        wait.working,
                        wait.working_state,
                        history,
                    );
                    if wait.open_diff {
                        state.open_local_diff();
                        self.open_dialog(Dialog::Diff(Box::new(state)));
                    } else {
                        self.open_dialog(Dialog::History(Box::new(state)));
                    }
                }
            }
            // The create or delete that just ended still needs the file list read again;
            // `refresh` was captured before any tag query could replace the flag.
            if let Some(wait) = self.tag_waiting.take() {
                let code = exit_code.unwrap_or(-1);
                match wait {
                    TagWait::Query => {
                        let tags = cvsdesk::tags::parse_log(&self.captured);
                        let error = if code == 0 {
                            String::new()
                        } else {
                            first_error(&self.captured, lang)
                        };
                        log::info!(
                            target: "cvsdesk::tags",
                            "id={} query tags={} code={} error={}",
                            self.cmd_seq,
                            tags.len(),
                            code,
                            !error.is_empty()
                        );
                        if let Some(Dialog::Tags(state)) = self.dialog.as_mut() {
                            state.tags = tags;
                            state.loading = false;
                            state.error = error;
                            state.detail = None;
                            state.detail_loading = false;
                            state.detail_error.clear();
                            if let Some(selected) = &state.selected {
                                if !state.tags.iter().any(|tag| &tag.name == selected) {
                                    state.selected = None;
                                    state.confirm = None;
                                }
                            }
                        }
                    }
                    TagWait::Detail { tag } => {
                        // A branch detail is read from its oldest revision; a plain tag
                        // from its newest. The list still says which kind this tag is.
                        let newest = match self.dialog.as_ref() {
                            Some(Dialog::Tags(state)) => state
                                .tags
                                .iter()
                                .find(|known| known.name == tag)
                                .map_or(true, |known| !known.branch),
                            _ => true,
                        };
                        let detail = cvsdesk::tags::parse_detail(&self.captured, newest);
                        let error = if code == 0 {
                            String::new()
                        } else {
                            first_error(&self.captured, lang)
                        };
                        log::info!(
                            target: "cvsdesk::tags",
                            "id={} detail found={} code={} error={}",
                            self.cmd_seq,
                            detail.is_some(),
                            code,
                            !error.is_empty()
                        );
                        if let Some(Dialog::Tags(state)) = self.dialog.as_mut() {
                            state.detail_loading = false;
                            if state.selected.as_deref() == Some(tag.as_str()) {
                                match detail {
                                    Some(detail) => {
                                        state.detail = Some(detail);
                                        state.detail_error.clear();
                                    }
                                    None => {
                                        state.detail = None;
                                        state.detail_error = if error.is_empty() {
                                            tr(
                                                lang,
                                                "No revision details for this tag.",
                                                "此标签没有修订版本详情。",
                                            )
                                            .to_string()
                                        } else {
                                            error
                                        };
                                    }
                                }
                            }
                        }
                    }
                    TagWait::AfterWrite => {
                        if code == 0 {
                            log::info!(
                                target: "cvsdesk::tags",
                                "id={} phase=write result=ok",
                                self.cmd_seq
                            );
                            self.request_tags();
                        } else {
                            log::warn!(
                                target: "cvsdesk::tags",
                                "id={} phase=write result=failed code={}",
                                self.cmd_seq,
                                code
                            );
                            // Nothing changed, so there is nothing to read again. Keep
                            // cvs's first error line in the window instead of clearing it
                            // with a refresh query.
                            let error = first_error(&self.captured, lang);
                            if let Some(Dialog::Tags(state)) = self.dialog.as_mut() {
                                state.loading = false;
                                state.error = error;
                            }
                        }
                    }
                }
            }
            // The file menu asked for a server-only file to be fetched before its action
            // runs. The placeholder record is already in CVS/Entries; the update replaces
            // it with the server's revision. A failed or stopped fetch takes the record
            // back instead of leaving a file the working copy claims to have.
            if let Some(plan) = self.get_then.take() {
                let code = exit_code.unwrap_or(-1);
                let arrived = plan.dir.join(&plan.file).is_file();
                if stopped || code != 0 || !arrived {
                    rollback_entry(&plan);
                    log::warn!(
                        target: "cvsdesk::ui",
                        "action=get-then result=failed code={} arrived={}",
                        code,
                        arrived
                    );
                    if stopped || code != 0 {
                        let file = plan.file.clone();
                        let detail = command_error(&self.captured, lang);
                        self.notify_error_console(Notice::new(move |lang| {
                            trf!(
                                lang,
                                "Could not fetch “{file}” from the server: {detail}",
                                "无法从服务器获取“{file}”：{detail}",
                                file = file,
                                detail = detail
                            )
                        }));
                    } else {
                        let file = plan.file.clone();
                        self.notify_error_console(Notice::new(move |lang| {
                            trf!(
                                lang,
                                "The server did not send “{file}”; the request was not run",
                                "服务器未发送“{file}”；未执行请求",
                                file = file
                            )
                        }));
                    }
                    if plan.dir == self.dir {
                        self.refresh_remote_listing();
                    }
                } else if plan.dir != self.dir {
                    self.notify_warning(folder_changed());
                } else {
                    log::info!(target: "cvsdesk::ui", "action=get-then result=ok");
                    self.after_get = Some(plan);
                }
            }
            // Only a command that writes the working copy re-reads it, and then in place:
            // a query leaves the list exactly as it was, and a write keeps its selection,
            // scroll position and rows until the new ones arrive.
            if refresh && !moved && !checkout_failed && !module_list {
                if names_changed && exit_code == Some(0) && !stopped {
                    self.forget_server_names();
                }
                self.refresh();
            }
            let bad = !self.captured.is_empty()
                && self
                    .captured
                    .iter()
                    .any(|l| l.contains("No such file") || l.contains("not installed"));
            if bad {
                // CVS is probably not installed; the console holds the reason it printed.
                self.output = OutputKind::Console;
            }
            log::info!(
                target: "cvsdesk::command",
                "id={} phase=end code={} elapsed_ms={} lines={} stopped={}",
                self.cmd_seq,
                exit_code.unwrap_or(-1),
                elapsed,
                self.captured.len(),
                stopped
            );
            self.run_after_get();
        }
    }

    pub(super) fn stop(&mut self) {
        // A stop the user asked for is not a failure: note it, and keep Msg::Done from
        // reporting the killed process's exit code as a non-zero error.
        let was_running = self.runner.running;
        log::info!(
            target: "cvsdesk::command",
            "id={} phase=stop-requested running={}",
            self.cmd_seq,
            was_running
        );
        let was_history = self.history_waiting.is_some();
        self.history_waiting = None;
        self.tag_waiting = None;
        if let Some(plan) = self.get_then.take() {
            rollback_entry(&plan);
        }
        self.after_get = None;
        if !was_running {
            // Nothing will report a result, so no follow-up can use these.
            self.checkout_waiting = None;
            self.pending_checkout = None;
            self.login_purpose = None;
            self.module_list_waiting = false;
        }
        if let Some(Dialog::Tags(state)) = self.dialog.as_mut() {
            state.loading = false;
        }
        let lang = self.lang;
        if was_history {
            if let Some(Dialog::History(state)) = self.dialog.as_mut() {
                state.set_error(tr(lang, "Stopped.", "已停止。").into());
            }
        }
        self.runner.stop();
        self.stop_requested = was_running;
        self.runner
            .lines
            .push(tr(lang, "Stop requested.", "已请求停止。").into());
        if was_running {
            self.notify_info(Notice::tr("CVS stopped", "CVS 已停止"));
        } else {
            self.notify_info(Notice::tr("No command was running", "没有正在运行的命令"));
        }
    }

    pub(super) fn open_dialog(&mut self, d: Dialog) {
        // A dialog owns the keyboard now; do not leave a half-typed path behind it.
        self.address_editing = false;
        if self.has_folder {
            self.address = self.dir.display().to_string();
        } else {
            self.address.clear();
        }
        self.dialog = Some(d);
    }

    /// Open the Checkout window for the folder on screen, or for the neutral base folder
    /// when the window starts with no folder open.
    pub(super) fn open_checkout_dialog(&mut self) {
        let mut state = crate::app::dialogs::checkout::CheckoutDialog::new(
            "",
            self.prefs.checkout_ro,
            self.default_connection(),
        );
        if let Some(last) = &self.last_checkout {
            last.restore(&mut state);
        }
        if !self.has_folder {
            state.base = Some(self.base_dir());
            state.base_has_cvs = Some(false);
            state.base_root = Some(String::new());
        }
        self.open_dialog(Dialog::Checkout(Box::new(state)));
    }

    // -- local actions ------------------------------------------------------

    pub(super) fn open_folder(&mut self, frame: &eframe::Frame) {
        if self.runner.running {
            log::debug!(
                target: "cvsdesk::command",
                "phase=refused reason=busy from=open-folder"
            );
            self.notify_warning(Notice::tr(
                "Stop cvs before opening another folder",
                "请先停止 cvs，再打开其他文件夹",
            ));
            return;
        }
        self.address_editing = false;
        if self.has_folder {
            self.address = self.dir.display().to_string();
        } else {
            self.address.clear();
        }
        let lang = self.lang;
        let mut dialog = rfd::FileDialog::new()
            .set_title(tr(lang, "Open folder", "打开文件夹"))
            .set_parent(frame);
        let start = self.base_dir();
        if start.is_dir() {
            dialog = dialog.set_directory(start);
        }
        if let Some(dir) = dialog.pick_folder() {
            self.go_to(dir);
            let folder = self.dir.display().to_string();
            self.runner.lines.push(trf!(
                lang,
                "Folder: {folder}",
                "文件夹：{folder}",
                folder = folder
            ));
        }
    }

    pub(super) fn explore(&mut self) {
        if !self.has_folder {
            return;
        }
        let dir = self.dir.display().to_string();
        let lang = self.lang;
        match std::process::Command::new("explorer.exe").arg(&dir).spawn() {
            Ok(_) => self.runner.lines.push(trf!(
                lang,
                "Opening “{dir}” in the file browser",
                "正在文件资源管理器中打开“{dir}”",
                dir = dir
            )),
            Err(error) => {
                log::warn!(
                    target: "cvsdesk::ui",
                    "action=explore result=error {}",
                    cvsdesk::diag::io_error(&error)
                );
                self.notify_error(Notice::tr(
                    "Could not open the folder in Explorer",
                    "无法在资源管理器中打开该文件夹",
                ));
            }
        }
    }

    /// Show the folder the diagnostics log is written to. The menu item exists so a user
    /// asked for the log does not have to know where `%LOCALAPPDATA%` is.
    pub(super) fn open_log_folder(&mut self) {
        let dir = cvsdesk::diag::log_dir();
        let _ = std::fs::create_dir_all(&dir);
        match std::process::Command::new("explorer.exe").arg(&dir).spawn() {
            Ok(_) => log::info!(target: "cvsdesk::ui", "action=open-log-folder result=ok"),
            Err(error) => log::warn!(
                target: "cvsdesk::ui",
                "action=open-log-folder result=error {}",
                cvsdesk::diag::io_error(&error)
            ),
        }
    }

    /// Open the entry's folder in Explorer with the entry itself selected.
    pub(super) fn reveal_in_explorer(&mut self, name: &str) {
        if !self.has_folder {
            return;
        }
        let path = self.dir.join(name);
        let lang = self.lang;
        match std::process::Command::new("explorer.exe")
            .arg("/select,")
            .arg(&path)
            .spawn()
        {
            Ok(_) => {
                let file = path.display().to_string();
                self.runner.lines.push(trf!(
                    lang,
                    "Showing “{file}” in the file browser",
                    "正在文件资源管理器中显示“{file}”",
                    file = file
                ));
            }
            Err(error) => {
                log::warn!(
                    target: "cvsdesk::ui",
                    "action=reveal result=error {}",
                    cvsdesk::diag::io_error(&error)
                );
                self.notify_error(Notice::tr(
                    "Could not show the file in Explorer",
                    "无法在资源管理器中显示该文件",
                ));
            }
        }
    }

    pub(super) fn edit_selected(&mut self) {
        if self.selection_is_all_remote() {
            self.notify_warning(Notice::tr(
                "The selected file is on the server; check it out first",
                "所选文件位于服务器上；请先检出",
            ));
            return;
        }
        let names = self.selected_local_names();
        self.open_names(&names);
    }

    /// Open each named file in the program the system associates with its type. The file
    /// menu's fetch path names its files directly, because the row list is read again
    /// while the fetch runs.
    pub(super) fn open_names(&mut self, names: &[String]) {
        let lang = self.lang;
        for n in names {
            let path = self.dir.join(n);
            // The shell resolves a relative path against the process folder, not the
            // working copy's folder, so the path is made absolute first.
            let path = std::path::absolute(&path).unwrap_or(path);
            match crate::app::shell::open(&path) {
                Ok(_) => {
                    let file = path.display().to_string();
                    self.runner.lines.push(trf!(
                        lang,
                        "Opening {file}",
                        "正在打开 {file}",
                        file = file
                    ));
                }
                Err(error) => {
                    // One line for the action, not one per selected file, and no path:
                    // the reason is the diagnosis.
                    log::warn!(
                        target: "cvsdesk::ui",
                        "action=open result=error reason={}",
                        error
                    );
                    self.notify_error(Notice::tr("Could not open the file", "无法打开该文件"));
                    break;
                }
            }
        }
    }

    pub(super) fn checked_out_edit(&mut self) {
        if self.selection_is_all_remote() {
            self.notify_warning(selected_on_server());
            return;
        }
        let files = self.selected_local_names();
        if !self.selected.is_empty() && files.is_empty() {
            self.notify_warning(selected_hidden());
            return;
        }
        let mut req = CommandRequest::new(Cmd::Edit);
        req.files = files;
        req.extra = vec!["-c".into()];
        self.start(req, OutputKind::Console);
    }

    /// Open a folder that is not on disk yet by writing only its CVS control files, then
    /// let the normal folder navigation show it. Its files stay on the server and are
    /// listed as `On server` until an update fetches them.
    pub(super) fn ensure_and_open_dir(&mut self, name: String) {
        let lang = self.lang;
        if self.runner.running || self.loading.is_some() {
            log::debug!(
                target: "cvsdesk::command",
                "phase=refused reason=busy from=new-folder"
            );
            self.notify_warning(Notice::tr(
                "Wait for the running command or folder read to finish",
                "请等待正在运行的命令或文件夹读取完成",
            ));
            return;
        }
        if !self.has_cvs || self.repository.trim().is_empty() {
            self.notify_warning(Notice::tr(
                "This folder is not a CVS working copy",
                "此文件夹不是 CVS 工作副本",
            ));
            return;
        }
        let path = self.dir.join(&name);
        if path.is_dir() {
            self.go_to(path);
            return;
        }
        match cvsdesk::cvs_client::work::skeleton::ensure_child(&self.dir, &name) {
            Ok(_) => {
                self.runner.lines.push(trf!(
                    lang,
                    "Created empty folder: {name}",
                    "已创建空文件夹：{name}",
                    name = name
                ));
                let folder = name.clone();
                self.notify_success(Notice::new(move |lang| {
                    trf!(
                        lang,
                        "Created empty folder: {folder}",
                        "已创建空文件夹：{folder}",
                        folder = folder
                    )
                }));
                self.go_to(path);
            }
            Err(error) => {
                let detail = error.to_string();
                self.notify_error(Notice::new(move |lang| {
                    trf!(
                        lang,
                        "Could not create folder: {detail}",
                        "无法创建文件夹：{detail}",
                        detail = detail
                    )
                }));
            }
        }
    }

    /// Move exactly `names` to the trash. The confirmation window calls this with the
    /// names it showed, so a newer selection cannot change what is deleted.
    pub(super) fn trash_names(&mut self, names: Vec<String>) {
        let lang = self.lang;
        let mut index = Entries::read(&self.dir).ok();
        let mut drop_records: Vec<String> = Vec::new();
        let mut records_to_report: Vec<String> = Vec::new();
        let mut deleted: HashSet<String> = HashSet::new();
        for name in &names {
            let is_folder_record = index
                .as_ref()
                .is_some_and(|entries| entries.directories().any(|recorded| recorded == name));
            // A folder entry may record a full path, in which case `join` keeps it as it
            // is; a plain name is resolved against the folder on screen.
            let path = self.dir.join(name);
            if !path.exists() {
                if is_folder_record {
                    // The row is the record, and the record is there; saying "Not found"
                    // would describe the folder, not the thing being deleted.
                    drop_records.push(name.clone());
                    records_to_report.push(name.clone());
                    deleted.insert(name.clone());
                } else {
                    let file = path.display().to_string();
                    self.runner.lines.push(trf!(
                        lang,
                        "Not found: {file}",
                        "未找到：{file}",
                        file = file
                    ));
                }
                continue;
            }
            match crate::app::trash::move_to_trash(&path) {
                Ok(()) => {
                    let file = path.display().to_string();
                    self.runner.lines.push(trf!(
                        lang,
                        "Moved to the trash: {file}",
                        "已移到回收站：{file}",
                        file = file
                    ));
                    deleted.insert(name.clone());
                    if is_folder_record {
                        drop_records.push(name.clone());
                    }
                }
                Err(error) => {
                    let file = path.display().to_string();
                    self.runner.lines.push(trf!(
                        lang,
                        "Cannot move to the trash: {file} ({detail})",
                        "无法移到回收站：{file}（{detail}）",
                        file = file,
                        detail = error
                    ));
                }
            }
        }

        if !drop_records.is_empty() {
            if let Some(entries) = index.as_mut() {
                for name in &drop_records {
                    entries.remove_directory(name);
                }
                match entries.write(&self.dir, codec::for_dir(&self.dir)) {
                    Ok(()) => {
                        for name in &records_to_report {
                            self.runner.lines.push(trf!(
                                lang,
                                "Removed the folder entry: {name}",
                                "已移除文件夹条目：{name}",
                                name = name
                            ));
                        }
                    }
                    Err(error) => {
                        self.runner.lines.push(trf!(
                            lang,
                            "Cannot write CVS/Entries: {detail}",
                            "无法写入 CVS/Entries：{detail}",
                            detail = error
                        ));
                        // The records are still there, so their rows must stay too.
                        for name in &drop_records {
                            deleted.remove(name);
                        }
                    }
                }
            }
        }

        self.apply_deleted(&deleted);
    }

    /// Take the deleted rows out of the list in place. Re-reading the whole folder would
    /// lose the selection and scroll position, and this folder can hold thousands of
    /// files; a versioned file stays as Missing, everything else goes away.
    fn apply_deleted(&mut self, deleted: &HashSet<String>) {
        if deleted.is_empty() {
            return;
        }
        let old = std::mem::take(&mut self.rows);
        let mut rows = Vec::with_capacity(old.len());
        let mut new_index: Vec<Option<usize>> = Vec::with_capacity(old.len());
        for mut row in old {
            if deleted.contains(&row.name) {
                if row.is_dir || row.state == State::Unknown {
                    new_index.push(None);
                    continue;
                }
                // Only the states that come from the file's own timestamp change when
                // the file leaves. An added, removed or conflicted entry keeps its state
                // after a reload too, so it must keep it here.
                if matches!(row.state, State::Unchanged | State::Modified) {
                    row.state = State::Missing;
                }
            }
            new_index.push(Some(rows.len()));
            rows.push(row);
        }
        self.rows = rows;
        self.selected = self
            .selected
            .iter()
            .filter_map(|index| new_index.get(*index).copied().flatten())
            .collect();
        self.anchor = self
            .anchor
            .and_then(|index| new_index.get(index).copied().flatten());
        self.order.clear();
        self.order_dirty = true;
        self.counts = self.count_states();
        let files = self.rows.iter().filter(|row| !row.is_dir).count();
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
    }
}

fn selected_on_server() -> Notice {
    Notice::tr(
        "The selected rows are on the server; check them out first",
        "所选行位于服务器上；请先检出",
    )
}

fn partial_checkout_notice() -> Notice {
    Notice::tr(
        "This is a partial checkout; cvs will not add missing files here. Check the folder out fully first.",
        "这是部分检出；cvs 不会在此处添加缺失的文件。请先完整检出此文件夹。",
    )
}

fn selected_hidden() -> Notice {
    Notice::tr(
        "The selected rows are hidden by the current filter; clear it or select visible rows",
        "所选行已被当前筛选隐藏；请清除筛选或选择可见的行",
    )
}

fn folder_changed() -> Notice {
    Notice::tr(
        "The folder changed; the request was not run",
        "文件夹已更改；未执行请求",
    )
}

fn count_files(lang: Language, count: usize) -> String {
    if lang == Language::En && count == 1 {
        "1 file".to_string()
    } else {
        trf!(lang, "{count} files", "{count} 个文件", count = count)
    }
}

fn count_items(lang: Language, count: usize) -> String {
    if lang == Language::En && count == 1 {
        "1 item".to_string()
    } else {
        trf!(lang, "{count} items", "{count} 项", count = count)
    }
}

/// The revision the fetched file has in `CVS/Entries`. The row list is read again in
/// the background, and File History needs the revision it should highlight now.
pub(super) fn working_record(dir: &Path, name: &str) -> Option<(String, State)> {
    let entries = Entries::read(dir).ok()?;
    entries.lines.iter().find_map(|line| match line {
        EntryLine::File(entry) if entry.name == name => {
            Some((entry.revision.clone(), State::Unchanged))
        }
        _ => None,
    })
}

/// Write the one `Entries` record cvs needs before it will name a server-only file. The
/// revision may be a placeholder: a missing working file makes the record "lost", so cvs
/// checks out the head and rewrites the record from the server's reply. Returns true when
/// a record was added; an existing record is the truth and stays.
pub(super) fn write_remote_entry(
    dir: &Path,
    name: &str,
    revision: &str,
    options: &str,
) -> Result<bool, String> {
    let mut entries = Entries::read(dir).map_err(|error| error.to_string())?;
    if entries.file(name).is_some() {
        return Ok(false);
    }
    entries.set_file(Entry::new(name, revision, "", options, ""));
    entries
        .write(dir, codec::for_dir(dir))
        .map_err(|error| error.to_string())?;
    Ok(true)
}

/// Take the placeholder record back. Only a record this action added is removed; a real
/// one, and one whose file did arrive, stays.
pub(super) fn remove_remote_entry(dir: &Path, name: &str) -> Result<(), String> {
    let mut entries = Entries::read(dir).map_err(|error| error.to_string())?;
    if entries.file(name).is_none() {
        return Ok(());
    }
    entries.remove_file(name);
    entries
        .write(dir, codec::for_dir(dir))
        .map_err(|error| error.to_string())
}

/// Drop the temporary record when its fetch did not produce the file.
fn rollback_entry(plan: &GetThen) {
    if !plan.added || plan.dir.join(&plan.file).is_file() {
        return;
    }
    if let Err(error) = remove_remote_entry(&plan.dir, &plan.file) {
        log::warn!(
            target: "cvsdesk::ui",
            "action=get-then result=rollback-error {}",
            error
        );
    }
}

/// The first line of a failed reply, for the small error line inside a dialog.
fn first_error(lines: &[String], lang: Language) -> String {
    lines
        .iter()
        .find(|line| !line.trim().is_empty())
        .cloned()
        .unwrap_or_else(|| tr(lang, "cvs failed", "cvs ????").to_string())
}

/// The line a person should read when a command fails. A login greets the reader before
/// it fails, and a checkout prints progress first, so the first non-empty line is often
/// not the error.
fn command_error(lines: &[String], lang: Language) -> String {
    // `cvs [login aborted]: ...` is the line worth showing, before any progress or status
    // line that happens to contain another keyword.
    if let Some(line) = lines
        .iter()
        .find(|line| line.to_ascii_lowercase().contains("aborted]:"))
    {
        return line.clone();
    }
    lines
        .iter()
        .find(|line| {
            let trimmed = line.trim_start();
            if trimmed.starts_with("Logging in to ")
                || trimmed.starts_with("cvs server: Updating ")
                || trimmed.starts_with("cvs checkout: Updating ")
                || is_status_line(trimmed)
            {
                return false;
            }
            let lower = line.to_ascii_lowercase();
            lower.contains("aborted")
                || lower.contains("failed")
                || lower.contains("refused")
                || lower.contains("cannot")
                || lower.contains("could not")
                || lower.contains("no saved password")
                || lower.contains("not installed")
                || lower.contains("permission denied")
                || lower.contains("access is denied")
        })
        .or_else(|| lines.iter().rev().find(|line| !line.trim().is_empty()))
        .cloned()
        .unwrap_or_else(|| tr(lang, "cvs failed", "cvs ????").to_string())
}

/// The request to replay after a login. Only a foreground command in the window's folder
/// is kept; checkout, login and logout handle their own flow, and a command from another
/// folder has a different root and would retry in the wrong place.
fn retry_for(
    req: &CommandRequest,
    dir: &Path,
    app_dir: &Path,
    root: String,
) -> Option<RetryAfterLogin> {
    if dir != app_dir
        || matches!(req.cmd, Cmd::Login | Cmd::Logout | Cmd::Checkout)
        || root.trim().is_empty()
    {
        return None;
    }
    let mut request = req.clone();
    request.root = Some(root);
    Some(RetryAfterLogin {
        dir: dir.to_path_buf(),
        request,
    })
}

/// Whether a failed command stopped before its request began because the pserver password
/// is missing or wrong. These are the client's own lines, so no server text can match them
/// by accident.
fn needs_password(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("no saved password")
        || lower.contains("authorization failed")
        || lower.contains("authentication failed")
}

/// A checkout status line such as `U src/file.rs` or `C src/file.rs`.
fn is_status_line(line: &str) -> bool {
    let bytes = line.as_bytes();
    bytes.len() > 2
        && bytes[1] == b' '
        && matches!(bytes[0], b'U' | b'M' | b'C' | b'A' | b'R' | b'P')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_login_error_is_not_the_greeting() {
        let lines = vec![
            "Logging in to :pserver:ann@host:/repo".to_string(),
            "cvs [login aborted]: authorization failed".to_string(),
        ];
        assert_eq!(
            command_error(&lines, Language::En),
            "cvs [login aborted]: authorization failed"
        );
    }

    #[test]
    fn only_a_pserver_root_offers_credentials() {
        let mut app = crate::app::tests::app_with_rows(Vec::new());
        app.root = ":pserver:ann@host:/repo".into();
        assert!(app.root_is_pserver());
        app.root = ":ext:ann@host:/repo".into();
        assert!(!app.root_is_pserver());
        app.root.clear();
        assert!(!app.root_is_pserver());
    }

    #[test]
    fn a_missing_or_wrong_password_is_recognized() {
        assert!(needs_password(
            "cvs [update aborted]: no saved password for this root; run 'cvs login' first"
        ));
        assert!(needs_password("cvs [login aborted]: authorization failed"));
        assert!(needs_password(
            "cvs [update aborted]: authentication failed"
        ));
        assert!(!needs_password("cvs [update aborted]: cannot find module"));
    }

    #[test]
    fn a_foreground_command_is_kept_for_a_retry() {
        let dir = Path::new("C:\\work");
        let request = CommandRequest::new(Cmd::Update);
        let retry = retry_for(&request, dir, dir, ":pserver:ann@host:/repo".to_string())
            .expect("a foreground update can run again");
        assert_eq!(retry.dir, dir);
        assert_eq!(
            retry.request.root.as_deref(),
            Some(":pserver:ann@host:/repo")
        );
        assert_eq!(retry.request.cmd, Cmd::Update);
    }

    #[test]
    fn a_login_logout_or_checkout_is_not_kept_for_the_generic_retry() {
        let dir = Path::new("C:\\work");
        for cmd in [Cmd::Login, Cmd::Logout, Cmd::Checkout] {
            assert!(retry_for(
                &CommandRequest::new(cmd),
                dir,
                dir,
                ":pserver:ann@host:/repo".to_string()
            )
            .is_none());
        }
    }

    #[test]
    fn a_command_from_another_folder_is_not_kept_for_the_generic_retry() {
        let request = CommandRequest::new(Cmd::Update);
        assert!(retry_for(
            &request,
            Path::new("C:\\work"),
            Path::new("D:\\example"),
            ":pserver:ann@host:/repo".to_string()
        )
        .is_none());
    }

    #[test]
    fn a_checkout_progress_line_is_not_the_error() {
        let lines = vec![
            "cvs server: Updating error_module".to_string(),
            "cvs [checkout aborted]: cannot find module".to_string(),
        ];
        assert_eq!(
            command_error(&lines, Language::En),
            "cvs [checkout aborted]: cannot find module"
        );
    }

    #[test]
    fn a_failed_path_does_not_make_the_greeting_the_error() {
        let lines = vec![
            "Logging in to :pserver:ann@host:/failed-builds/repo".to_string(),
            "cvs [login aborted]: authorization failed".to_string(),
        ];
        assert_eq!(
            command_error(&lines, Language::En),
            "cvs [login aborted]: authorization failed"
        );
    }

    #[test]
    fn a_failed_module_name_does_not_make_progress_the_error() {
        let lines = vec![
            "cvs server: Updating failed_tests".to_string(),
            "cvs [checkout aborted]: cannot find module".to_string(),
        ];
        assert_eq!(
            command_error(&lines, Language::En),
            "cvs [checkout aborted]: cannot find module"
        );
    }

    #[test]
    fn a_file_line_is_not_the_error() {
        let lines = vec![
            "U failed_test.rs".to_string(),
            "cvs [checkout aborted]: cannot find module".to_string(),
        ];
        assert_eq!(
            command_error(&lines, Language::En),
            "cvs [checkout aborted]: cannot find module"
        );

        let lines = vec![
            "U failed_test.rs".to_string(),
            "cvs checkout: cannot find module".to_string(),
        ];
        assert_eq!(
            command_error(&lines, Language::En),
            "cvs checkout: cannot find module"
        );
    }

    #[test]
    fn a_root_named_aborted_does_not_hide_the_error() {
        let lines = vec![
            "Logging in to :pserver:ann@host:/aborted-builds/repo".to_string(),
            "cvs [login aborted]: authorization failed".to_string(),
        ];
        assert_eq!(
            command_error(&lines, Language::En),
            "cvs [login aborted]: authorization failed"
        );
    }

    #[test]
    fn an_aborted_file_name_is_not_the_error() {
        let lines = vec![
            "U aborted_test.rs".to_string(),
            "cvs [checkout aborted]: cannot find module".to_string(),
        ];
        assert_eq!(
            command_error(&lines, Language::En),
            "cvs [checkout aborted]: cannot find module"
        );
    }

    #[test]
    fn without_a_keyword_the_last_line_is_the_best_guess() {
        let lines = vec!["one".to_string(), "the last".to_string()];
        assert_eq!(command_error(&lines, Language::En), "the last");
    }
}
