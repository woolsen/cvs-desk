//! The names a repository holds, read from `cvs rlog`.
//!
//! `rlog -R` prints the repository's RCS file names and nothing else. A normal folder read
//! adds `-r -N -l`, so each file also carries its head revision, commit time and keyword
//! mode without sending the file's contents or its whole history. Directories are announced
//! by the server's own `cvs rlog: Logging <path>` lines.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::entries::{Origin, Row, State};

/// The revision fields one repository file reports.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileDetail {
    pub name: String,
    /// The `head:` revision, or the revision block when the header is missing.
    pub revision: String,
    /// The commit time as `rlog` prints it, with the date's slashes turned into dashes so
    /// the list's existing date parser can read it: `2026-11-22 10:04:11`.
    pub timestamp: String,
    /// The `-k` option `CVS/Entries` would hold; empty for the default `kv`.
    pub options: String,
}

/// The direct files and immediate child folders of one repository folder.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listing {
    pub dirs: Vec<String>,
    pub files: Vec<String>,
    /// Revision details for the files in this listing. A names-only scan leaves this empty.
    pub details: Vec<FileDetail>,
    /// True when the scan asked for revision details. A names-only scan is false, so the
    /// next visit reads the details even when the names are still fresh.
    pub detailed: bool,
}

impl Listing {
    /// The detail row for one file, matched without regard to case.
    pub fn detail(&self, name: &str) -> Option<&FileDetail> {
        self.details
            .iter()
            .find(|detail| detail.name.eq_ignore_ascii_case(name))
    }

    /// A case-insensitive lookup for a whole listing, so a merge does not scan the detail
    /// list once per file.
    pub fn detail_map(&self) -> HashMap<String, &FileDetail> {
        self.details
            .iter()
            .map(|detail| (detail.name.to_lowercase(), detail))
            .collect()
    }
}

/// Everything one `rlog` read told us about a folder and the folders below it.
///
/// A visit reads one folder's files (`-l`), so `folders` is normally empty and `listing`
/// carries the revision details. The parser also accepts a reply that walked folders below
/// the request (the older subtree read) and splits it into the requested folder and its
/// children; that read asks for names only, so its listings have no [`FileDetail`]s.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scan {
    /// The requested folder itself.
    pub listing: Listing,
    /// Child folders, keyed by their path relative to the requested folder.
    pub folders: Vec<(String, Listing)>,
}

/// One direct child the parser has not reported before.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    pub name: String,
    pub is_dir: bool,
    pub revision: String,
    pub timestamp: String,
    pub options: String,
}

/// One folder inside a scan: its direct children and the names already seen.
struct Folder {
    dirs: BTreeSet<String>,
    files: BTreeSet<String>,
    details: BTreeMap<String, FileDetail>,
    seen: HashSet<String>,
}

impl Folder {
    fn new() -> Self {
        Self {
            dirs: BTreeSet::new(),
            files: BTreeSet::new(),
            details: BTreeMap::new(),
            seen: HashSet::new(),
        }
    }

    /// Remember one direct name. Returns true when the name is new to this folder.
    fn remember(&mut self, name: &str, is_dir: bool, detail: Option<FileDetail>) -> bool {
        if !self.seen.insert(name.to_lowercase()) {
            if let Some(detail) = detail {
                self.details.entry(name.to_string()).or_insert(detail);
            }
            return false;
        }
        if is_dir {
            self.dirs.insert(name.to_string());
        } else {
            self.files.insert(name.to_string());
            if let Some(detail) = detail {
                self.details.insert(name.to_string(), detail);
            }
        }
        true
    }

    fn listing(&self) -> Listing {
        Listing {
            dirs: self.dirs.iter().cloned().collect(),
            files: self.files.iter().cloned().collect(),
            details: self.details.values().cloned().collect(),
            detailed: false,
        }
    }
}

/// One file's header and head revision while its block is still arriving.
struct Pending {
    relative: String,
    revision: String,
    timestamp: String,
    options: String,
}

/// Reads the `rlog` lines one at a time.
///
/// It reports each direct child of the requested folder the first time it appears, so the
/// file list can fill while the reply is still arriving, and it remembers every folder
/// below the request for [`finish`](Self::finish).
pub struct Parser {
    requested: String,
    root: String,
    folders: BTreeMap<String, Folder>,
    pending: Option<Pending>,
    detailed: bool,
}

