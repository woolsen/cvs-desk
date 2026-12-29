//! The server-name listing that is merged into the working copy's file list.
//!
//! It is deliberately separate from [`crate::cvs::Runner`]: browsing must not take the one
//! command slot, print into the console, or make the window wait. A visit reads the open
//! folder's files with `cvs rlog -r -N -l -R`: `-l` keeps it from walking below the folder,
//! and `-R` keeps the reply to the RCS file name, so no contents and no history cross the
//! wire. The listing runs in this process through `engine::run`.
//!
//! `rlog -l` names files only; it never reports the child folders, so a folder this working
//! copy has not checked out would have no row at all. When the cached folder list is not
//! known, a quick `cvs -n update -d` preview in an empty probe folder of the open folder
//! asks the server for its direct child folders only. It never walks the repository subtree,
//! never writes the working copy, and carries no file headers. **Refresh server list**
//! runs it as well.
//!
//! Every folder is remembered in [`cvsdesk::server_cache`]. A scan that outlives the folder
//! it started in finishes in a background thread and still fills the cache.

use std::collections::HashSet;
use std::path::Path;
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cvsdesk::cvs_client::engine::{self, CancelToken, Request, Sink};
use cvsdesk::entries;
use cvsdesk::remote::{Found, Listing, Parser, Scan};
use cvsdesk::server_cache;
pub(super) use cvsdesk::server_cache::Cache;

use crate::app::i18n::{tr, trf, Language, Notice};
use crate::app::{App, RemoteState};

/// How many scans may keep running after the folder they were started in is left. Each one
/// only reads its own folder, but a quick walk through a tree can still leave several behind.
const MAX_DETACHED: usize = 4;
/// How long a partial listing is shown without asking the server again. Stop and a failed
/// read mean stop, not "try the same read on every visit"; Refresh asks again now.
const PARTIAL_SECONDS: u64 = 10 * 60;
/// How often the cache file is written while the window is open.
const SAVE_EVERY: Duration = Duration::from_secs(60);

/// One message from the worker.
pub(super) enum Msg {
    Line(String),
    Done(i32),
    Failed(String),
}

/// A running `cvs` request and the channel that carries its lines back. A files-only
/// read lists the open folder's files (`rlog -l`); a folder scan asks for its direct
/// subfolders with `cvs -n update -d` in a throwaway probe folder.
pub(super) struct Loader {
    pub(super) rx: Receiver<Msg>,
    /// The cache key of the folder this scan was started for.
    pub(super) key: String,
    pub(super) root: String,
    pub(super) repo: String,
    pub(super) seq: u64,
    /// True for the folder scan that asks the server for this folder's direct subfolders.
    pub(super) deep: bool,
    started: Instant,
    cancel: CancelToken,
}

impl Loader {
    pub(super) fn start(dir: &Path, root: &str, repo: &str, seq: u64, deep: bool) -> Loader {
        let (tx, rx) = channel();
        let cancel = CancelToken::default();
        let worker_cancel = cancel.clone();
        let dir = dir.to_path_buf();
        let command_repo = repo.to_string();
        log::debug!(
            target: "cvsdesk::remote",
            "phase=start seq={seq} deep={deep}"
        );

        std::thread::spawn(move || {
            let mut sink = RemoteSink { tx };
            // A folder scan runs in an empty probe folder so the server reports only the
            // open folder's direct subfolders, independent of the real working-copy tree.
            let probe = if deep {
                let session = match cvsdesk::temp::Session::new() {
                    Ok(session) => session,
                    Err(error) => {
                        let _ = sink.tx.send(Msg::Failed(error.to_string()));
                        return;
                    }
                };
                if let Err(error) =
                    cvsdesk::cvs_client::work::skeleton::write_probe(&dir, session.dir())
                {
                    let _ = sink.tx.send(Msg::Failed(error.to_string()));
                    return;
                }
                Some(session)
            } else {
                None
            };
            let cwd = probe
                .as_ref()
                .map_or_else(|| dir.clone(), |session| session.dir().to_path_buf());
            let request = Request {
                cwd,
                args: scan_args(&command_repo, deep),
                password: None,
            };
            let outcome = engine::run(request, &mut sink, &worker_cancel);
            drop(probe);
            match outcome {
                Ok(code) => {
                    let _ = sink.tx.send(Msg::Done(code));
                }
                Err(error) => {
                    let msg = if worker_cancel.is_cancelled() {
                        Msg::Done(-1)
                    } else {
                        Msg::Failed(error.to_string())
                    };
                    let _ = sink.tx.send(msg);
                }
            }
        });

        Loader {
            rx,
            key: server_cache::key(root, repo),
            root: root.to_string(),
            repo: repo.to_string(),
            seq,
            deep,
            started: Instant::now(),
            cancel,
        }
    }

    fn token(&self) -> CancelToken {
        self.cancel.clone()
    }

    fn cancel(&mut self) {
        self.cancel.cancel();
    }
}

impl Drop for Loader {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// A scan that was left running while the window moved to another folder.
pub(super) struct Detached {
    key: String,
    seq: u64,
    token: CancelToken,
    /// False when the user asked for a fresh read: the old result must not refill the
    /// cache after Refresh cleared it.
    accept: bool,
    /// True for the folder scan that asks the server for this folder's direct subfolders.
    deep: bool,
    /// How many names were on screen when the scan was left; shown again on return.
    found: usize,
}

/// What a detached scan sent back once its worker ended.
pub(super) struct Finished {
    pub(super) root: String,
    pub(super) repo: String,
    pub(super) seq: u64,
    pub(super) deep: bool,
    pub(super) scan: Scan,
    pub(super) outcome: Result<i32, String>,
    pub(super) error: Option<String>,
}

/// The listing's sink: every line goes to the window's channel.
struct RemoteSink {
    tx: Sender<Msg>,
}

impl RemoteSink {
    fn line(&self, text: String) {
        for line in text.lines() {
            let _ = self.tx.send(Msg::Line(line.to_string()));
        }
    }
}

impl Sink for RemoteSink {
    fn out(&mut self, line: String) {
        self.line(line);
    }

    fn err(&mut self, line: String) {
        self.line(line);
    }

    fn prompt(&mut self, text: String) {
        self.line(text);
    }
}

impl App {
    /// Show the repository names for this folder, from the cache when this window already
    /// read them, otherwise in the background. A finished listing older than an hour is
    /// shown at once and checked again; one a Stop cut short is left alone for ten minutes
    /// so Stop means stop; a listing older than a week is not used at all.
    pub(super) fn start_remote_listing(&mut self) {
        // A Refresh for the folder just left must not turn into a folder scan here.
        self.remote_folders_after = false;
        self.leave_remote_for_another_folder();
        if !self.remote_enabled || self.taking_shot() {
            return;
        }
        if !self.has_cvs || self.repository.trim().is_empty() {
            return;
        }
        let key = server_cache::key(&self.root, &self.repository);
        let now = server_cache::now();
        if self.remote.as_ref().is_some_and(|loader| loader.key == key) {
            // A command just re-read the folder and replaced the rows. Put the saved names
            // back while the scan that is already running finishes.
            if let Some(entry) = self.remote_cache.get(&key) {
                if entry.is_usable(now) {
                    self.apply_remote_partial(&entry.listing);
                    self.remote_found = self
                        .remote_found
                        .max(entry.listing.files.len() + entry.listing.dirs.len());
                    self.remote_state = RemoteState::Loading;
                }
            }
            return;
        }
        let checking = self
            .detached
            .iter()
            .any(|scan| scan.key == key && scan.accept);
        if let Some(entry) = self.remote_cache.get(&key) {
            if entry.is_usable(now) {
                if entry.complete {
                    self.apply_remote_listing(entry.listing.clone());
                } else {
                    self.apply_remote_partial(&entry.listing);
                }
                if entry.files_complete && entry.complete && entry.is_fresh(now) && !checking {
                    self.remote_state = RemoteState::Ready;
                    log::debug!(
                        target: "cvsdesk::remote",
                        "phase=cache result=hit age_s={} names={}",
                        entry.age(now),
                        entry.listing.files.len() + entry.listing.dirs.len()
                    );
                    return;
                }
                if entry.files_complete && entry.is_fresh(now) && !entry.complete && !checking {
                    // The files are fresh; only the direct subfolder names were never read.
                    // A quick dry-run update lists them without rereading the files.
                    self.remote_state = RemoteState::Loading;
                    log::debug!(
                        target: "cvsdesk::remote",
                        "phase=cache result=files-only-shown age_s={} names={}",
                        entry.age(now),
                        entry.listing.files.len() + entry.listing.dirs.len()
                    );
                    self.start_remote_scan(true);
                    return;
                }
                if !entry.files_complete
                    && !entry.complete
                    && entry.age(now) <= PARTIAL_SECONDS
                    && !checking
                {
                    // Stop left these names on purpose. Asking again on the next visit
                    // would undo the Stop and start the same read over and over. Refresh
                    // server list is the way to ask now.
                    self.remote_state = RemoteState::Stopped;
                    log::debug!(
                        target: "cvsdesk::remote",
                        "phase=cache result=partial-shown age_s={} names={}",
                        entry.age(now),
                        entry.listing.files.len() + entry.listing.dirs.len()
                    );
                    return;
                }
                self.remote_state = RemoteState::Loading;
                log::debug!(
                    target: "cvsdesk::remote",
                    "phase=cache result={} age_s={} checking={}",
                    if entry.complete {
                        "files-not-read"
                    } else {
                        "partial"
                    },
                    entry.age(now),
                    checking
                );
                if checking {
                    self.remote_found = self
                        .remote_found
                        .max(entry.listing.files.len() + entry.listing.dirs.len());
                    self.restore_detached_progress(&key);
                    return;
                }
                self.start_remote_scan(false);
                return;
            }
            self.remote_cache.remove(&key);
            log::debug!(
                target: "cvsdesk::remote",
                "phase=cache result=expired age_s={}",
                entry.age(now)
            );
        }
        if checking {
            self.remote_state = RemoteState::Loading;
            self.restore_detached_progress(&key);
            return;
        }
        self.start_remote_scan(false);
    }

