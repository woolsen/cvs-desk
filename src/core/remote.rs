//! The names a repository holds, read from `cvs rlog -R`.
//!
//! `rlog -R` prints the repository's RCS file names and nothing else. It does not send a
//! file's contents, which is what lets the file list show names that are only on the server.
//! Directories are announced by the server's own `cvs rlog: Logging <path>` lines.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use crate::entries::{Origin, Row, State};

/// The direct files and immediate child folders of one repository folder.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listing {
    pub dirs: Vec<String>,
    pub files: Vec<String>,
}

/// Everything one `rlog -R` read told us about a folder and the folders below it.
///
/// `rlog` without `-l` walks the whole subtree and prints a `Logging` line for every
/// folder, so the requested folder's listing and its children's listings arrive in the
/// same reply. Keeping all of them means opening a child folder does not need another
/// round trip.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scan {
    /// The requested folder itself.
    pub listing: Listing,
    /// Child folders, keyed by their path relative to the requested folder.
    pub folders: Vec<(String, Listing)>,
}

/// One direct child the parser has not reported before.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub name: String,
    pub is_dir: bool,
}

/// One folder inside a scan: its direct children and the names already seen.
struct Folder {
    dirs: BTreeSet<String>,
    files: BTreeSet<String>,
    seen: HashSet<String>,
}

impl Folder {
    fn new() -> Self {
        Self {
            dirs: BTreeSet::new(),
            files: BTreeSet::new(),
            seen: HashSet::new(),
        }
    }

    /// Remember one direct name. Returns true when the name is new to this folder.
    fn remember(&mut self, name: &str, is_dir: bool) -> bool {
        if !self.seen.insert(name.to_lowercase()) {
            return false;
        }
        if is_dir {
            self.dirs.insert(name.to_string());
        } else {
            self.files.insert(name.to_string());
        }
        true
    }

    fn finish(self) -> Listing {
        Listing {
            dirs: self.dirs.into_iter().collect(),
            files: self.files.into_iter().collect(),
        }
    }
}

/// Reads the `rlog -R` lines one at a time.
///
/// It reports each direct child of the requested folder the first time it appears, so the
/// file list can fill while the reply is still arriving, and it remembers every folder
/// below the request for [`finish`](Self::finish).
pub struct Parser {
    requested: String,
    root: String,
    folders: BTreeMap<String, Folder>,
}

impl Parser {
    pub fn new(requested: &str, root_path: &str) -> Self {
        Self {
            requested: clean(requested),
            root: clean(root_path),
            folders: BTreeMap::new(),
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

        let path = line.strip_suffix(",v")?;
        let relative = relative_to(path, &self.requested, &self.root)?;
        self.record_file(&relative)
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
            .remember(name, true);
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
            })
        } else {
            None
        }
    }

    /// Record a file the server announced. Its name is a child of its own folder.
    fn record_file(&mut self, relative: &str) -> Option<Found> {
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
        let added = self
            .folders
            .entry(parent.clone())
            .or_insert_with(Folder::new)
            .remember(name, false);
        if parent.is_empty() && added {
            Some(Found {
                name: name.to_string(),
                is_dir: false,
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
                .remember(part, true);
            if !path.is_empty() {
                path.push('/');
            }
            path.push_str(part);
            self.folders.entry(path.clone()).or_insert_with(Folder::new);
        }
    }

    /// The complete scan seen so far: the requested folder and every folder below it.
    pub fn finish(self) -> Scan {
        let mut scan = Scan::default();
        for (path, folder) in self.folders {
            if path.is_empty() {
                scan.listing = folder.finish();
            } else {
                scan.folders.push((path, folder.finish()));
            }
        }
        scan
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

/// Read the output of `cvs rlog -R <requested>`.
///
/// `root_path` is the path part of `CVS/Root`; server file names are absolute and start
/// with it. When a server reports a different prefix (a chroot or a proxy), the requested
/// folder is used as the fallback anchor.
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
    let found: Vec<Found> = listing
        .files
        .iter()
        .map(|name| Found {
            name: name.clone(),
            is_dir: false,
        })
        .chain(listing.dirs.iter().map(|name| Found {
            name: name.clone(),
            is_dir: true,
        }))
        .collect();
    add_new_rows(&mut rows, &found);
    rows
}

/// Add names the list does not already know. Local rows win: a name that is present in
/// any case is not offered twice. Returns how many rows were added.
pub fn add_new_rows(rows: &mut Vec<Row>, found: &[Found]) -> usize {
    let mut known: HashSet<String> = rows.iter().map(|row| row.name.to_lowercase()).collect();
    let mut added = 0;
    for name in found {
        if known.insert(name.name.to_lowercase()) {
            rows.push(remote_row(&name.name, name.is_dir));
            added += 1;
        }
    }
    added
}

fn remote_row(name: &str, is_dir: bool) -> Row {
    Row {
        name: name.to_string(),
        is_dir,
        state: State::Remote,
        origin: Origin::Remote,
        revision: String::new(),
        tag: String::new(),
        options: String::new(),
        timestamp: String::new(),
        binary: false,
        unicode: false,
    }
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
        let hld = folder(&scan, "sub");
        assert_eq!(hld.files, vec!["doc.txt"]);
        assert_eq!(hld.dirs, vec!["child"]);
        let review = folder(&scan, "sub/child");
        assert_eq!(review.files, vec!["notes.txt"]);
        assert!(review.dirs.is_empty());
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

        let hld = folder(&scan, "sub");
        assert_eq!(hld.files, vec!["kept.txt"]);
        assert!(hld.dirs.is_empty());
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
        };
        let second = Listing {
            files: vec!["c.txt".to_string()],
            dirs: Vec::new(),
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
    fn names_found_by_the_parser_can_be_added_to_rows_as_they_arrive() {
        let mut rows = vec![row("local.txt", false)];
        let found = vec![
            Found {
                name: "local.txt".to_string(),
                is_dir: false,
            },
            Found {
                name: "server.txt".to_string(),
                is_dir: false,
            },
            Found {
                name: "more".to_string(),
                is_dir: true,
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
}