impl Parser {
    pub fn new(requested: &str, root_path: &str) -> Self {
        Self {
            requested: clean(requested),
            root: clean(root_path),
            folders: BTreeMap::new(),
            pending: None,
            detailed: false,
        }
    }

    /// Feed one line. Returns a name only when it is a new direct child of the requested
    /// folder, which is what the open list shows.
    pub fn push(&mut self, raw: &str) -> Option<Found> {
        let line = raw.trim_end_matches('\r').trim();
        if let Some(path) = line.strip_prefix("cvs rlog: Logging ") {
            let relative = relative_to(path, &self.requested, &self.root)?;
            return self.record_dir(&relative);
        }

        if let Some(rest) = line.strip_prefix("RCS file:") {
            // The next file starts here: the previous one's block, including its log
            // message, is complete.
            self.detailed = true;
            let found = self.flush_pending();
            let path = rest.trim();
            if let Some(path) = path.strip_suffix(",v") {
                if let Some(relative) = relative_to(path, &self.requested, &self.root) {
                    let parts = folder_parts(&relative);
                    if !parts.is_empty() && usable_path(&parts, false) {
                        self.pending = Some(Pending {
                            relative,
                            revision: String::new(),
                            timestamp: String::new(),
                            options: String::new(),
                        });
                    }
                }
            }
            return found;
        }

        if let Some(pending) = self.pending.as_mut() {
            if let Some(rest) = line.strip_prefix("head:") {
                if pending.revision.is_empty() {
                    pending.revision = rest.trim().to_string();
                }
                return None;
            }
            if let Some(rest) = line.strip_prefix("revision ") {
                if pending.revision.is_empty() {
                    pending.revision = rest.trim().to_string();
                }
                return None;
            }
            if let Some(rest) = line.strip_prefix("keyword substitution:") {
                if pending.options.is_empty() {
                    pending.options = keyword_option(rest.trim());
                }
                return None;
            }
            if let Some(rest) = line.strip_prefix("date:") {
                if pending.timestamp.is_empty() {
                    pending.timestamp = commit_time(rest);
                }
                return None;
            }
        }

        let path = line.strip_suffix(",v")?;
        let relative = relative_to(path, &self.requested, &self.root)?;
        self.record_file(&relative, None)
    }

    /// Finish the file whose header and revision block just ended.
    fn flush_pending(&mut self) -> Option<Found> {
        let pending = self.pending.take()?;
        let detail = if pending.revision.is_empty()
            && pending.timestamp.is_empty()
            && pending.options.is_empty()
        {
            None
        } else {
            Some(FileDetail {
                name: String::new(),
                revision: pending.revision,
                timestamp: pending.timestamp,
                options: pending.options,
            })
        };
        self.record_file(&pending.relative, detail)
    }

    /// Record a folder the server announced. Its name is a child of the folder above it.
    fn record_dir(&mut self, relative: &str) -> Option<Found> {
        let parts = folder_parts(relative);
        if parts.is_empty() {
            self.folders
                .entry(String::new())
                .or_insert_with(Folder::new);
            return None;
        }
        if !usable_path(&parts, true) {
            return None;
        }
        let name = parts[parts.len() - 1];
        let parents = &parts[..parts.len() - 1];
        self.ensure_folders(parents);
        let parent = parents.join("/");
        let added = self
            .folders
            .entry(parent.clone())
            .or_insert_with(Folder::new)
            .remember(name, true, None);
        let path = if parent.is_empty() {
            name.to_string()
        } else {
            format!("{}/{}", parent, name)
        };
        self.folders.entry(path).or_insert_with(Folder::new);
        if parent.is_empty() && added {
            Some(Found {
                name: name.to_string(),
                is_dir: true,
                ..Default::default()
            })
        } else {
            None
        }
    }