    /// Put the count that was on screen when a scan was left back in the status label.
    fn restore_detached_progress(&mut self, key: &str) {
        if let Some(scan) = self
            .detached
            .iter()
            .find(|scan| scan.key == key && scan.accept)
        {
            self.remote_found = self.remote_found.max(scan.found);
        }
    }

    /// Store what the running scan has found so far. Refresh replaces this scan; the names
    /// already found stay in the cache so the folder can show them again.
    fn snapshot_current_scan(&mut self) {
        let Some(loader) = self.remote.as_ref() else {
            return;
        };
        let Some(parser) = self.remote_parser.as_ref() else {
            return;
        };
        let root = loader.root.clone();
        let repo = loader.repo.clone();
        let seq = loader.seq;
        let deep = loader.deep;
        let scan = parser.snapshot();
        self.remember_partial(&root, &repo, seq, &scan, !deep);
    }

    /// Read the repository names again even when a listing is cached. The rows on screen
    /// stay while the scan runs; what was found before is kept and merged with the new
    /// reply, so a stopped read can be continued instead of starting from nothing.
    pub(super) fn refresh_remote_listing(&mut self) {
        if !self.remote_enabled || self.taking_shot() {
            return;
        }
        if !self.has_cvs || self.repository.trim().is_empty() {
            return;
        }
        self.snapshot_current_scan();
        self.discard_remote_scans();
        // Only this folder's scan is replaced. A detached read of an ancestor or a child
        // keeps running; its result is merged with this refresh by sequence number.
        log::info!(target: "cvsdesk::remote", "phase=refresh cached_kept=1");
        // Read the files first so the revision columns refresh, then walk the subtree to
        // find folders that are new on the server.
        self.remote_folders_after = true;
        self.start_remote_scan(false);
    }

    /// A command that can change the names on the server has finished. The next read must
    /// not bring back a file that was just committed as removed.
    pub(super) fn forget_server_names(&mut self) {
        if self.repository.trim().is_empty() {
            return;
        }
        self.discard_remote_scans();
        // A background read of an ancestor or a child also holds this folder's old names;
        // it must not put them back after the command changed them. Reads of unrelated
        // folders keep running.
        let root = self.root.clone();
        let repo = self.repository.clone();
        self.cancel_detached_overlapping(&root, &repo);
        let removed = self.remote_cache.forget_subtree(&root, &repo);
        log::info!(
            target: "cvsdesk::remote",
            "phase=forget cached_removed={removed}"
        );
        if removed > 0 {
            self.save_server_cache_now();
        }
    }

    /// Cancel the background reads that cover this repository path, either the folder
    /// itself, a folder above it or a folder below it.
    fn cancel_detached_overlapping(&mut self, root: &str, repo: &str) {
        let keep: Vec<Detached> = self
            .detached
            .drain(..)
            .filter(|scan| {
                let (scan_root, scan_repo) = scan.key.split_once('\n').unwrap_or(("", ""));
                if scan_root == root.trim() && repository_overlaps(scan_repo, repo.trim()) {
                    scan.token.cancel();
                    false
                } else {
                    true
                }
            })
            .collect();
        self.detached = keep;
    }

    /// Drop the running scan for this folder, if any. A scan for another folder is left
    /// alone; it may still be filling that folder's cache.
    fn discard_remote_scans(&mut self) {
        let current = server_cache::key(&self.root, &self.repository);
        if self
            .remote
            .as_ref()
            .is_some_and(|loader| loader.key == current)
        {
            self.remote = None;
            self.remote_parser = None;
        }
        self.remote_lines.clear();
        self.remote_pending.clear();
        self.remote_found = 0;
        let keep: Vec<Detached> = self
            .detached
            .drain(..)
            .filter(|scan| {
                if scan.key == current {
                    scan.token.cancel();
                    false
                } else {
                    true
                }
            })
            .collect();
        self.detached = keep;
        self.remote_state = RemoteState::Off;
    }

    /// Move a scan for the folder just left into a background thread. The thread reads the
    /// rest of the reply, harvests every folder it names, and hands the scan back.
    fn detach_remote(&mut self) {
        let Some(loader) = self.remote.take() else {
            return;
        };
        if loader.deep {
            // A direct-folder scan is cheap; cancel it rather than leave it behind.
            self.remote_parser = None;
            self.remote_lines.clear();
            self.remote_pending.clear();
            self.remote_found = 0;
            self.remote_state = RemoteState::Off;
            return;
        }
        let Some(parser) = self.remote_parser.take() else {
            self.remote_lines.clear();
            self.remote_pending.clear();
            return;
        };
        let key = loader.key.clone();
        let seq = loader.seq;
        let deep = loader.deep;
        let found = self.remote_found;
        // Keep the names found so far even though the reply is not finished. Returning to
        // this folder then shows them while the detached scan continues.
        self.remember_partial(&loader.root, &loader.repo, seq, &parser.snapshot(), !deep);
        self.detached.push(Detached {
            key,
            seq,
            token: loader.token(),
            accept: true,
            deep,
            found,
        });
        let tx = self.remote_done_tx.clone();
        std::thread::spawn(move || {
            let mut parser: Parser = parser;
            let mut error: Option<String> = None;
            let outcome = loop {
                match loader.rx.recv() {
                    Ok(Msg::Line(line)) => {
                        if error.is_none() {
                            error = cvsdesk::remote::error_line(std::slice::from_ref(&line))
                                .map(str::to_string);
                        }
                        parser.push(&line);
                    }
                    Ok(Msg::Done(code)) => break Ok(code),
                    Ok(Msg::Failed(message)) => break Err(message),
                    Err(_) => break Err("the server listing stopped".into()),
                }
            };
            let elapsed = loader.started.elapsed().as_millis();
            let scan = parser.finish();
            log::info!(
                target: "cvsdesk::remote",
                "phase=detach-end seq={} elapsed_ms={} folders={}",
                loader.seq,
                elapsed,
                scan.folders.len()
            );
            let _ = tx.send(Finished {
                root: loader.root.clone(),
                repo: loader.repo.clone(),
                seq: loader.seq,
                deep: loader.deep,
                scan,
                outcome,
                error,
            });
        });
        log::info!(
            target: "cvsdesk::remote",
            "phase=detach seq={seq} running={}",
            self.detached.len()
        );
        self.remote_lines.clear();
        self.remote_pending.clear();
        self.remote_found = 0;
        self.remote_state = RemoteState::Off;
        self.cap_detached();
    }

    /// Keep at most [`MAX_DETACHED`] background reads. The oldest one is dropped first;
    /// the partial listing already in the cache stays either way.
    fn cap_detached(&mut self) {
        while self.detached.len() > MAX_DETACHED {
            // A files-only read is cheap to repeat; a subtree walk is not.
            let at = self
                .detached
                .iter()
                .position(|scan| !scan.deep)
                .unwrap_or(0);
            let old = self.detached.remove(at);
            old.token.cancel();
            log::debug!(target: "cvsdesk::remote", "phase=detach result=capped");
        }
    }

    fn leave_remote_for_another_folder(&mut self) {
        let Some(loader) = self.remote.as_ref() else {
            return;
        };
        let current = server_cache::key(&self.root, &self.repository);
        if loader.key != current {
            self.detach_remote();
        }
    }

    /// Stop showing the old folder's scan before its rows are replaced. A scan that was
    /// running keeps going in the background.
    pub(super) fn leave_remote(&mut self) {
        self.detach_remote();
        self.remote_state = RemoteState::Off;
        self.remote_lines.clear();
        self.remote_pending.clear();
        self.remote_found = 0;
    }

    fn start_remote_scan(&mut self, deep: bool) {
        // Dropping the old loader cancels a scan that is already running.
        self.remote = None;
        self.remote_seq = self.remote_seq.wrapping_add(1);
        self.remote_lines.clear();
        self.remote_pending.clear();
        self.remote_found = 0;
        self.remote_last_merge = Instant::now();
        self.remote_state = RemoteState::Loading;
        let root_path = entries::parse_cvsroot(&self.root).4;
        self.remote_parser = if deep {
            None
        } else {
            Some(Parser::new(&self.repository, &root_path))
        };
        self.remote = Some(Loader::start(
            &self.dir,
            &self.root,
            &self.repository,
            self.remote_seq,
            deep,
        ));
    }

    /// Stop reading the repository names on the user's request. The names found so far
    /// stay on screen; the status bar says the list is partial.
    pub(super) fn stop_remote_listing(&mut self) {
        if self.remote_state != RemoteState::Loading {
            return;
        }
        self.remote_state = RemoteState::Stopped;
        if let Some(parser) = self.remote_parser.take() {
            let scan = parser.finish();
            let root = self.root.clone();
            let repo = self.repository.clone();
            let seq = self.remote_seq;
            let deep = self.remote.as_ref().is_some_and(|loader| loader.deep);
            self.remember_partial(&root, &repo, seq, &scan, !deep);
            self.apply_remote_partial(&scan.listing);
            self.remote = None;
            self.remote_lines.clear();
            self.remote_pending.clear();
            let found = self.scope_counts().1;
            self.set_status(server_folders_stopped(found));
            log::info!(
                target: "cvsdesk::remote",
                "phase=end result=stopped found={found}"
            );
            return;
        }
        if self.remote.as_ref().is_some_and(|loader| loader.deep) {
            self.remote = None;
            self.remote_lines.clear();
            self.remote_pending.clear();
            self.remote_found = 0;
            let found = self.scope_counts().1;
            self.set_status(server_folders_stopped(found));
            log::info!(
                target: "cvsdesk::remote",
                "phase=end result=stopped folder_scan=true found={found}"
            );
            return;
        }
        let key = server_cache::key(&self.root, &self.repository);
        if let Some(scan) = self.detached.iter().find(|scan| scan.key == key) {
            scan.token.cancel();
            let found = self.scope_counts().1;
            self.set_status(server_folders_stopped(found));
            log::info!(
                target: "cvsdesk::remote",
                "phase=end result=stopped detached=true found={found}"
            );
            return;
        }
        self.set_status(Notice::tr(
            "Server folder list stopped",
            "服务器文件夹列表已停止",
        ));
    }

    /// Take whatever the worker has said so far. Names are merged in small batches while
    /// the scan runs; the complete listing is applied when it finishes.
    pub(super) fn poll_remote(&mut self) {
        self.poll_finished();
        let (lines, finished, current) = {
            let Some(loader) = self.remote.as_mut() else {
                return;
            };
            let mut lines = Vec::new();
            let mut finished: Option<Result<i32, String>> = None;
            loop {
                match loader.rx.try_recv() {
                    Ok(Msg::Line(line)) => lines.push(line),
                    Ok(Msg::Done(code)) => {
                        finished = Some(Ok(code));
                        break;
                    }
                    Ok(Msg::Failed(error)) => {
                        finished = Some(Err(error));
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        finished = Some(Err("the server listing stopped".into()));
                        break;
                    }
                }
            }
            let current = loader.seq == self.remote_seq
                && loader.repo == self.repository
                && loader.root == self.root;
            (lines, finished, current)
        };
        if !current {
            if finished.is_some() {
                log::debug!(target: "cvsdesk::remote", "phase=end result=stale");
            }
            return;
        }
        self.absorb_remote_lines(lines);
        let Some(finished) = finished else {
            self.merge_remote_batch_if_due();
            return;
        };

        let loader = self.remote.take().expect("the loader was just borrowed");
        let deep = loader.deep;
        let elapsed = loader.started.elapsed().as_millis();
        let line_count = self.remote_lines.len();
        let root_path = entries::parse_cvsroot(&loader.root).4;
        let scan = if deep {
            // A folder scan asks the server only for the open folder's direct subfolders.
            // Its reply carries the update header/file lines too, so only the directory
            // notices are kept.
            Scan {
                listing: Listing {
                    dirs: cvsdesk::remote::parse_update_dirs(&self.remote_lines),
                    ..Default::default()
                },
                folders: Vec::new(),
            }
        } else {
            self.remote_parser
                .take()
                .map(|parser| parser.finish())
                .unwrap_or_else(|| {
                    cvsdesk::remote::parse(&self.remote_lines, &loader.repo, &root_path)
                })
        };
        let error = cvsdesk::remote::error_line(&self.remote_lines).map(str::to_string);
        let missing = error.as_deref().is_some_and(is_missing_module);
        let ok = match &finished {
            Ok(code) => scan_ok(deep, *code, error.as_deref()),
            Err(_) => false,
        };
        let refresh_folders = std::mem::take(&mut self.remote_folders_after);
        let mut files_entry = None;
        if ok {
            files_entry = if deep {
                self.remember_dirs(&loader.root, &loader.repo, loader.seq, &scan)
            } else {
                self.remember_files(&loader.root, &loader.repo, loader.seq, &scan)
            };
        } else if !missing {
            self.remember_partial(&loader.root, &loader.repo, loader.seq, &scan, !deep);
        } else {
            self.remote_cache.forget_subtree(&loader.root, &loader.repo);
        }

        match &finished {
            Ok(code) if scan_ok(deep, *code, error.as_deref()) => {
                log::info!(
                    target: "cvsdesk::remote",
                    "phase=end code={code} deep={deep} found={} lines={} elapsed_ms={}",
                    self.remote_found,
                    line_count,
                    elapsed
                );
                let start_folders = !deep
                    && (refresh_folders
                        || files_entry.as_ref().is_some_and(|entry| !entry.complete));
                self.apply_files_only(&scan, files_entry);
                if start_folders {
                    // The visited folder showed files but its child folder names were
                    // never read. Walk the subtree once, in the background.
                    self.start_remote_scan(true);
                }
            }
            Ok(0) if missing => {
                let error = error.unwrap_or_default();
                log::warn!(
                    target: "cvsdesk::remote",
                    "phase=end code=0 result=cvs-error-missing lines={} elapsed_ms={}",
                    line_count,
                    elapsed
                );
                self.remote_pending.clear();
                self.remote_lines.clear();
                self.apply_remote_listing(Listing::default());
                self.remote_state = RemoteState::Failed;
                self.set_status(server_list_unavailable(Some(error)));
            }
            Ok(0) => {
                let error = error.unwrap_or_default();
                log::warn!(
                    target: "cvsdesk::remote",
                    "phase=end code=0 result=cvs-error lines={} elapsed_ms={}",
                    line_count,
                    elapsed
                );
                self.flush_remote_pending();
                self.apply_remote_partial(&scan.listing);
                self.remote_state = RemoteState::Failed;
                self.set_status(server_list_unavailable(Some(error)));
            }
            Ok(code) => {
                log::warn!(
                    target: "cvsdesk::remote",
                    "phase=end code={} result=error lines={} elapsed_ms={}",
                    code,
                    line_count,
                    elapsed
                );
                self.flush_remote_pending();
                self.apply_remote_partial(&scan.listing);
                self.remote_state = RemoteState::Failed;
                self.set_status(server_list_unavailable_code(*code));
            }
            Err(error) => {
                log::warn!(
                    target: "cvsdesk::remote",
                    "phase=end result=engine-error lines={} elapsed_ms={}",
                    line_count,
                    elapsed
                );
                self.flush_remote_pending();
                self.apply_remote_partial(&scan.listing);
                self.remote_state = RemoteState::Failed;
                self.set_status(server_list_unavailable(Some(error.to_string())));
            }
        }
        self.remote_lines.clear();
    }

    fn poll_finished(&mut self) {
        loop {
            let finished = match self.remote_done_rx.try_recv() {
                Ok(finished) => finished,
                Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => break,
            };
            self.handle_finished(finished);
        }
    }

    /// A background scan ended. Cache what it found, and put it on screen when the reader
    /// is still in (or has come back to) the folder it was started for.
    pub(super) fn handle_finished(&mut self, finished: Finished) {
        let key = server_cache::key(&finished.root, &finished.repo);
        let Some(at) = self
            .detached
            .iter()
            .position(|scan| scan.key == key && scan.seq == finished.seq)
        else {
            log::debug!(
                target: "cvsdesk::remote",
                "phase=detach-end result=dropped seq={}",
                finished.seq
            );
            return;
        };
        let detached = self.detached.remove(at);
        if !detached.accept {
            return;
        }
        if let Some(entry) = self.remote_cache.peek(&key) {
            if entry.seq > finished.seq {
                log::debug!(
                    target: "cvsdesk::remote",
                    "phase=detach-end result=older seq={}",
                    finished.seq
                );
                return;
            }
        }
        let missing = finished.error.as_deref().is_some_and(is_missing_module);
        let ok = matches!(
            &finished.outcome,
            Ok(code) if scan_ok(finished.deep, *code, finished.error.as_deref())
        );
        let current = finished.root == self.root && finished.repo == self.repository;
        if ok {
            let stored = if finished.deep {
                self.remember_dirs(&finished.root, &finished.repo, finished.seq, &finished.scan)
            } else {
                self.remember_files(&finished.root, &finished.repo, finished.seq, &finished.scan)
            };
            if current && self.remote.is_none() {
                let complete = stored.as_ref().is_some_and(|entry| entry.complete);
                self.apply_files_only(&finished.scan, stored);
                if !finished.deep && !complete && self.remote_state != RemoteState::Stopped {
                    self.start_remote_scan(true);
                }
            }
        } else if missing {
            self.remote_cache
                .forget_subtree(&finished.root, &finished.repo);
            if current && self.remote.is_none() {
                self.apply_remote_listing(Listing::default());
                self.remote_state = RemoteState::Failed;
                self.set_status(server_list_unavailable(finished.error));
            }
        } else {
            self.remember_partial(
                &finished.root,
                &finished.repo,
                finished.seq,
                &finished.scan,
                !finished.deep,
            );
            if current && self.remote.is_none() {
                let stopped = self.remote_state == RemoteState::Stopped;
                self.apply_remote_partial(&finished.scan.listing);
                if !stopped {
                    self.remote_state = RemoteState::Failed;
                    self.set_status(server_list_unavailable(finished.error));
                } else {
                    let found = self.scope_counts().1;
                    self.set_status(server_folders_stopped(found));
                }
            }
        }
        log::info!(
            target: "cvsdesk::remote",
            "phase=detach-end seq={} ok={} current={} folders={}",
            finished.seq,
            ok,
            current,
            finished.scan.folders.len()
        );
    }

    fn absorb_remote_lines(&mut self, lines: Vec<String>) {
        for line in lines {
            if let Some(parser) = self.remote_parser.as_mut() {
                if let Some(found) = parser.push(&line) {
                    self.remote_pending.push(found);
                    self.remote_found += 1;
                }
            }
            self.remote_lines.push(line);
        }
    }

    fn merge_remote_batch_if_due(&mut self) {
        if self.remote_pending.is_empty() || self.list_interacting {
            return;
        }
        if self.remote_last_merge.elapsed() < Duration::from_millis(750)
            && self.remote_pending.len() < 300
        {
            return;
        }
        self.flush_remote_pending();
    }

    fn flush_remote_pending(&mut self) {
        if self.remote_pending.is_empty() {
            return;
        }
        let count = self.remote_pending.len().min(2000);
        let batch: Vec<Found> = self.remote_pending.drain(..count).collect();
        self.apply_remote_names(&batch);
        self.remote_last_merge = Instant::now();
    }