    /// Record a file the server announced. Its name is a child of its own folder.
    fn record_file(&mut self, relative: &str, detail: Option<FileDetail>) -> Option<Found> {
        let parts = folder_parts(relative);
        if parts.is_empty() {
            return None;
        }
        let name = parts[parts.len() - 1];
        let parents = &parts[..parts.len() - 1];
        if !usable_path(&parts, false) {
            return None;
        }
        self.ensure_folders(parents);
        let parent = parents.join("/");
        let detail = detail.map(|detail| FileDetail {
            name: name.to_string(),
            ..detail
        });
        let found_detail = detail.clone();
        let added = self
            .folders
            .entry(parent.clone())
            .or_insert_with(Folder::new)
            .remember(name, false, detail);
        if parent.is_empty() && added {
            let detail = found_detail.unwrap_or_default();
            Some(Found {
                name: name.to_string(),
                is_dir: false,
                revision: detail.revision,
                timestamp: detail.timestamp,
                options: detail.options,
            })
        } else {
            None
        }
    }

    /// Make sure every folder on a path exists and appears in its parent's listing.
    fn ensure_folders(&mut self, parts: &[&str]) {
        let mut path = String::new();
        for part in parts {
            let parent = path.clone();
            self.folders
                .entry(parent)
                .or_insert_with(Folder::new)
                .remember(part, true, None);
            if !path.is_empty() {
                path.push('/');
            }
            path.push_str(part);
            self.folders.entry(path.clone()).or_insert_with(Folder::new);
        }
    }

    /// Everything found so far, without consuming the parser. Used when a scan is left
    /// running in the background so its names can be cached before the reply ends.
    pub fn snapshot(&self) -> Scan {
        let mut scan = Scan::default();
        for (path, folder) in &self.folders {
            let mut listing = folder.listing();
            listing.detailed = self.detailed;
            if path.is_empty() {
                scan.listing = listing;
            } else {
                scan.folders.push((path.clone(), listing));
            }
        }
        scan
    }

    /// The complete scan seen so far: the requested folder and every folder below it.
    pub fn finish(mut self) -> Scan {
        self.flush_pending();
        self.snapshot()
    }
}

/// The commit time in a `date:` line, with the date's slashes turned into dashes so the
/// list's existing `YYYY-MM-DD HH:MM:SS` parser can read it.
fn commit_time(raw: &str) -> String {
    raw.split(';').next().unwrap_or("").trim().replace('/', "-")
}

/// The `-k` option `CVS/Entries` would hold for an RCS keyword mode. The default `kv` is
/// written as an empty option, the same way CVS writes an ordinary text file.
fn keyword_option(code: &str) -> String {
    match code {
        "" | "kv" => String::new(),
        other => format!("-k{}", other),
    }
}

/// The path parts of one `rlog` name, without empty steps.
fn folder_parts(relative: &str) -> Vec<&str> {
    relative
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect()
}

/// False for the server's own bookkeeping folders and for names that are not usable.
fn usable_path(parts: &[&str], is_dir: bool) -> bool {
    if parts
        .iter()
        .any(|part| *part == "Attic" || *part == "CVS" || *part == "..")
    {
        return false;
    }
    // A dot name is hidden from the folder that holds it; a folder named with a dot is
    // still a folder, the same way the list has always treated the two.
    !(!is_dir && parts.last().is_some_and(|name| name.starts_with('.')))
}

/// The direct subfolder names the server reported in a `cvs -n update -d` reply.
///
/// The dry-run update runs in an empty probe folder for the open repository folder, so
/// every `New directory` line names a direct child of that folder. Other reply lines are
/// file updates or diagnostics and are ignored; nested paths are ignored here and found
/// when their own folder is opened.
pub fn parse_update_dirs(lines: &[String]) -> Vec<String> {
    let mut dirs = BTreeSet::new();
    for raw in lines {
        let line = raw.trim_end_matches('\r').trim();
        let Some((_, rest)) = line.split_once("New directory `") else {
            continue;
        };
        let Some(name) = rest.strip_suffix("' -- ignored") else {
            continue;
        };
        let name = name.trim();
        if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\']) {
            continue;
        }
        if usable_path(&[name], true) {
            dirs.insert(name.to_string());
        }
    }
    dirs.into_iter().collect()
}