    /// Add names that arrived while the scan is running. The row at the top of the view
    /// keeps its place through the next order rebuild.
    pub(super) fn apply_remote_names(&mut self, names: &[Found]) {
        if names.is_empty() {
            return;
        }
        if cvsdesk::remote::add_new_rows(&mut self.rows, names) > 0 {
            self.pending_scroll = self.list_anchor.clone();
            self.order_dirty = true;
        }
    }

    /// Apply the complete listing: add what is missing, drop names the repository no
    /// longer has, and keep the selection on the same names.
    pub(super) fn apply_remote_listing(&mut self, listing: Listing) {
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
        if self.list_anchor.is_some() {
            self.pending_scroll = self.list_anchor.clone();
        }

        let local = std::mem::take(&mut self.rows);
        self.rows = cvsdesk::remote::merge_rows(local, &listing);
        self.remote_state = RemoteState::Ready;
        self.selected = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| selected.contains(&row.name))
            .map(|(index, _)| index)
            .collect();
        self.anchor = anchor.and_then(|name| self.rows.iter().position(|row| row.name == name));
        self.order_dirty = true;
        self.counts = self.count_states();
        let files = self.rows.iter().filter(|row| !row.is_dir).count();
        self.set_status(file_count_notice(files));
        self.remote_found = listing.files.len() + listing.dirs.len();
        self.remote_pending.clear();
        self.remote_parser = None;
        self.remote_lines.clear();
    }

    /// Add the names of a partial listing without dropping anything. Only a complete
    /// listing may remove a row.
    pub(super) fn apply_remote_partial(&mut self, listing: &Listing) {
        let details = listing.detail_map();
        let found: Vec<Found> = listing
            .files
            .iter()
            .map(|name| {
                let detail = details.get(&name.to_lowercase()).copied();
                Found {
                    name: name.clone(),
                    is_dir: false,
                    revision: detail.map(|d| d.revision.clone()).unwrap_or_default(),
                    timestamp: detail.map(|d| d.timestamp.clone()).unwrap_or_default(),
                    options: detail.map(|d| d.options.clone()).unwrap_or_default(),
                }
            })
            .chain(listing.dirs.iter().map(|name| Found {
                name: name.clone(),
                is_dir: true,
                ..Default::default()
            }))
            .collect();
        self.apply_remote_names(&found);
    }

    /// Show a finished read. Its file list is the folder's whole file list, so names the
    /// server no longer has drop off; a folder scan supplies the folder's direct child
    /// folders, and the working copy supplies the rest.
    fn apply_files_only(&mut self, scan: &Scan, stored: Option<Arc<server_cache::Entry>>) {
        if let Some(entry) = stored.or_else(|| {
            self.remote_cache
                .peek(&server_cache::key(&self.root, &self.repository))
        }) {
            self.apply_remote_listing(entry.listing.clone());
            return;
        }
        self.apply_remote_listing(scan.listing.clone());
    }

    /// Keep the files of a read that stayed in the folder. The folders already known stay,
    /// so a later read cannot erase them.
    fn remember_files(
        &mut self,
        root: &str,
        repo: &str,
        seq: u64,
        scan: &Scan,
    ) -> Option<Arc<server_cache::Entry>> {
        let key = server_cache::key(root, repo);
        self.remote_cache.touch_ancestors(root, repo);
        let entry =
            self.remote_cache
                .put_files(key, scan.listing.clone(), server_cache::now(), seq)?;
        log::info!(
            target: "cvsdesk::remote",
            "phase=cache result=files files={} folders={} complete={}",
            entry.listing.files.len(),
            entry.listing.dirs.len(),
            entry.complete
        );
        Some(entry)
    }

    /// Store the direct folders a finished folder scan found, or the folders a legacy
    /// subtree scan found below the requested folder. The files and details a files-only
    /// read already put in the cache stay.
    fn remember_dirs(
        &mut self,
        root: &str,
        repo: &str,
        seq: u64,
        scan: &Scan,
    ) -> Option<Arc<server_cache::Entry>> {
        let now = server_cache::now();
        let current = server_cache::key(root, repo);
        self.remote_cache.touch_ancestors(root, repo);
        let stored = self.remote_cache.put_dirs(
            current.clone(),
            scan.listing.dirs.clone(),
            now,
            seq,
            Some(&current),
        )?;
        let mut keep: HashSet<String> = HashSet::from([repo.to_string()]);
        for (relative, listing) in &scan.folders {
            let folder = join_repository(repo, relative);
            keep.insert(folder.clone());
            self.remote_cache.put_dirs(
                server_cache::key(root, &folder),
                listing.dirs.clone(),
                now,
                seq,
                Some(&current),
            );
        }
        // A folder scan knows only this folder's direct children, so it must not prune the
        // cached entries of its descendants. A reply that names descendants can prune
        // stale ones as before.
        let pruned = if scan.folders.is_empty() {
            0
        } else {
            self.remote_cache.retain_descendants(root, repo, &keep, seq)
        };
        log::info!(
            target: "cvsdesk::remote",
            "phase=cache result=folders folders={} pruned={pruned}",
            scan.folders.len() + 1
        );
        Some(stored)
    }

    /// Store the names a stopped scan found so far. A partial listing only grows. A
    /// stopped files-only read keeps the files it already found; a stopped folder walk
    /// keeps the folder list and never touches the files.
    fn remember_partial(
        &mut self,
        root: &str,
        repo: &str,
        seq: u64,
        scan: &Scan,
        files_only: bool,
    ) {
        let now = server_cache::now();
        let current = server_cache::key(root, repo);
        self.remote_cache.touch_ancestors(root, repo);
        if files_only {
            self.remote_cache.put_partial(
                current.clone(),
                scan.listing.clone(),
                now,
                seq,
                Some(&current),
                true,
            );
        } else {
            self.remote_cache.put_dirs_partial(
                current.clone(),
                scan.listing.dirs.clone(),
                now,
                seq,
                Some(&current),
            );
        }
        for (relative, listing) in &scan.folders {
            let folder = server_cache::key(root, &join_repository(repo, relative));
            if files_only {
                self.remote_cache.put_partial(
                    folder,
                    listing.clone(),
                    now,
                    seq,
                    Some(&current),
                    true,
                );
            } else {
                self.remote_cache.put_dirs_partial(
                    folder,
                    listing.dirs.clone(),
                    now,
                    seq,
                    Some(&current),
                );
            }
        }
        log::info!(
            target: "cvsdesk::remote",
            "phase=cache result=partial folders={}",
            scan.folders.len() + 1
        );
    }

    /// What the server-name tooltip says about the cache.
    pub(super) fn remote_cache_note(&self, lang: Language) -> String {
        let key = server_cache::key(&self.root, &self.repository);
        let Some(entry) = self.remote_cache.peek(&key) else {
            return String::new();
        };
        let now = server_cache::now();
        let age = format_age(entry.age(now), lang);
        let checking = self.remote.as_ref().is_some_and(|loader| loader.key == key)
            || self
                .detached
                .iter()
                .any(|scan| scan.key == key && scan.accept);
        if entry.files_complete {
            if entry.is_fresh(now) && !checking {
                trf!(
                    lang,
                    "Saved names read {age}. Refresh server list to read them again.",
                    "已读取缓存的名称（{age}）。刷新服务器列表可重新读取。",
                    age = age
                )
            } else {
                trf!(
                    lang,
                    "Saved names read {age}; checking the server now.",
                    "已读取缓存的名称（{age}）；正在检查服务器。",
                    age = age
                )
            }
        } else if entry.age(now) <= PARTIAL_SECONDS && !checking {
            trf!(
                lang,
                "Partial saved names read {age}. Refresh server list to read the rest.",
                "已读取部分缓存的名称（{age}）。刷新服务器列表可读取其余内容。",
                age = age
            )
        } else {
            trf!(
                lang,
                "Partial saved names read {age}; checking the server now.",
                "已读取部分缓存的名称（{age}）；正在检查服务器。",
                age = age
            )
        }
    }

    /// Write the cache at most once a minute while the window is open. Called from the
    /// frame logic; a clean close writes it again.
    pub(super) fn save_server_cache_if_due(&mut self) {
        if !self.remote_cache.is_dirty() || self.cache_saved.elapsed() < SAVE_EVERY {
            return;
        }
        self.save_server_cache_now();
    }

    /// Write the cache now. A removal that follows a commit or Refresh is written at once,
    /// so a crash cannot leave the removed name on disk for the next run.
    pub(super) fn save_server_cache_now(&mut self) {
        // The window tests build a folder that does not exist; they must not rewrite the
        // user's real cache file.
        if cfg!(test) {
            return;
        }
        self.cache_saved = Instant::now();
        self.remote_cache.prune_expired(server_cache::now());
        if let Err(error) = self.remote_cache.save(&server_cache::cache_file()) {
            log::warn!(
                target: "cvsdesk::server-cache",
                "phase=save result=error {}",
                cvsdesk::diag::io_error(&error)
            );
        }
    }
}

/// The arguments that read repository names. A visit adds `-l`, which stays on the open
/// folder, `-r -N`, which asks for each file's head without its history, and `-R`, which
/// keeps the reply to the RCS file names. A folder scan runs `cvs -n update -d`: `-n` is
/// the reference's global preview switch before the command, and the scan runs in an empty
/// probe folder so it asks only for the direct subfolders of the open folder instead of
/// walking the whole repository tree.
fn scan_args(repo: &str, deep: bool) -> Vec<String> {
    if deep {
        return vec![
            "-z9".to_string(),
            "-q".to_string(),
            "-n".to_string(),
            "update".to_string(),
            "-d".to_string(),
        ];
    }
    vec![
        "-z9".to_string(),
        "rlog".to_string(),
        "-r".to_string(),
        "-N".to_string(),
        "-l".to_string(),
        "-R".to_string(),
        repo.to_string(),
    ]
}

/// True when a remote scan's exit code is a successful result. The bundled client's preview
/// update reports what would change by exiting 1, so a folder scan accepts 0 or 1; an `rlog`
/// read accepts only 0. Any error line makes either result a failure.
fn scan_ok(deep: bool, code: i32, error: Option<&str>) -> bool {
    error.is_none() && (code == 0 || (deep && code == 1))
}

/// True when two repository paths are the same or one is inside the other.
fn repository_overlaps(a: &str, b: &str) -> bool {
    a == b || a.starts_with(&format!("{b}/")) || b.starts_with(&format!("{a}/"))
}

fn join_repository(repo: &str, relative: &str) -> String {
    match (repo.trim_end_matches('/'), relative) {
        ("", relative) => relative.to_string(),
        (repo, "") => repo.to_string(),
        (repo, relative) => format!("{}/{}", repo, relative),
    }
}

fn is_missing_module(error: &str) -> bool {
    error.contains("cannot find module")
}

/// "just now", "3 minutes ago", "2 hours ago", "4 days ago".
fn format_age(seconds: u64, lang: Language) -> String {
    if seconds < 60 {
        tr(lang, "just now", "刚刚").to_string()
    } else if seconds < 60 * 60 {
        age_unit(seconds / 60, lang, "minute", "minutes", "分钟")
    } else if seconds < 24 * 60 * 60 {
        age_unit(seconds / 3600, lang, "hour", "hours", "小时")
    } else {
        age_unit(seconds / 86_400, lang, "day", "days", "天")
    }
}

fn age_unit(
    value: u64,
    lang: Language,
    one: &'static str,
    many: &'static str,
    zh: &'static str,
) -> String {
    match lang {
        Language::En if value == 1 => format!("1 {one} ago"),
        Language::En => format!("{value} {many} ago"),
        Language::ZhHans => format!("{value} {zh} 前"),
    }
}

fn server_folders_stopped(found: usize) -> Notice {
    Notice::new(move |lang| {
        trf!(
            lang,
            "Server folder list stopped — {found} found",
            "服务器文件夹列表已停止——已找到 {found} 项",
            found = found
        )
    })
}

fn server_list_unavailable(error: Option<String>) -> Notice {
    Notice::new(move |lang| match &error {
        Some(error) if error != "the server listing stopped" => trf!(
            lang,
            "Server list unavailable: {error}",
            "服务器列表不可用：{error}",
            error = error
        ),
        _ => tr(
            lang,
            "Server list unavailable: the server listing stopped",
            "服务器列表不可用：服务器列表读取已停止",
        )
        .to_string(),
    })
}

fn server_list_unavailable_code(code: i32) -> Notice {
    Notice::new(move |lang| {
        trf!(
            lang,
            "Server list unavailable (cvs returned {code})",
            "服务器列表不可用（cvs 返回 {code}）",
            code = code
        )
    })
}