/// Read the output of `cvs rlog` for `requested`.
///
/// `-R` lines carry names only; a `-r -N` reply also carries each file's header and head
/// revision. `root_path` is the path part of `CVS/Root`; server file names are absolute and
/// start with it. When a server reports a different prefix (a chroot or a proxy), the
/// requested folder is used as the fallback anchor.
pub fn parse(lines: &[String], requested: &str, root_path: &str) -> Scan {
    let mut parser = Parser::new(requested, root_path);
    for line in lines {
        parser.push(line);
    }
    parser.finish()
}

/// Merge a repository listing into the rows read from disk.
///
/// Local rows win: a name that is already in the working copy is never offered twice.
/// Remote rows from an earlier listing are dropped first, so applying a newer listing is
/// idempotent.
pub fn merge_rows(local: Vec<Row>, listing: &Listing) -> Vec<Row> {
    let mut rows: Vec<Row> = local
        .into_iter()
        .filter(|row| row.origin == Origin::Local)
        .collect();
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
    add_new_rows(&mut rows, &found);
    rows
}

/// Add names the list does not already know. Local rows win: a name that is present in
/// any case is not offered twice. A remote row that was already added gets the details a
/// later scan found. Returns how many rows were added.
pub fn add_new_rows(rows: &mut Vec<Row>, found: &[Found]) -> usize {
    let mut known: HashMap<String, usize> = rows
        .iter()
        .enumerate()
        .map(|(index, row)| (row.name.to_lowercase(), index))
        .collect();
    let mut added = 0;
    for name in found {
        let key = name.name.to_lowercase();
        if let Some(&index) = known.get(&key) {
            let row = &mut rows[index];
            if row.origin == Origin::Remote
                && (!name.revision.is_empty()
                    || !name.timestamp.is_empty()
                    || !name.options.is_empty())
            {
                row.revision = name.revision.clone();
                row.options = name.options.clone();
                row.timestamp = name.timestamp.clone();
                row.binary = has_option(&row.options, "-kb");
                row.unicode = has_option(&row.options, "-ku");
            }
            continue;
        }
        rows.push(remote_row(name));
        known.insert(key, rows.len() - 1);
        added += 1;
    }
    added
}

fn remote_row(found: &Found) -> Row {
    let options = found.options.clone();
    Row {
        name: found.name.clone(),
        is_dir: found.is_dir,
        state: State::Remote,
        origin: Origin::Remote,
        revision: found.revision.clone(),
        tag: String::new(),
        binary: has_option(&options, "-kb"),
        unicode: has_option(&options, "-ku"),
        options,
        timestamp: found.timestamp.clone(),
    }
}

fn has_option(options: &str, wanted: &str) -> bool {
    options.split(',').any(|option| option.trim() == wanted)
}

/// The first line that says the listing did not work. `rlog` can report a missing module
/// while still exiting successfully, so the exit code alone is not enough.
pub fn error_line(lines: &[String]) -> Option<&str> {
    lines.iter().map(|line| line.trim()).find(|line| {
        line.contains("[rlog aborted]")
            || line.contains("rlog: cannot find module")
            || line.contains("server does not support")
            || line.contains("No CVSROOT specified")
    })
}

fn clean(path: &str) -> String {
    path.replace('\\', "/")
        .trim()
        .trim_matches('/')
        .trim_start_matches("./")
        .to_string()
}

/// A path in the output made relative to `requested`.
fn relative_to(path: &str, requested: &str, root: &str) -> Option<String> {
    let path = clean(path);
    if !root.is_empty() {
        let root = root.trim_end_matches('/');
        if let Some(rest) = path.strip_prefix(root) {
            let rest = rest.trim_start_matches('/');
            return relative_below(rest, requested);
        }
    }
    // A server that does not use the root's own spelling still ends the absolute path
    // with the requested repository path.
    if requested.is_empty() {
        return Some(path.trim_start_matches('/').to_string());
    }
    // The client may print the `Logging` paths relative to the repository root.
    if path == requested {
        return Some(String::new());
    }
    if let Some(rest) = path.strip_prefix(&format!("{}/", requested)) {
        return Some(rest.to_string());
    }
    let needle = format!("/{}/", requested);
    let at = path.find(&needle)?;
    Some(path[at + needle.len()..].to_string())
}