fn file_count_notice(files: usize) -> Notice {
    Notice::new(move |lang| match lang {
        Language::En if files == 1 => trf!(lang, "1 file in this folder", "此文件夹中有 1 个文件"),
        _ => trf!(
            lang,
            "{count} files in this folder",
            "此文件夹中有 {count} 个文件",
            count = files
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::time::{Duration, Instant};

    use cvsdesk::entries::{Origin, State};
    use cvsdesk::remote::{FileDetail, Found, Listing};

    use crate::app::tests::{app_with_rows, row};

    fn cache(cache: &mut Cache, root: &str, repository: &str, entry: Listing, complete: bool) {
        let key = server_cache::key(root, repository);
        let now = server_cache::now();
        let entry = Listing {
            detailed: true,
            ..entry
        };
        if complete {
            cache.put_complete(key, entry, now, 1, None);
        } else {
            cache.put_partial(key, entry, now, 1, None, false);
        }
    }

    #[test]
    fn server_names_arrive_without_waiting_for_the_whole_listing() {
        let mut app = app_with_rows(vec![row("local.txt", false)]);

        app.apply_remote_names(&[
            Found {
                name: "server.txt".to_string(),
                is_dir: false,
                ..Default::default()
            },
            Found {
                name: "LOCAL.txt".to_string(),
                is_dir: false,
                ..Default::default()
            },
            Found {
                name: "more".to_string(),
                is_dir: true,
                ..Default::default()
            },
        ]);

        assert_eq!(app.rows.len(), 3);
        assert_eq!(app.rows[1].name, "server.txt");
        assert_eq!(app.rows[1].state, State::Remote);
        assert_eq!(app.rows[1].origin, Origin::Remote);
        assert!(app.rows[2].is_dir);
        assert!(app.order_dirty);
    }

    #[test]
    fn a_batch_keeps_the_row_at_the_top_of_the_view() {
        let mut app = app_with_rows(vec![row("a.txt", false), row("z.txt", false)]);
        app.list_anchor = Some(("z.txt".to_string(), 2.5));

        app.apply_remote_names(&[Found {
            name: "b.txt".to_string(),
            is_dir: false,
            ..Default::default()
        }]);

        assert_eq!(
            app.pending_scroll,
            Some(("z.txt".to_string(), 2.5)),
            "the next frame must restore the same top row"
        );
    }

    #[test]
    fn a_finished_listing_keeps_a_selected_server_row_by_name() {
        let mut app = app_with_rows(vec![row("local.txt", false)]);
        app.apply_remote_names(&[
            Found {
                name: "old.txt".to_string(),
                is_dir: false,
                ..Default::default()
            },
            Found {
                name: "keep.txt".to_string(),
                is_dir: false,
                ..Default::default()
            },
        ]);
        let keep = app
            .rows
            .iter()
            .position(|row| row.name == "keep.txt")
            .expect("the incremental batch added keep.txt");
        app.selected = HashSet::from([keep]);

        app.apply_remote_listing(Listing {
            files: vec!["keep.txt".to_string(), "new.txt".to_string()],
            dirs: Vec::new(),
            ..Default::default()
        });

        assert!(!app.rows.iter().any(|row| row.name == "old.txt"));
        assert!(app.rows.iter().any(|row| row.name == "new.txt"));
        assert_eq!(app.selected_names(), vec!["keep.txt".to_string()]);
    }

    #[test]
    fn stopping_a_listing_keeps_the_names_found_so_far() {
        let mut app = app_with_rows(vec![row("local.txt", false)]);
        app.remote_state = RemoteState::Loading;
        app.remote_found = 1;
        app.apply_remote_names(&[Found {
            name: "keep.txt".to_string(),
            is_dir: false,
            ..Default::default()
        }]);

        app.stop_remote_listing();

        assert_eq!(app.remote_state, RemoteState::Stopped);
        assert!(app.rows.iter().any(|row| row.name == "keep.txt"));
        assert!(
            app.status_text().contains("stopped"),
            "the status bar must say the list is partial: {}",
            app.status_text()
        );
    }

    #[test]
    fn a_cached_listing_appears_without_starting_a_scan() {
        let mut app = app_with_rows(vec![row("local.txt", false)]);
        app.root = ":pserver:ann@host:/repo".to_string();
        app.repository = "sampleproj/docs".to_string();
        app.remote_enabled = true;
        cache(
            &mut app.remote_cache,
            &app.root,
            &app.repository,
            Listing {
                files: vec!["cached.txt".to_string()],
                dirs: vec!["more".to_string()],
                ..Default::default()
            },
            true,
        );

        app.start_remote_listing();

        assert!(app.remote.is_none(), "a cached folder must not scan again");
        assert_eq!(app.remote_state, RemoteState::Ready);
        assert!(app.rows.iter().any(|row| row.name == "cached.txt"));
        assert!(app.rows.iter().any(|row| row.name == "more"));
    }

    #[test]
    fn a_listing_fills_the_revision_columns_on_server_rows() {
        let mut app = app_with_rows(vec![row("local.txt", false)]);

        app.apply_remote_listing(Listing {
            files: vec!["server.txt".to_string()],
            details: vec![FileDetail {
                name: "server.txt".to_string(),
                revision: "1.2".to_string(),
                timestamp: "2026-11-22 10:04:11".to_string(),
                options: "-kb".to_string(),
            }],
            detailed: true,
            ..Default::default()
        });

        let row = app
            .rows
            .iter()
            .find(|row| row.name == "server.txt")
            .expect("the server row was added");
        assert_eq!(row.revision, "1.2");
        assert_eq!(row.options, "-kb");
        assert_eq!(row.timestamp, "2026-11-22 10:04:11");
        assert!(row.binary);
        assert_eq!(row.state, State::Remote);
    }

    #[test]
    fn a_finished_names_read_is_shown_without_checking_again() {
        let mut app = app_with_rows(vec![row("local.txt", false)]);
        app.root = ":pserver:ann@host:/repo".to_string();
        app.repository = "sampleproj/docs".to_string();
        app.remote_enabled = true;
        let key = server_cache::key(&app.root, &app.repository);
        app.remote_cache.put_complete(
            key,
            Listing {
                files: vec!["cached.txt".to_string()],
                dirs: vec!["cached-folder".to_string()],
                ..Default::default()
            },
            server_cache::now(),
            1,
            None,
        );

        app.start_remote_listing();

        assert!(
            app.remote.is_none(),
            "a fresh read of files and folders is shown without asking again"
        );
        assert_eq!(app.remote_state, RemoteState::Ready);
        assert!(app.rows.iter().any(|row| row.name == "cached.txt"));
        assert!(app.rows.iter().any(|row| row.name == "cached-folder"));
    }

    #[test]
    fn fresh_files_without_a_folder_list_still_read_the_folders() {
        let mut app = app_with_rows(vec![row("local.txt", false)]);
        app.root = ":pserver:ann@host:/repo".to_string();
        app.repository = "sampleproj/docs".to_string();
        app.remote_enabled = true;
        app.remote_cache
            .put_files(
                server_cache::key(&app.root, &app.repository),
                Listing {
                    files: vec!["cached.txt".to_string()],
                    dirs: Vec::new(),
                    ..Default::default()
                },
                server_cache::now(),
                1,
            )
            .expect("the names were stored");

        app.start_remote_listing();

        assert_eq!(app.remote_state, RemoteState::Loading);
        assert!(
            app.remote.as_ref().is_some_and(|loader| loader.deep),
            "a folder whose folders were never read must start a folder scan"
        );
        assert!(app.rows.iter().any(|row| row.name == "cached.txt"));
    }

    #[test]
    fn a_known_folder_list_without_files_still_reads_the_files() {
        let mut app = app_with_rows(vec![row("local.txt", false)]);
        app.root = ":pserver:ann@host:/repo".to_string();
        app.repository = "sampleproj/docs".to_string();
        app.remote_enabled = true;
        app.remote_cache
            .put_dirs(
                server_cache::key(&app.root, &app.repository),
                vec!["server-folder".to_string()],
                server_cache::now(),
                1,
                None,
            )
            .expect("the folders were stored");

        app.start_remote_listing();

        assert_eq!(app.remote_state, RemoteState::Loading);
        assert!(
            app.remote.as_ref().is_some_and(|loader| !loader.deep),
            "a folder whose files were never read must read them, not treat the list as stopped"
        );
        assert!(app.rows.iter().any(|row| row.name == "server-folder"));
    }

    #[test]
    fn a_stale_cached_listing_is_shown_before_the_check() {
        let mut app = app_with_rows(vec![row("local.txt", false)]);
        app.root = ":pserver:ann@host:/repo".to_string();
        app.repository = "sampleproj/docs".to_string();
        app.remote_enabled = true;
        let key = server_cache::key(&app.root, &app.repository);
        let now = server_cache::now();
        app.remote_cache.put_complete(
            key,
            Listing {
                files: vec!["old.txt".to_string()],
                dirs: Vec::new(),
                ..Default::default()
            },
            now - server_cache::FRESH_SECONDS - 1,
            1,
            None,
        );

        app.start_remote_listing();

        assert!(app.rows.iter().any(|row| row.name == "old.txt"));
        assert_eq!(app.remote_state, RemoteState::Loading);
        assert!(app.remote.is_some(), "a stale listing is checked again");
    }

    #[test]
    fn an_old_partial_listing_is_checked_again() {
        let mut app = app_with_rows(vec![row("local.txt", false)]);
        app.root = ":pserver:ann@host:/repo".to_string();
        app.repository = "sampleproj/docs".to_string();
        app.remote_enabled = true;
        let key = server_cache::key(&app.root, &app.repository);
        app.remote_cache.put_partial(
            key,
            Listing {
                files: vec!["stopped.txt".to_string()],
                dirs: Vec::new(),
                ..Default::default()
            },
            server_cache::now() - PARTIAL_SECONDS - 1,
            1,
            None,
            false,
        );

        app.start_remote_listing();

        assert!(
            app.remote.is_some(),
            "a partial listing older than the grace period is read again"
        );
        assert_eq!(app.remote_state, RemoteState::Loading);
    }

    #[test]
    fn a_fresh_partial_listing_is_shown_without_reading_again() {
        let mut app = app_with_rows(vec![row("local.txt", false)]);
        app.root = ":pserver:ann@host:/repo".to_string();
        app.repository = "sampleproj/docs".to_string();
        app.remote_enabled = true;
        cache(
            &mut app.remote_cache,
            &app.root,
            &app.repository,
            Listing {
                files: vec!["stopped.txt".to_string()],
                dirs: Vec::new(),
                ..Default::default()
            },
            false,
        );

        app.start_remote_listing();

        assert!(
            app.remote.is_none(),
            "Stop must not be undone by the next visit"
        );
        assert_eq!(app.remote_state, RemoteState::Stopped);
        assert!(app.rows.iter().any(|row| row.name == "stopped.txt"));
    }

    #[test]
    fn a_visit_reads_only_the_open_folder() {
        assert_eq!(
            scan_args("sampleproj/docs", false),
            vec![
                "-z9".to_string(),
                "rlog".to_string(),
                "-r".to_string(),
                "-N".to_string(),
                "-l".to_string(),
                "-R".to_string(),
                "sampleproj/docs".to_string()
            ],
            "a visit must stay on the open folder's files"
        );
    }

    #[test]
    fn a_folder_scan_asks_only_for_this_folders_subdirectories() {
        assert_eq!(
            scan_args("sampleproj/docs", true),
            vec![
                "-z9".to_string(),
                "-q".to_string(),
                "-n".to_string(),
                "update".to_string(),
                "-d".to_string()
            ],
            "the folder scan uses the reference's global -n before update -d"
        );
    }

    #[test]
    fn a_partial_listing_adds_names_and_never_removes_one() {
        let mut app = app_with_rows(vec![row("local.txt", false)]);
        app.apply_remote_names(&[Found {
            name: "kept.txt".to_string(),
            is_dir: false,
            ..Default::default()
        }]);
        app.root = ":pserver:ann@host:/repo".to_string();
        app.repository = "sampleproj/docs".to_string();
        app.remote_enabled = true;
        cache(
            &mut app.remote_cache,
            &app.root,
            &app.repository,
            Listing {
                files: vec!["new.txt".to_string()],
                dirs: Vec::new(),
                ..Default::default()
            },
            false,
        );

        app.start_remote_listing();

        assert!(app.rows.iter().any(|row| row.name == "kept.txt"));
        assert!(app.rows.iter().any(|row| row.name == "new.txt"));
    }

    #[test]
    fn a_listing_older_than_a_week_is_not_used() {
        let mut app = app_with_rows(vec![row("local.txt", false)]);
        app.root = ":pserver:ann@host:/repo".to_string();
        app.repository = "sampleproj/docs".to_string();
        app.remote_enabled = true;
        let key = server_cache::key(&app.root, &app.repository);
        app.remote_cache.put_complete(
            key.clone(),
            Listing {
                files: vec!["too-old.txt".to_string()],
                dirs: Vec::new(),
                ..Default::default()
            },
            server_cache::now() - server_cache::MAX_AGE_SECONDS - 1,
            1,
            None,
        );

        app.start_remote_listing();

        assert!(!app.rows.iter().any(|row| row.name == "too-old.txt"));
        assert!(app.remote_cache.get(&key).is_none());
    }

    #[test]
    fn a_folder_scan_accepts_the_preview_exit_code() {
        assert!(
            scan_ok(true, 1, None),
            "the bundled client's preview update exits 1 when it reports folders or files"
        );
        assert!(scan_ok(true, 0, None));
        assert!(!scan_ok(false, 1, None), "a failed rlog is still a failure");
        assert!(!scan_ok(true, 1, Some("cvs [update aborted]")));
    }

    #[test]
    fn the_status_label_counts_the_names_while_the_file_listing_runs() {
        let mut app = app_with_rows(Vec::new());
        app.remote_state = RemoteState::Loading;
        app.remote_found = 123;

        assert_eq!(
            app.remote_status_label(Language::En),
            "Checking server files… 123 found"
        );
    }

    #[test]
    fn the_status_label_names_a_folder_scan_separately() {
        let mut app = app_with_rows(Vec::new());
        let (mut loader, tx) = test_loader(":pserver:ann@host:/repo", "sampleproj/docs", 9);
        loader.deep = true;
        app.remote = Some(loader);
        app.remote_state = RemoteState::Loading;

        assert_eq!(
            app.remote_status_label(Language::En),
            "Checking server subfolders…"
        );
        drop(tx);
    }

    #[test]
    fn a_direct_folder_scan_keeps_known_child_cache_entries() {
        let mut app = app_with_rows(Vec::new());
        let root = ":pserver:ann@host:/repo";
        let child = server_cache::key(root, "sampleproj/docs/child");
        app.remote_cache.put_complete(
            child.clone(),
            Listing {
                files: vec!["old.txt".to_string()],
                dirs: Vec::new(),
                ..Default::default()
            },
            server_cache::now(),
            1,
            None,
        );
        let folders = Scan {
            listing: Listing {
                dirs: vec!["child".to_string(), "sibling".to_string()],
                ..Default::default()
            },
            folders: Vec::new(),
        };

        let stored = app.remember_dirs(root, "sampleproj/docs", 2, &folders);

        assert!(stored.is_some_and(|entry| entry.complete));
        assert!(
            app.remote_cache.get(&child).is_some(),
            "a direct folder scan does not know about descendants and must not drop them"
        );
    }

    #[test]
    fn stopping_a_folder_scan_cancels_it() {
        let mut app = app_with_rows(vec![row("local.txt", false)]);
        app.root = ":pserver:ann@host:/repo".to_string();
        app.repository = "sampleproj/docs".to_string();
        let (mut loader, tx) = test_loader(&app.root, &app.repository, 5);
        loader.deep = true;
        app.remote = Some(loader);
        app.remote_state = RemoteState::Loading;

        app.stop_remote_listing();

        assert_eq!(app.remote_state, RemoteState::Stopped);
        assert!(app.remote.is_none(), "Stop must cancel the running scan");
        assert!(
            app.status_text().contains("stopped"),
            "{}",
            app.status_text()
        );
        drop(tx);
    }

    #[test]
    fn a_stopped_listing_is_reported_as_partial() {
        let mut app = app_with_rows(vec![row("local.txt", false)]);
        app.apply_remote_names(&[Found {
            name: "keep.txt".to_string(),
            is_dir: false,
            ..Default::default()
        }]);
        app.remote_state = RemoteState::Stopped;

        assert_eq!(
            app.remote_status_label(Language::En),
            "1 on server (partial)"
        );
    }

    #[test]
    fn a_partial_scan_does_not_drop_a_child_the_server_has_not_reported_yet() {
        let mut app = app_with_rows(Vec::new());
        let root = ":pserver:ann@host:/repo";
        let child = server_cache::key(root, "sampleproj/docs/child");
        app.remote_cache.put_complete(
            child.clone(),
            Listing {
                files: vec!["old.txt".to_string()],
                dirs: Vec::new(),
                ..Default::default()
            },
            server_cache::now(),
            1,
            None,
        );
        let scan = Scan {
            listing: Listing {
                files: Vec::new(),
                dirs: Vec::new(),
                ..Default::default()
            },
            folders: Vec::new(),
        };

        app.remember_partial(root, "sampleproj/docs", 2, &scan, true);

        assert!(app.remote_cache.get(&child).is_some());
    }

    #[test]
    fn an_older_scan_does_not_replace_a_newer_cache_entry() {
        let mut app = app_with_rows(Vec::new());
        let root = ":pserver:ann@host:/repo";
        let scan = Scan {
            listing: Listing {
                files: vec!["old.txt".to_string()],
                dirs: Vec::new(),
                ..Default::default()
            },
            folders: Vec::new(),
        };
        app.remember_files(root, "sampleproj/docs", 5, &scan);
        let newer = app
            .remote_cache
            .get(&server_cache::key(root, "sampleproj/docs"))
            .expect("the first scan was cached");

        app.remember_files(root, "sampleproj/docs", 4, &scan);

        let entry = app
            .remote_cache
            .get(&server_cache::key(root, "sampleproj/docs"))
            .expect("the entry is still there");
        assert_eq!(entry.listing, newer.listing);
    }

    #[test]
    fn a_finished_detached_scan_updates_the_open_folder() {
        let mut app = app_with_rows(vec![row("local.txt", false)]);
        app.root = ":pserver:ann@host:/repo".to_string();
        app.repository = "sampleproj/docs".to_string();
        let key = server_cache::key(&app.root, &app.repository);
        app.detached.push(Detached {
            key,
            seq: 3,
            token: CancelToken::default(),
            accept: true,
            deep: false,
            found: 0,
        });

        app.handle_finished(Finished {
            root: app.root.clone(),
            repo: app.repository.clone(),
            seq: 3,
            deep: false,
            scan: Scan {
                listing: Listing {
                    files: vec!["late.txt".to_string()],
                    dirs: Vec::new(),
                    ..Default::default()
                },
                folders: Vec::new(),
            },
            outcome: Ok(0),
            error: None,
        });

        assert!(app.rows.iter().any(|row| row.name == "late.txt"));
        assert!(
            app.remote.as_ref().is_some_and(|loader| loader.deep),
            "the folder's child names were never read, so a folder scan follows"
        );
        assert_eq!(app.remote_state, RemoteState::Loading);
        assert!(app.detached.is_empty());
    }

    #[test]
    fn a_files_only_read_keeps_the_folders_a_complete_entry_knew() {
        let mut app = app_with_rows(vec![row("local.txt", false)]);
        app.root = ":pserver:ann@host:/repo".to_string();
        app.repository = "sampleproj/docs".to_string();
        let key = server_cache::key(&app.root, &app.repository);
        app.remote_cache.put_complete(
            key.clone(),
            Listing {
                files: vec!["old.txt".to_string()],
                dirs: vec!["server".to_string()],
                ..Default::default()
            },
            server_cache::now(),
            1,
            None,
        );
        app.apply_remote_names(&[
            Found {
                name: "server".to_string(),
                is_dir: true,
                ..Default::default()
            },
            Found {
                name: "old.txt".to_string(),
                is_dir: false,
                ..Default::default()
            },
        ]);
        let scan = Scan {
            listing: Listing {
                files: vec!["new.txt".to_string()],
                dirs: Vec::new(),
                ..Default::default()
            },
            folders: Vec::new(),
        };
        let root = app.root.clone();
        let repo = app.repository.clone();

        let stored = app.remember_files(&root, &repo, 2, &scan);
        app.apply_files_only(&scan, stored);

        assert_eq!(app.remote_state, RemoteState::Ready);
        assert!(app
            .rows
            .iter()
            .any(|row| row.name == "server" && row.is_dir));
        assert!(app.rows.iter().any(|row| row.name == "new.txt"));
        assert!(!app.rows.iter().any(|row| row.name == "old.txt"));
        let entry = app.remote_cache.peek(&key).expect("the files were stored");
        assert!(entry.complete, "the folders read before stay known");
        assert_eq!(entry.listing.dirs, vec!["server"]);
    }

    #[test]
    fn a_folder_read_adds_a_server_only_folder_and_keeps_the_file_details() {
        let mut app = app_with_rows(vec![row("local.txt", false)]);
        app.root = ":pserver:ann@host:/repo".to_string();
        app.repository = "sampleproj/docs".to_string();
        let root = app.root.clone();
        let repo = app.repository.clone();
        let files = Scan {
            listing: Listing {
                files: vec!["a.txt".to_string()],
                detailed: true,
                details: vec![FileDetail {
                    name: "a.txt".to_string(),
                    revision: "1.2".to_string(),
                    timestamp: "2026-11-22 10:04:11".to_string(),
                    options: "-kb".to_string(),
                }],
                ..Default::default()
            },
            folders: Vec::new(),
        };
        app.remember_files(&root, &repo, 1, &files);

        let folders = Scan {
            listing: Listing {
                dirs: vec!["server-folder".to_string()],
                ..Default::default()
            },
            folders: vec![(
                "server-folder".to_string(),
                Listing {
                    dirs: vec!["child".to_string()],
                    ..Default::default()
                },
            )],
        };
        let stored = app.remember_dirs(&root, &repo, 2, &folders);
        app.apply_files_only(&folders, stored);

        assert_eq!(app.remote_state, RemoteState::Ready);
        assert!(app.rows.iter().any(|row| row.name == "server-folder"));
        let file = app
            .rows
            .iter()
            .find(|row| row.name == "a.txt")
            .expect("the server file stays");
        assert_eq!(file.revision, "1.2");
        let entry = app
            .remote_cache
            .peek(&server_cache::key(&root, &repo))
            .expect("the folder listing was stored");
        assert!(entry.complete);
        assert!(entry.listing.detailed);
        let child = app
            .remote_cache
            .peek(&server_cache::key(&root, "sampleproj/docs/server-folder"))
            .expect("the child folder was stored");
        assert!(child.complete);
        assert_eq!(child.listing.dirs, vec!["child"]);
    }

    #[test]
    fn a_finished_read_turns_a_stopped_folder_into_a_full_listing() {
        let mut app = app_with_rows(vec![row("local.txt", false)]);
        app.root = ":pserver:ann@host:/repo".to_string();
        app.repository = "sampleproj/docs".to_string();
        let key = server_cache::key(&app.root, &app.repository);
        app.remote_cache.put_partial(
            key.clone(),
            Listing {
                files: vec!["old.txt".to_string()],
                dirs: vec!["server".to_string()],
                ..Default::default()
            },
            server_cache::now(),
            1,
            None,
            false,
        );
        let scan = Scan {
            listing: Listing {
                files: vec!["new.txt".to_string()],
                dirs: Vec::new(),
                ..Default::default()
            },
            folders: Vec::new(),
        };
        let root = app.root.clone();
        let repo = app.repository.clone();

        let stored = app.remember_files(&root, &repo, 2, &scan);
        app.apply_files_only(&scan, stored);

        assert_eq!(app.remote_state, RemoteState::Ready);
        assert!(!app.status_text().contains("Refresh"));
        assert!(app
            .rows
            .iter()
            .any(|row| row.name == "server" && row.is_dir));
        assert!(app.rows.iter().any(|row| row.name == "new.txt"));
        assert!(!app.rows.iter().any(|row| row.name == "old.txt"));
        let entry = app.remote_cache.peek(&key).expect("the files were stored");
        assert!(entry.files_complete);
        assert_eq!(entry.listing.dirs, vec!["server"]);
    }

    #[test]
    fn a_missing_module_drops_the_remote_rows() {
        let mut app = app_with_rows(vec![row("local.txt", false)]);
        app.root = ":pserver:ann@host:/repo".to_string();
        app.repository = "sampleproj/docs".to_string();
        app.apply_remote_names(&[Found {
            name: "gone.txt".to_string(),
            is_dir: false,
            ..Default::default()
        }]);
        let key = server_cache::key(&app.root, &app.repository);
        app.detached.push(Detached {
            key,
            seq: 4,
            token: CancelToken::default(),
            accept: true,
            deep: false,
            found: 0,
        });

        app.handle_finished(Finished {
            root: app.root.clone(),
            repo: app.repository.clone(),
            seq: 4,
            deep: false,
            scan: Scan::default(),
            outcome: Ok(0),
            error: Some("cvs rlog: cannot find module `sampleproj/docs'".to_string()),
        });

        assert!(!app.rows.iter().any(|row| row.name == "gone.txt"));
        assert_eq!(app.remote_state, RemoteState::Failed);
    }

    #[test]
    fn a_running_background_scan_is_not_started_again() {
        let mut app = app_with_rows(vec![row("local.txt", false)]);
        app.root = ":pserver:ann@host:/repo".to_string();
        app.repository = "sampleproj/docs".to_string();
        app.remote_enabled = true;
        let key = server_cache::key(&app.root, &app.repository);
        cache(
            &mut app.remote_cache,
            &app.root,
            &app.repository,
            Listing {
                files: vec!["cached.txt".to_string()],
                dirs: Vec::new(),
                ..Default::default()
            },
            false,
        );
        app.detached.push(Detached {
            key,
            seq: 1,
            token: CancelToken::default(),
            accept: true,
            deep: false,
            found: 0,
        });

        app.start_remote_listing();

        assert!(
            app.remote.is_none(),
            "the background scan is already running"
        );
        assert!(app.rows.iter().any(|row| row.name == "cached.txt"));
        assert_eq!(app.remote_state, RemoteState::Loading);
    }

    #[test]
    fn refreshing_keeps_the_cached_names_and_starts_a_new_read() {
        let mut app = app_with_rows(vec![row("local.txt", false)]);
        app.root = ":pserver:ann@host:/repo".to_string();
        app.repository = "sampleproj/docs".to_string();
        app.remote_enabled = true;
        let current = server_cache::key(&app.root, &app.repository);
        let child = server_cache::key(&app.root, "sampleproj/docs/sub");
        for key in [current.clone(), child.clone()] {
            app.remote_cache
                .put_complete(key, Listing::default(), server_cache::now(), 1, None);
        }

        app.refresh_remote_listing();

        assert!(
            app.remote_cache.get(&current).is_some(),
            "Refresh must keep the names already found"
        );
        assert!(
            app.remote_cache.get(&child).is_some(),
            "Refresh must keep the child folders it already knows"
        );
        assert!(app.remote.is_some(), "Refresh starts a new read");
        assert_eq!(app.remote_state, RemoteState::Loading);
    }

    fn test_loader(root: &str, repo: &str, seq: u64) -> (Loader, Sender<Msg>) {
        let (tx, rx) = channel();
        (
            Loader {
                rx,
                key: server_cache::key(root, repo),
                root: root.to_string(),
                repo: repo.to_string(),
                seq,
                deep: false,
                started: Instant::now(),
                cancel: CancelToken::default(),
            },
            tx,
        )
    }

    #[test]
    fn leaving_a_running_scan_keeps_the_names_it_found() {
        let mut app = app_with_rows(vec![row("local", true)]);
        app.root = ":pserver:ann@host:/repo".to_string();
        app.repository = "sampleproj/docs".to_string();
        let key = server_cache::key(&app.root, &app.repository);
        let (loader, tx) = test_loader(&app.root, &app.repository, 7);
        let mut parser = Parser::new(&app.repository, "/repo");
        for line in [
            "cvs rlog: Logging sampleproj/docs",
            "cvs rlog: Logging sampleproj/docs/server",
            "/repo/sampleproj/docs/readme.txt,v",
        ] {
            parser.push(line);
        }
        app.remote = Some(loader);
        app.remote_parser = Some(parser);
        app.remote_found = 3;

        app.detach_remote();

        let entry = app
            .remote_cache
            .peek(&key)
            .expect("the names found before leaving are cached");
        assert!(!entry.complete);
        assert_eq!(entry.listing.dirs, vec!["server"]);
        assert_eq!(entry.listing.files, vec!["readme.txt"]);
        assert_eq!(app.detached.len(), 1);
        assert_eq!(app.detached[0].found, 3);
        assert_eq!(app.remote_found, 0);
        drop(tx);
    }

    #[test]
    fn refreshing_snapshots_the_scan_that_is_running() {
        let mut app = app_with_rows(vec![row("local", true)]);
        app.root = ":pserver:ann@host:/repo".to_string();
        app.repository = "sampleproj/docs".to_string();
        let key = server_cache::key(&app.root, &app.repository);
        let (loader, tx) = test_loader(&app.root, &app.repository, 8);
        let mut parser = Parser::new(&app.repository, "/repo");
        parser.push("cvs rlog: Logging sampleproj/docs/server");
        app.remote = Some(loader);
        app.remote_parser = Some(parser);

        app.snapshot_current_scan();

        let entry = app
            .remote_cache
            .peek(&key)
            .expect("the snapshot was cached");
        assert!(!entry.complete);
        assert_eq!(entry.listing.dirs, vec!["server"]);
        drop(tx);
    }

    #[test]
    fn returning_to_a_folder_with_a_background_scan_shows_its_progress() {
        let mut app = app_with_rows(vec![row("local", true)]);
        app.root = ":pserver:ann@host:/repo".to_string();
        app.repository = "sampleproj/docs".to_string();
        app.remote_enabled = true;
        let key = server_cache::key(&app.root, &app.repository);
        app.remote_cache.put_partial(
            key.clone(),
            Listing {
                files: Vec::new(),
                dirs: vec!["server".to_string()],
                ..Default::default()
            },
            server_cache::now(),
            1,
            None,
            false,
        );
        app.detached.push(Detached {
            key,
            seq: 1,
            token: CancelToken::default(),
            accept: true,
            deep: false,
            found: 9,
        });

        app.start_remote_listing();

        assert!(app
            .rows
            .iter()
            .any(|row| row.name == "server" && row.is_dir));
        assert_eq!(app.remote_state, RemoteState::Loading);
        assert_eq!(app.remote_found, 9, "the progress count survives the visit");
        assert!(
            app.remote.is_none(),
            "the scan keeps running in the background"
        );
    }

    #[test]
    fn forgetting_names_keeps_unrelated_background_scans() {
        let mut app = app_with_rows(Vec::new());
        app.root = ":pserver:ann@host:/repo".to_string();
        app.repository = "sampleproj/docs".to_string();
        let root = app.root.clone();
        let detached = |repo: &str, seq: u64| Detached {
            key: server_cache::key(&root, repo),
            seq,
            token: CancelToken::default(),
            accept: true,
            deep: false,
            found: 0,
        };
        app.detached = vec![
            detached("sampleproj/docs/sub", 1),
            detached("sampleproj", 2),
            detached("sampleproj/docs/sub/deep", 3),
            detached("sampleproj/other", 4),
        ];

        app.forget_server_names();

        assert_eq!(app.detached.len(), 1);
        assert_eq!(
            app.detached[0].key,
            server_cache::key(&root, "sampleproj/other"),
            "an unrelated scan must keep running"
        );
    }

    #[test]
    fn the_detached_queue_drops_the_oldest_read() {
        let mut app = app_with_rows(Vec::new());
        app.root = ":pserver:ann@host:/repo".to_string();
        app.repository = "sampleproj/docs".to_string();
        let root = app.root.clone();
        let detached = |repo: &str, seq: u64| Detached {
            key: server_cache::key(&root, repo),
            seq,
            token: CancelToken::default(),
            accept: true,
            deep: false,
            found: 0,
        };
        app.detached = vec![
            detached("sampleproj/docs", 1),
            detached("sampleproj/one", 2),
            detached("sampleproj/two", 3),
            detached("sampleproj/three", 4),
            detached("sampleproj/four", 5),
        ];

        app.cap_detached();

        assert_eq!(app.detached.len(), MAX_DETACHED);
        assert_eq!(app.detached[0].seq, 2, "the oldest read was dropped");
        assert_eq!(app.detached[MAX_DETACHED - 1].seq, 5);
    }

    #[test]
    fn an_older_detached_scan_does_not_replace_a_newer_entry() {
        let mut app = app_with_rows(vec![row("local.txt", false)]);
        app.root = ":pserver:ann@host:/repo".to_string();
        app.repository = "sampleproj/docs".to_string();
        let newer = Scan {
            listing: Listing {
                files: vec!["new.txt".to_string()],
                dirs: Vec::new(),
                ..Default::default()
            },
            folders: Vec::new(),
        };
        let root = app.root.clone();
        let repo = app.repository.clone();
        app.remember_files(&root, &repo, 5, &newer);
        let key = server_cache::key(&app.root, &app.repository);
        app.detached.push(Detached {
            key,
            seq: 3,
            token: CancelToken::default(),
            accept: true,
            deep: false,
            found: 0,
        });

        app.handle_finished(Finished {
            root: app.root.clone(),
            repo: app.repository.clone(),
            seq: 3,
            deep: false,
            scan: Scan {
                listing: Listing {
                    files: vec!["old.txt".to_string()],
                    dirs: Vec::new(),
                    ..Default::default()
                },
                folders: Vec::new(),
            },
            outcome: Ok(0),
            error: None,
        });

        assert!(!app.rows.iter().any(|row| row.name == "old.txt"));
        let entry = app
            .remote_cache
            .get(&server_cache::key(&app.root, &app.repository))
            .expect("the newer entry stays");
        assert_eq!(entry.listing.files, vec!["new.txt"]);
    }

    #[test]
    fn the_cache_note_says_when_the_names_were_read() {
        let mut app = app_with_rows(Vec::new());
        app.root = ":pserver:ann@host:/repo".to_string();
        app.repository = "sampleproj/docs".to_string();
        app.remote_cache.put_complete(
            server_cache::key(&app.root, &app.repository),
            Listing::default(),
            server_cache::now() - 120,
            1,
            None,
        );

        assert!(app
            .remote_cache_note(Language::En)
            .contains("2 minutes ago"));
    }

    #[test]
    fn the_age_is_written_in_the_largest_useful_unit() {
        assert_eq!(format_age(10, Language::En), "just now");
        assert_eq!(format_age(120, Language::En), "2 minutes ago");
        assert_eq!(format_age(3600, Language::En), "1 hour ago");
        assert_eq!(format_age(3 * 3600, Language::En), "3 hours ago");
        assert_eq!(format_age(4 * 86_400, Language::En), "4 days ago");
    }

    #[test]
    fn an_in_process_listing_reports_a_missing_working_copy() {
        let dir = std::env::temp_dir().join(format!("cvsdesk-remote-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let loader = Loader::start(&dir, "", "mod", 1, false);
        let mut failure = None;
        let mut code = None;
        loop {
            match loader.rx.recv_timeout(Duration::from_secs(10)) {
                Ok(Msg::Line(_)) => {}
                Ok(Msg::Failed(error)) => {
                    failure = Some(error);
                    break;
                }
                Ok(Msg::Done(done)) => {
                    code = Some(done);
                    break;
                }
                Err(error) => panic!("the listing did not finish: {}", error),
            }
        }
        assert!(
            failure.is_some() || code == Some(1),
            "a folder without CVS must fail: failure={failure:?} code={code:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