fn relative_below(relative: &str, requested: &str) -> Option<String> {
    if requested.is_empty() {
        return Some(relative.to_string());
    }
    if relative == requested {
        return Some(String::new());
    }
    let prefix = format!("{}/", requested);
    relative.strip_prefix(&prefix).map(|rest| rest.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entries::{Origin, Row, State};

    fn row(name: &str, is_dir: bool) -> Row {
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

    fn folder<'a>(scan: &'a Scan, path: &str) -> &'a Listing {
        &scan
            .folders
            .iter()
            .find(|(name, _)| name == path)
            .unwrap_or_else(|| panic!("no folder {path} in {:?}", scan.folders))
            .1
    }

    #[test]
    fn parses_direct_files_and_immediate_folders() {
        let lines = vec![
            "cvs rlog: Logging sampleproj/docs".to_string(),
            "cvs rlog: Logging sampleproj/docs/database".to_string(),
            "/srv/cvs/project/sampleproj/docs/database/schema.txt,v".to_string(),
            "/srv/cvs/project/sampleproj/docs/说明.txt,v".to_string(),
            "/srv/cvs/project/sampleproj/docs/sub/doc.txt,v".to_string(),
            "cvs rlog: Logging sampleproj/docs/sub/child".to_string(),
        ];

        let scan = parse(&lines, "sampleproj/docs", "/srv/cvs/project");

        assert_eq!(scan.listing.files, vec!["说明.txt"]);
        assert_eq!(scan.listing.dirs, vec!["database", "sub"]);
    }

    #[test]
    fn one_scan_lists_every_folder_below_the_request() {
        let lines = vec![
            "cvs rlog: Logging sampleproj/docs".to_string(),
            "/srv/cvs/project/sampleproj/docs/top.txt,v".to_string(),
            "cvs rlog: Logging sampleproj/docs/sub".to_string(),
            "/srv/cvs/project/sampleproj/docs/sub/doc.txt,v".to_string(),
            "cvs rlog: Logging sampleproj/docs/sub/child".to_string(),
            "/srv/cvs/project/sampleproj/docs/sub/child/notes.txt,v".to_string(),
        ];

        let scan = parse(&lines, "sampleproj/docs", "/srv/cvs/project");

        assert_eq!(scan.listing.files, vec!["top.txt"]);
        assert_eq!(scan.listing.dirs, vec!["sub"]);
        let sub = folder(&scan, "sub");
        assert_eq!(sub.files, vec!["doc.txt"]);
        assert_eq!(sub.dirs, vec!["child"]);
        let child = folder(&scan, "sub/child");
        assert_eq!(child.files, vec!["notes.txt"]);
        assert!(child.dirs.is_empty());
    }

    #[test]
    fn a_folder_with_no_files_is_still_known() {
        let lines = vec![
            "cvs rlog: Logging sampleproj/docs".to_string(),
            "cvs rlog: Logging sampleproj/docs/Empty".to_string(),
        ];

        let scan = parse(&lines, "sampleproj/docs", "/srv/cvs/project");

        assert_eq!(folder(&scan, "Empty"), &Listing::default());
        assert_eq!(scan.listing.dirs, vec!["Empty"]);
    }

    #[test]
    fn attic_and_dot_names_are_skipped_at_every_depth() {
        let lines = vec![
            "cvs rlog: Logging sampleproj/docs".to_string(),
            "cvs rlog: Logging sampleproj/docs/sub".to_string(),
            "/srv/cvs/project/sampleproj/docs/sub/Attic/gone.txt,v".to_string(),
            "/srv/cvs/project/sampleproj/docs/sub/.cvsignore,v".to_string(),
            "/srv/cvs/project/sampleproj/docs/sub/kept.txt,v".to_string(),
        ];

        let scan = parse(&lines, "sampleproj/docs", "/srv/cvs/project");

        let sub = folder(&scan, "sub");
        assert_eq!(sub.files, vec!["kept.txt"]);
        assert!(sub.dirs.is_empty());
        assert!(!scan.folders.iter().any(|(path, _)| path.contains("Attic")));
    }

    #[test]
    fn a_name_is_kept_once_per_folder_regardless_of_case() {
        let lines = vec![
            "cvs rlog: Logging sampleproj/docs".to_string(),
            "cvs rlog: Logging sampleproj/docs/sub".to_string(),
            "/srv/cvs/project/sampleproj/docs/sub/Readme.txt,v".to_string(),
            "/srv/cvs/project/sampleproj/docs/sub/readme.txt,v".to_string(),
            "/srv/cvs/project/sampleproj/docs/Readme.txt,v".to_string(),
            "/srv/cvs/project/sampleproj/docs/README.txt,v".to_string(),
        ];

        let scan = parse(&lines, "sampleproj/docs", "/srv/cvs/project");

        assert_eq!(scan.listing.files, vec!["Readme.txt"]);
        assert_eq!(folder(&scan, "sub").files, vec!["Readme.txt"]);
    }

    #[test]
    fn the_requested_folder_itself_is_not_a_child() {
        let lines = vec!["cvs rlog: Logging sampleproj/docs".to_string()];
        let scan = parse(&lines, "sampleproj/docs", "/srv/cvs/project");
        assert!(scan.listing.dirs.is_empty());
        assert!(scan.listing.files.is_empty());
        assert!(scan.folders.is_empty());
    }

    #[test]
    fn a_server_path_that_does_not_match_the_root_is_still_anchored_to_the_request() {
        let lines = vec![
            "cvs rlog: Logging sampleproj/docs".to_string(),
            "/srv/other/sampleproj/docs/one.txt,v".to_string(),
        ];
        let scan = parse(&lines, "sampleproj/docs", "/srv/cvs/project");
        assert_eq!(scan.listing.files, vec!["one.txt"]);
    }

    #[test]
    fn removed_attic_files_and_dot_names_are_not_listed() {
        let lines = vec![
            "/srv/cvs/project/sampleproj/docs/Attic/gone.txt,v".to_string(),
            "/srv/cvs/project/sampleproj/docs/.cvsignore,v".to_string(),
            "/srv/cvs/project/sampleproj/docs/kept.txt,v".to_string(),
        ];
        let scan = parse(&lines, "sampleproj/docs", "/srv/cvs/project");
        assert_eq!(scan.listing.files, vec!["kept.txt"]);
    }

    #[test]
    fn names_with_spaces_commas_and_chinese_survive() {
        let lines = vec![
            "/srv/cvs/project/sampleproj/docs/项目 说明, v1.doc,v".to_string(),
            "/srv/cvs/project/sampleproj/docs/a,b.txt,v".to_string(),
        ];
        let scan = parse(&lines, "sampleproj/docs", "/srv/cvs/project");
        assert_eq!(scan.listing.files, vec!["a,b.txt", "项目 说明, v1.doc"]);
    }

    #[test]
    fn merging_keeps_local_rows_and_appends_only_new_names() {
        let local = vec![row("a.txt", false), row("sub", true)];
        let listing = Listing {
            files: vec!["a.txt".to_string(), "b.txt".to_string()],
            dirs: vec!["sub".to_string(), "more".to_string()],
            ..Default::default()
        };

        let merged = merge_rows(local, &listing);

        assert_eq!(merged.len(), 4);
        assert_eq!(merged[0].name, "a.txt");
        assert_eq!(merged[0].origin, Origin::Local);
        assert_eq!(merged[2].name, "b.txt");
        assert_eq!(merged[2].origin, Origin::Remote);
        assert_eq!(merged[2].state, State::Remote);
        assert!(!merged[2].is_dir);
        assert_eq!(merged[3].name, "more");
        assert!(merged[3].is_dir);
        assert_eq!(merged[3].origin, Origin::Remote);
    }

    #[test]
    fn a_local_name_wins_regardless_of_case() {
        let local = vec![row("Readme.txt", false)];
        let listing = Listing {
            files: vec!["readme.txt".to_string()],
            dirs: Vec::new(),
            ..Default::default()
        };
        let merged = merge_rows(local, &listing);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].origin, Origin::Local);
    }

    #[test]
    fn a_new_listing_replaces_the_previous_remote_rows() {
        let local = vec![row("a.txt", false)];
        let first = Listing {
            files: vec!["b.txt".to_string()],
            dirs: Vec::new(),
            ..Default::default()
        };
        let second = Listing {
            files: vec!["c.txt".to_string()],
            dirs: Vec::new(),
            ..Default::default()
        };

        let once = merge_rows(local, &first);
        let twice = merge_rows(once, &second);

        assert_eq!(twice.len(), 2);
        assert_eq!(twice[0].name, "a.txt");
        assert_eq!(twice[1].name, "c.txt");
        assert!(!twice.iter().any(|row| row.name == "b.txt"));
    }

    #[test]
    fn a_missing_module_is_an_error_even_when_the_exit_code_is_zero() {
        let lines = vec!["cvs rlog: cannot find module `sampleproj/docs' - ignored".to_string()];
        assert!(error_line(&lines).is_some());
        assert!(error_line(&["cvs rlog: Logging sampleproj".to_string()]).is_none());
    }

    #[test]
    fn a_parser_reports_each_new_name_once_as_it_arrives() {
        let mut parser = Parser::new("sampleproj/docs", "/srv/cvs/project");
        let lines = [
            "cvs rlog: Logging sampleproj/docs",
            "/srv/cvs/project/sampleproj/docs/a.txt,v",
            "/srv/cvs/project/sampleproj/docs/a.txt,v",
            "cvs rlog: Logging sampleproj/docs/sub",
            "/srv/cvs/project/sampleproj/docs/sub/doc.txt,v",
            "cvs rlog: Logging sampleproj/docs/sub",
            "/srv/cvs/project/sampleproj/docs/b.txt,v",
        ];
        let found: Vec<(String, bool)> = lines
            .iter()
            .filter_map(|line| parser.push(line).map(|name| (name.name, name.is_dir)))
            .collect();

        assert_eq!(
            found,
            vec![
                ("a.txt".to_string(), false),
                ("sub".to_string(), true),
                ("b.txt".to_string(), false),
            ]
        );
        let scan = parser.finish();
        assert_eq!(scan.listing.files, vec!["a.txt", "b.txt"]);
        assert_eq!(scan.listing.dirs, vec!["sub"]);
    }

    #[test]
    fn a_snapshot_has_the_names_found_so_far() {
        let mut parser = Parser::new("sampleproj/docs", "/srv/cvs/project");
        for line in [
            "cvs rlog: Logging sampleproj/docs",
            "cvs rlog: Logging sampleproj/docs/sub",
            "/srv/cvs/project/sampleproj/docs/a.txt,v",
        ] {
            parser.push(line);
        }

        let scan = parser.snapshot();

        assert_eq!(scan.listing.dirs, vec!["sub"]);
        assert_eq!(scan.listing.files, vec!["a.txt"]);
        assert_eq!(folder(&scan, "sub"), &Listing::default());
    }

    #[test]
    fn a_snapshot_does_not_consume_the_parser() {
        let mut parser = Parser::new("sampleproj/docs", "/srv/cvs/project");
        parser.push("/srv/cvs/project/sampleproj/docs/a.txt,v");
        let first = parser.snapshot();

        parser.push("/srv/cvs/project/sampleproj/docs/b.txt,v");
        let second = parser.snapshot();

        assert_eq!(first.listing.files, vec!["a.txt"]);
        assert_eq!(second.listing.files, vec!["a.txt", "b.txt"]);
        assert_eq!(parser.finish().listing.files, vec!["a.txt", "b.txt"]);
    }

    #[test]
    fn a_parser_skips_the_requested_folder_attic_and_dot_names() {
        let mut parser = Parser::new("sampleproj/docs", "/srv/cvs/project");
        for line in [
            "cvs rlog: Logging sampleproj/docs",
            "/srv/cvs/project/sampleproj/docs/Attic/gone.txt,v",
            "/srv/cvs/project/sampleproj/docs/.cvsignore,v",
        ] {
            assert!(parser.push(line).is_none(), "{line}");
        }
        assert_eq!(parser.finish(), Scan::default());
    }

    #[test]
    fn a_revision_scan_fills_the_remote_rows() {
        let lines = vec![
            "RCS file: /srv/cvs/project/sampleproj/docs/a.txt,v".to_string(),
            "head: 1.2".to_string(),
            "branch:".to_string(),
            "locks: strict".to_string(),
            "access list:".to_string(),
            "keyword substitution: b".to_string(),
            "total revisions: 2;	selected revisions: 1".to_string(),
            "description:".to_string(),
            "----------------------------".to_string(),
            "revision 1.2".to_string(),
            "date: 2026/11/22 10:04:11;  author: ann;  state: Exp;  lines: +1 -0".to_string(),
            "Fix the sample".to_string(),
            "============================================================================="
                .to_string(),
            "RCS file: /srv/cvs/project/sampleproj/docs/b.txt,v".to_string(),
            "head: 1.1".to_string(),
            "keyword substitution: kv".to_string(),
            "total revisions: 1;	selected revisions: 1".to_string(),
            "revision 1.1".to_string(),
            "date: 2026/11/21 09:00:00;  author: bob;  state: Exp;".to_string(),
            "Initial revision".to_string(),
        ];

        let scan = parse(&lines, "sampleproj/docs", "/srv/cvs/project");
        let rows = merge_rows(Vec::new(), &scan.listing);

        assert_eq!(rows[0].name, "a.txt");
        assert_eq!(rows[0].revision, "1.2");
        assert_eq!(rows[0].options, "-kb");
        assert_eq!(rows[0].timestamp, "2026-11-22 10:04:11");
        assert!(rows[0].binary);
        assert_eq!(rows[1].name, "b.txt");
        assert_eq!(rows[1].revision, "1.1");
        assert_eq!(rows[1].options, "");
        assert_eq!(rows[1].timestamp, "2026-11-21 09:00:00");
        assert!(!rows[1].binary);
    }

    #[test]
    fn a_later_scan_fills_details_on_an_existing_remote_row() {
        let listing = Listing {
            files: vec!["a.txt".to_string()],
            ..Default::default()
        };
        let mut rows = merge_rows(Vec::new(), &listing);
        assert_eq!(rows[0].revision, "");

        let added = add_new_rows(
            &mut rows,
            &[Found {
                name: "a.txt".to_string(),
                is_dir: false,
                revision: "1.2".to_string(),
                timestamp: "2026-11-22 10:04:11".to_string(),
                options: "-kb".to_string(),
            }],
        );

        assert_eq!(added, 0, "the name was already in the list");
        assert_eq!(rows[0].revision, "1.2");
        assert_eq!(rows[0].options, "-kb");
        assert_eq!(rows[0].timestamp, "2026-11-22 10:04:11");
        assert!(rows[0].binary);
    }

    #[test]
    fn names_found_by_the_parser_can_be_added_to_rows_as_they_arrive() {
        let mut rows = vec![row("local.txt", false)];
        let found = vec![
            Found {
                name: "local.txt".to_string(),
                is_dir: false,
                ..Default::default()
            },
            Found {
                name: "server.txt".to_string(),
                is_dir: false,
                ..Default::default()
            },
            Found {
                name: "more".to_string(),
                is_dir: true,
                ..Default::default()
            },
        ];

        let added = add_new_rows(&mut rows, &found);

        assert_eq!(added, 2);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1].name, "server.txt");
        assert_eq!(rows[1].origin, Origin::Remote);
        assert_eq!(rows[1].state, State::Remote);
        assert!(rows[2].is_dir);
        assert_eq!(rows[2].origin, Origin::Remote);
    }

    #[test]
    fn update_dry_run_lines_name_the_direct_subfolders() {
        let lines = vec![
            "U CRM下一代.txt".to_string(),
            "cvs update: Updating .".to_string(),
            "cvs update: New directory `Controlled' -- ignored".to_string(),
            "cvs update: New directory `Develop' -- ignored".to_string(),
            "New directory `营销中心' -- ignored".to_string(),
            "cvs update: New directory `Controlled/sub' -- ignored".to_string(),
            "cvs update: New directory `CVS' -- ignored".to_string(),
            "cvs update: New directory `Attic' -- ignored".to_string(),
            "cvs update: New directory `Controlled' -- ignored".to_string(),
            "cvs update: warning: old.txt was lost".to_string(),
        ];

        assert_eq!(
            parse_update_dirs(&lines),
            vec![
                "Controlled".to_string(),
                "Develop".to_string(),
                "营销中心".to_string()
            ],
            "only unique direct folder names are kept"
        );
    }
}
