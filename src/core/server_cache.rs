//! The repository-name cache kept between runs of the window.
//!
//! Each folder's names are kept as one compact listing under that folder's key. The file is
//! plain TOML under `%LOCALAPPDATA%\CVSDesk\server-names.toml`; a folder whose entry is less
//! than an hour old is reused without asking the server, an older one is shown first and
//! checked in the background, and anything older than a week is forgotten.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::remote::{FileDetail, Listing};

/// How long a complete listing may be reused without asking the server again.
pub const FRESH_SECONDS: u64 = 60 * 60;
/// The oldest listing still worth showing. Past this, a folder starts from nothing.
pub const MAX_AGE_SECONDS: u64 = 7 * 24 * 60 * 60;
/// The most names the whole cache may hold, so a week of browsing stays small.
pub const MAX_NAMES: usize = 200_000;
/// The most folders the cache may hold, including folders with no names.
pub const MAX_ENTRIES: usize = 8_192;

const VERSION: i64 = 1;
const FILE_NAME: &str = "server-names.toml";

/// One cached folder listing.
#[derive(Clone, Debug)]
pub struct Entry {
    pub listing: Listing,
    /// True when a scan has walked the folder and its subfolders, so its folder list is
    /// known. A later files-only read keeps this flag and the folders it already found.
    pub complete: bool,
    /// When the server was read, in Unix seconds.
    pub checked: u64,
    /// The scan number, so a scan that started earlier cannot replace a newer result.
    pub seq: u64,
}

impl Entry {
    /// How long ago the server was read. A clock that moved backwards counts as zero.
    pub fn age(&self, now: u64) -> u64 {
        now.saturating_sub(self.checked)
    }

    /// True when the listing may be used without a background check.
    pub fn is_fresh(&self, now: u64) -> bool {
        self.age(now) <= FRESH_SECONDS
    }

    /// True when the listing is young enough to show at all.
    pub fn is_usable(&self, now: u64) -> bool {
        self.age(now) <= MAX_AGE_SECONDS
    }
}

/// The key of one repository folder: one CVS root and one repository path.
pub fn key(root: &str, repository: &str) -> String {
    format!("{}\n{}", root.trim(), repository.trim())
}

/// The cache file. `%LOCALAPPDATA%` is writable for the user and does not travel with the
/// program, which a file beside the executable cannot promise.
pub fn cache_file() -> PathBuf {
    crate::diag::data_dir().join(FILE_NAME)
}

/// The current time in Unix seconds, the clock every entry is stamped with.
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}

/// Every cached folder, in least-recently-used order.
pub struct Cache {
    entries: HashMap<String, Arc<Entry>>,
    order: VecDeque<String>,
    names: usize,
    max_names: usize,
    max_entries: usize,
    dirty: bool,
}

impl Default for Cache {
    fn default() -> Self {
        Self::with_limits(MAX_NAMES, MAX_ENTRIES)
    }
}

impl Cache {
    /// A cache with explicit limits, so tests can fill it without 200,000 names.
    pub fn with_limits(max_names: usize, max_entries: usize) -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            names: 0,
            max_names,
            max_entries,
            dirty: false,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// True when the in-memory cache differs from what the last save wrote.
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// One folder's entry, marked as the most recently used.
    pub fn get(&mut self, key: &str) -> Option<Arc<Entry>> {
        let entry = self.entries.get(key)?.clone();
        self.touch(key);
        Some(entry)
    }

    /// One folder's entry without changing the reuse order. Used for the tooltip, which is
    /// drawn on every frame.
    pub fn peek(&self, key: &str) -> Option<Arc<Entry>> {
        self.entries.get(key).cloned()
    }

    fn touch(&mut self, key: &str) {
        if let Some(at) = self.order.iter().position(|old| old == key) {
            if let Some(old) = self.order.remove(at) {
                self.order.push_back(old);
            }
        } else {
            self.order.push_back(key.to_string());
        }
    }

    fn count(listing: &Listing) -> usize {
        listing.files.len() + listing.dirs.len()
    }

    fn store(&mut self, key: String, entry: Entry, protect: Option<&str>) {
        let names = Self::count(&entry.listing);
        if let Some(old) = self.entries.insert(key.clone(), Arc::new(entry)) {
            self.names -= Self::count(&old.listing);
        }
        self.touch(&key);
        self.names += names;
        self.dirty = true;
        self.evict(protect);
    }

    /// Drop the least recently used folders until the two budgets hold. The folder the
    /// window is reading stays even when it is the only thing keeping the cache over.
    fn evict(&mut self, protect: Option<&str>) {
        while self.names > self.max_names || self.entries.len() > self.max_entries {
            let Some(old) = self.order.pop_front() else {
                break;
            };
            if Some(old.as_str()) == protect {
                self.order.push_back(old);
                if self.order.len() <= 1 {
                    break;
                }
                continue;
            }
            if let Some(entry) = self.entries.remove(&old) {
                self.names -= Self::count(&entry.listing);
            }
        }
    }

    /// Keep a finished scan. A scan that started earlier than the stored one is refused,
    /// so a slow background reply cannot replace a newer listing.
    pub fn put_complete(
        &mut self,
        key: String,
        listing: Listing,
        checked: u64,
        seq: u64,
        protect: Option<&str>,
    ) -> bool {
        if self.entries.get(&key).is_some_and(|old| old.seq > seq) {
            return false;
        }
        if Self::count(&listing) > self.max_names {
            return false;
        }
        self.store(
            key,
            Entry {
                listing,
                complete: true,
                checked,
                seq,
            },
            protect,
        );
        true
    }

    /// Keep the names a stopped scan found so far. A partial listing never replaces a
    /// complete one and never removes a name.
    pub fn put_partial(&mut self, key: String, listing: Listing, checked: u64, seq: u64) -> bool {
        let (listing, seq) = match self.entries.get(&key) {
            Some(old) if old.complete => return false,
            Some(old) => (union(&old.listing, &listing), old.seq.max(seq)),
            None => (listing, seq),
        };
        if Self::count(&listing) > self.max_names {
            return false;
        }
        self.store(
            key,
            Entry {
                listing,
                complete: false,
                checked,
                seq,
            },
            None,
        );
        true
    }

    /// Keep the files of a folder read that did not look below it. The folders already
    /// known stay, and a folder whose folders were read before stays complete. Returns the
    /// entry now stored, or `None` when a newer scan already answered or the budget is
    /// exceeded.
    pub fn put_files(
        &mut self,
        key: String,
        listing: Listing,
        checked: u64,
        seq: u64,
    ) -> Option<Arc<Entry>> {
        let old = self.entries.get(&key).cloned();
        if old.as_ref().is_some_and(|entry| entry.seq > seq) {
            return None;
        }
        let dirs = old
            .as_ref()
            .map(|entry| entry.listing.dirs.clone())
            .unwrap_or_default();
        let listing = Listing {
            dirs,
            detailed: true,
            ..listing
        };
        if Self::count(&listing) > self.max_names {
            return None;
        }
        self.store(
            key.clone(),
            Entry {
                listing,
                complete: old.as_ref().is_some_and(|entry| entry.complete),
                checked,
                seq,
            },
            Some(&key),
        );
        self.entries.get(&key).cloned()
    }

    pub fn remove(&mut self, key: &str) -> bool {
        let Some(entry) = self.entries.remove(key) else {
            return false;
        };
        self.names -= Self::count(&entry.listing);
        if let Some(at) = self.order.iter().position(|old| old == key) {
            self.order.remove(at);
        }
        self.dirty = true;
        true
    }

    /// Forget one repository folder and every folder below it. Used by Refresh, which
    /// must not let a stale child answer for the new scan.
    pub fn forget_subtree(&mut self, root: &str, repository: &str) -> usize {
        let exact = key(root, repository);
        let prefix = format!(
            "{}\n{}/",
            root.trim(),
            repository.trim().trim_end_matches('/')
        );
        let keys: Vec<String> = self
            .entries
            .keys()
            .filter(|old| **old == exact || old.starts_with(&prefix))
            .cloned()
            .collect();
        let mut removed = 0;
        for old in keys {
            if self.remove(&old) {
                removed += 1;
            }
        }
        removed
    }

    /// After a complete scan of `repository`, drop cached folders below it that the server
    /// no longer reported. `keep` holds the absolute repository paths the scan found. A
    /// child whose own result is newer than `seq` stays: an older scan must not delete it.
    pub fn retain_descendants(
        &mut self,
        root: &str,
        repository: &str,
        keep: &HashSet<String>,
        seq: u64,
    ) -> usize {
        let exact = key(root, repository);
        let prefix = format!(
            "{}\n{}/",
            root.trim(),
            repository.trim().trim_end_matches('/')
        );
        let mut stale = Vec::new();
        for (old, entry) in &self.entries {
            if *old == exact || !old.starts_with(&prefix) || entry.seq > seq {
                continue;
            }
            let found = old.split_once('\n').map(|(_, path)| path).unwrap_or("");
            if !keep.contains(found) {
                stale.push(old.clone());
            }
        }
        let mut removed = 0;
        for old in stale {
            if self.remove(&old) {
                removed += 1;
            }
        }
        removed
    }

    /// Drop entries older than the reuse window, so the file does not grow forever.
    pub fn prune_expired(&mut self, now: u64) -> usize {
        let stale: Vec<String> = self
            .entries
            .iter()
            .filter(|(_, entry)| !entry.is_usable(now))
            .map(|(key, _)| key.clone())
            .collect();
        let mut removed = 0;
        for old in stale {
            if self.remove(&old) {
                removed += 1;
            }
        }
        removed
    }

    /// Read the cache file. A missing, corrupt, or older-format file starts empty; the
    /// cache must never stop the window from opening.
    pub fn load(path: &Path, now: u64) -> Cache {
        let mut cache = Cache::default();
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return cache,
            Err(error) => {
                log::warn!(
                    target: "cvsdesk::server-cache",
                    "phase=load result=error {}",
                    crate::diag::io_error(&error)
                );
                return cache;
            }
        };
        let table: toml::Table = match text.parse() {
            Ok(table) => table,
            Err(_) => {
                log::warn!(
                    target: "cvsdesk::server-cache",
                    "phase=load result=not-toml"
                );
                return cache;
            }
        };
        if table.get("version").and_then(toml::Value::as_integer) != Some(VERSION) {
            log::warn!(
                target: "cvsdesk::server-cache",
                "phase=load result=unknown-version"
            );
            return cache;
        }
        let Some(folders) = table.get("folder").and_then(toml::Value::as_array) else {
            cache.dirty = false;
            return cache;
        };
        let mut expired = 0;
        let mut invalid = 0;
        for value in folders {
            let Some(folder) = value.as_table() else {
                invalid += 1;
                continue;
            };
            let root = folder
                .get("root")
                .and_then(toml::Value::as_str)
                .unwrap_or("");
            let repository = folder
                .get("repository")
                .and_then(toml::Value::as_str)
                .unwrap_or("");
            if root.trim().is_empty() || repository.trim().is_empty() {
                invalid += 1;
                continue;
            }
            let checked = folder
                .get("checked")
                .and_then(toml::Value::as_integer)
                .and_then(|value| u64::try_from(value).ok())
                .unwrap_or(0);
            let entry = Entry {
                listing: Listing {
                    dirs: string_list(folder.get("dirs")),
                    files: string_list(folder.get("files")),
                    details: detail_list(folder.get("details")),
                    detailed: folder
                        .get("detailed")
                        .and_then(toml::Value::as_bool)
                        .unwrap_or(false),
                },
                complete: folder
                    .get("complete")
                    .and_then(toml::Value::as_bool)
                    .unwrap_or(false),
                checked,
                seq: 0,
            };
            if !entry.is_usable(now) {
                expired += 1;
                continue;
            }
            let key = key(root, repository);
            if cache
                .entries
                .get(&key)
                .is_some_and(|old| old.checked >= entry.checked)
            {
                continue;
            }
            cache.store(key, entry, None);
        }
        cache.dirty = false;
        log::info!(
            target: "cvsdesk::server-cache",
            "phase=load entries={} names={} expired={} invalid={}",
            cache.entries.len(),
            cache.names,
            expired,
            invalid
        );
        cache
    }

    /// Write the cache beside the settings, through a temporary file so a crash cannot
    /// leave half a TOML file behind.
    pub fn save(&mut self, path: &Path) -> std::io::Result<()> {
        let mut table = toml::Table::new();
        table.insert("version".into(), toml::Value::Integer(VERSION));
        let mut keys: Vec<&String> = self.entries.keys().collect();
        keys.sort();
        let mut folders = Vec::with_capacity(keys.len());
        for key in keys {
            let entry = &self.entries[key];
            let (root, repository) = key.split_once('\n').unwrap_or((key.as_str(), ""));
            let mut folder = toml::Table::new();
            folder.insert("root".into(), toml::Value::String(root.to_string()));
            folder.insert(
                "repository".into(),
                toml::Value::String(repository.to_string()),
            );
            folder.insert(
                "checked".into(),
                toml::Value::Integer(i64::try_from(entry.checked).unwrap_or(i64::MAX)),
            );
            folder.insert("complete".into(), toml::Value::Boolean(entry.complete));
            folder.insert(
                "detailed".into(),
                toml::Value::Boolean(entry.listing.detailed),
            );
            folder.insert("dirs".into(), string_array(&entry.listing.dirs));
            folder.insert("files".into(), string_array(&entry.listing.files));
            folder.insert("details".into(), detail_array(&entry.listing.details));
            folders.push(toml::Value::Table(folder));
        }
        table.insert("folder".into(), toml::Value::Array(folders));
        let mut text = String::from("# CVS Desk server name cache. TOML.\n\n");
        text.push_str(&toml::to_string(&table).unwrap_or_default());
        if !text.ends_with('\n') {
            text.push('\n');
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let temp = path.with_extension("toml.tmp");
        std::fs::write(&temp, &text)?;
        std::fs::rename(&temp, path)?;
        self.dirty = false;
        log::info!(
            target: "cvsdesk::server-cache",
            "phase=save entries={} names={} bytes={}",
            self.entries.len(),
            self.names,
            text.len()
        );
        Ok(())
    }
}

fn union(old: &Listing, new: &Listing) -> Listing {
    let mut seen: HashSet<String> = old
        .dirs
        .iter()
        .chain(old.files.iter())
        .map(|name| name.to_lowercase())
        .collect();
    let mut dirs = old.dirs.clone();
    for name in &new.dirs {
        if seen.insert(name.to_lowercase()) {
            dirs.push(name.clone());
        }
    }
    let mut files = old.files.clone();
    for name in &new.files {
        if seen.insert(name.to_lowercase()) {
            files.push(name.clone());
        }
    }
    let mut details: BTreeMap<String, FileDetail> = old
        .details
        .iter()
        .cloned()
        .map(|detail| (detail.name.to_lowercase(), detail))
        .collect();
    for detail in &new.details {
        details.insert(detail.name.to_lowercase(), detail.clone());
    }
    Listing {
        dirs,
        files,
        details: details.into_values().collect(),
        detailed: old.detailed || new.detailed,
    }
}

fn detail_list(value: Option<&toml::Value>) -> Vec<FileDetail> {
    value
        .and_then(toml::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let table = item.as_table()?;
                    let name = table.get("name")?.as_str()?.to_string();
                    Some(FileDetail {
                        name,
                        revision: table
                            .get("revision")
                            .and_then(toml::Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        timestamp: table
                            .get("timestamp")
                            .and_then(toml::Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        options: table
                            .get("options")
                            .and_then(toml::Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn detail_array(details: &[FileDetail]) -> toml::Value {
    toml::Value::Array(
        details
            .iter()
            .map(|detail| {
                let mut table = toml::Table::new();
                table.insert("name".into(), toml::Value::String(detail.name.clone()));
                table.insert(
                    "revision".into(),
                    toml::Value::String(detail.revision.clone()),
                );
                table.insert(
                    "timestamp".into(),
                    toml::Value::String(detail.timestamp.clone()),
                );
                table.insert(
                    "options".into(),
                    toml::Value::String(detail.options.clone()),
                );
                toml::Value::Table(table)
            })
            .collect(),
    )
}

fn string_list(value: Option<&toml::Value>) -> Vec<String> {
    value
        .and_then(toml::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(toml::Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn string_array(values: &[String]) -> toml::Value {
    toml::Value::Array(
        values
            .iter()
            .map(|value| toml::Value::String(value.clone()))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listing(files: &[&str], dirs: &[&str]) -> Listing {
        Listing {
            files: files.iter().map(|name| name.to_string()).collect(),
            dirs: dirs.iter().map(|name| name.to_string()).collect(),
            details: Vec::new(),
            detailed: false,
        }
    }

    fn temp_file(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cvsdesk-server-cache-{}-{}",
            std::process::id(),
            name
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(FILE_NAME)
    }

    const NOW: u64 = 1_700_000_000;

    #[test]
    fn a_listing_is_fresh_for_an_hour_and_usable_for_a_week() {
        let mut cache = Cache::default();
        let k = key(":pserver:ann@host:/repo", "sampleproj/docs");

        cache.put_complete(
            k.clone(),
            listing(&["a.txt"], &[]),
            NOW - FRESH_SECONDS,
            1,
            None,
        );
        let entry = cache.get(&k).expect("the entry was just stored");
        assert!(entry.is_fresh(NOW));
        assert!(entry.is_usable(NOW));

        cache.put_complete(
            k.clone(),
            listing(&["a.txt"], &[]),
            NOW - FRESH_SECONDS - 1,
            2,
            None,
        );
        let entry = cache.get(&k).expect("the entry was just stored");
        assert!(!entry.is_fresh(NOW));
        assert!(entry.is_usable(NOW));

        cache.put_complete(
            k.clone(),
            listing(&["a.txt"], &[]),
            NOW - MAX_AGE_SECONDS - 1,
            3,
            None,
        );
        let entry = cache.get(&k).expect("the entry was just stored");
        assert!(!entry.is_usable(NOW));
    }

    #[test]
    fn a_partial_scan_keeps_the_names_already_known() {
        let mut cache = Cache::default();
        let k = key("root", "repo");

        cache.put_partial(k.clone(), listing(&["a.txt"], &["one"]), NOW, 1);
        cache.put_partial(k.clone(), listing(&["b.txt", "A.TXT"], &["two"]), NOW, 2);

        let entry = cache.get(&k).expect("the partial entry was stored");
        assert!(!entry.complete);
        assert_eq!(entry.listing.files, vec!["a.txt", "b.txt"]);
        assert_eq!(entry.listing.dirs, vec!["one", "two"]);
    }

    #[test]
    fn a_complete_scan_replaces_a_partial_one() {
        let mut cache = Cache::default();
        let k = key("root", "repo");

        cache.put_partial(k.clone(), listing(&["gone.txt"], &["Old"]), NOW, 1);
        cache.put_complete(k.clone(), listing(&["kept.txt"], &["New"]), NOW, 2, None);

        let entry = cache.get(&k).expect("the entry was stored");
        assert!(entry.complete);
        assert_eq!(entry.listing.files, vec!["kept.txt"]);
        assert_eq!(entry.listing.dirs, vec!["New"]);
    }

    #[test]
    fn a_partial_scan_does_not_downgrade_a_complete_listing() {
        let mut cache = Cache::default();
        let k = key("root", "repo");

        cache.put_complete(k.clone(), listing(&["kept.txt"], &[]), NOW, 2, None);
        cache.put_partial(k.clone(), listing(&["extra.txt"], &[]), NOW, 3);

        let entry = cache.get(&k).expect("the entry was stored");
        assert!(entry.complete);
        assert_eq!(entry.listing.files, vec!["kept.txt"]);
    }

    #[test]
    fn a_file_only_scan_keeps_the_folders_a_complete_entry_knew() {
        let mut cache = Cache::default();
        let k = key("root", "repo");

        cache.put_complete(k.clone(), listing(&["old.txt"], &["sub"]), NOW, 1, None);
        let entry = cache
            .put_files(k.clone(), listing(&["new.txt"], &[]), NOW + 1, 2)
            .expect("the files were stored");

        assert!(
            entry.complete,
            "the folders were read before and are still known"
        );
        assert_eq!(entry.listing.files, vec!["new.txt"]);
        assert_eq!(entry.listing.dirs, vec!["sub"]);
    }

    #[test]
    fn a_file_only_scan_keeps_a_partial_entry_partial_and_keeps_its_folders() {
        let mut cache = Cache::default();
        let k = key("root", "repo");

        cache.put_partial(k.clone(), listing(&["old.txt"], &["sub"]), NOW, 1);
        let entry = cache
            .put_files(k.clone(), listing(&["new.txt"], &[]), NOW + 1, 2)
            .expect("the files were stored");

        assert!(!entry.complete);
        assert_eq!(entry.listing.files, vec!["new.txt"]);
        assert_eq!(entry.listing.dirs, vec!["sub"]);
    }

    #[test]
    fn a_file_only_scan_does_not_replace_a_newer_result() {
        let mut cache = Cache::default();
        let k = key("root", "repo");

        cache.put_complete(k.clone(), listing(&["new.txt"], &[]), NOW, 5, None);
        assert!(cache
            .put_files(k.clone(), listing(&["old.txt"], &[]), NOW, 4)
            .is_none());

        let entry = cache.get(&k).expect("the entry was stored");
        assert_eq!(entry.listing.files, vec!["new.txt"]);
    }

    #[test]
    fn an_older_scan_does_not_replace_a_newer_result() {
        let mut cache = Cache::default();
        let k = key("root", "repo");

        cache.put_complete(k.clone(), listing(&["new.txt"], &[]), NOW, 5, None);
        cache.put_complete(k.clone(), listing(&["old.txt"], &[]), NOW, 4, None);

        let entry = cache.get(&k).expect("the entry was stored");
        assert_eq!(entry.listing.files, vec!["new.txt"]);
    }

    #[test]
    fn the_least_recently_used_folder_is_dropped_when_the_budget_is_full() {
        let mut cache = Cache::with_limits(5, 10);
        let (a, b) = (key("root", "a"), key("root", "b"));

        cache.put_complete(a.clone(), listing(&["1", "2", "3"], &[]), NOW, 1, None);
        cache.put_complete(b.clone(), listing(&["4", "5", "6"], &[]), NOW, 2, None);

        assert!(cache.get(&a).is_none(), "the older folder was dropped");
        assert!(cache.get(&b).is_some());
    }

    #[test]
    fn the_folder_being_read_is_not_dropped_to_make_room() {
        let mut cache = Cache::with_limits(5, 10);
        let (a, b) = (key("root", "a"), key("root", "b"));

        cache.put_complete(a.clone(), listing(&["1", "2", "3"], &[]), NOW, 1, None);
        cache.put_complete(b.clone(), listing(&["4", "5", "6"], &[]), NOW, 2, Some(&a));

        assert!(cache.get(&a).is_some(), "the protected folder stays");
        assert!(cache.get(&b).is_none(), "the newest folder could not fit");
    }

    #[test]
    fn forgetting_a_folder_also_forgets_the_folders_below_it() {
        let mut cache = Cache::default();
        let root = ":pserver:ann@host:/repo";

        for repository in [
            "sampleproj",
            "sampleproj/docs",
            "sampleproj/docs/sub",
            "sampleproj2",
        ] {
            cache.put_complete(
                key(root, repository),
                listing(&["a.txt"], &[]),
                NOW,
                1,
                None,
            );
        }

        let removed = cache.forget_subtree(root, "sampleproj/docs");

        assert_eq!(removed, 2);
        assert!(cache.get(&key(root, "sampleproj/docs")).is_none());
        assert!(cache.get(&key(root, "sampleproj/docs/sub")).is_none());
        assert!(cache.get(&key(root, "sampleproj")).is_some());
        assert!(cache.get(&key(root, "sampleproj2")).is_some());
    }

    #[test]
    fn a_complete_scan_drops_folders_the_server_no_longer_reports() {
        let mut cache = Cache::default();
        let root = ":pserver:ann@host:/repo";

        for repository in [
            "sampleproj",
            "sampleproj/docs",
            "sampleproj/docs/sub",
            "sampleproj/docs/child",
        ] {
            cache.put_complete(
                key(root, repository),
                listing(&["a.txt"], &[]),
                NOW,
                1,
                None,
            );
        }

        let keep: HashSet<String> = ["sampleproj/docs", "sampleproj/docs/sub"]
            .iter()
            .map(|path| path.to_string())
            .collect();
        let removed = cache.retain_descendants(root, "sampleproj/docs", &keep, 2);

        assert_eq!(removed, 1);
        assert!(cache.get(&key(root, "sampleproj/docs/sub")).is_some());
        assert!(cache.get(&key(root, "sampleproj/docs/child")).is_none());
        assert!(cache.get(&key(root, "sampleproj/docs")).is_some());
        assert!(cache.get(&key(root, "sampleproj")).is_some());
    }

    #[test]
    fn an_older_scan_does_not_delete_a_newer_child() {
        let mut cache = Cache::default();
        let root = ":pserver:ann@host:/repo";
        let newer = key(root, "sampleproj/docs/child");

        cache.put_complete(newer.clone(), listing(&["kept.txt"], &[]), NOW, 5, None);
        let keep: HashSet<String> = ["sampleproj/docs", "sampleproj/docs/sub"]
            .iter()
            .map(|path| path.to_string())
            .collect();

        let removed = cache.retain_descendants(root, "sampleproj/docs", &keep, 3);

        assert_eq!(removed, 0);
        assert!(cache.get(&newer).is_some());
    }

    #[test]
    fn expired_entries_are_dropped_before_a_save() {
        let mut cache = Cache::default();
        let root = "root";

        cache.put_complete(
            key(root, "old"),
            listing(&["a.txt"], &[]),
            NOW - MAX_AGE_SECONDS - 1,
            1,
            None,
        );
        cache.put_complete(key(root, "new"), listing(&["b.txt"], &[]), NOW, 1, None);

        assert_eq!(cache.prune_expired(NOW), 1);
        assert!(cache.get(&key(root, "old")).is_none());
        assert!(cache.get(&key(root, "new")).is_some());
    }

    #[test]
    fn a_saved_cache_loads_back_with_the_same_listings() {
        let path = temp_file("roundtrip");
        let root = ":pserver:ann@host:/repo";
        let mut cache = Cache::default();
        cache.put_complete(
            key(root, "sampleproj/docs"),
            listing(&["说明.txt"], &["database", "sub"]),
            NOW,
            1,
            None,
        );

        cache.save(&path).expect("the cache is written");
        assert!(!cache.is_dirty());

        let mut loaded = Cache::load(&path, NOW + 100);
        let entry = loaded
            .get(&key(root, "sampleproj/docs"))
            .expect("the folder was saved");

        assert!(entry.complete);
        assert_eq!(entry.listing.files, vec!["说明.txt"]);
        assert_eq!(entry.listing.dirs, vec!["database", "sub"]);
        assert!(!loaded.is_dirty());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_saved_listing_keeps_revision_details() {
        let path = temp_file("details");
        let root = ":pserver:ann@host:/repo";
        let mut cache = Cache::default();
        let mut entry = listing(&["a.txt"], &[]);
        entry.detailed = true;
        entry.details = vec![FileDetail {
            name: "a.txt".to_string(),
            revision: "1.2".to_string(),
            timestamp: "2026-11-22 10:04:11".to_string(),
            options: "-kb".to_string(),
        }];
        cache.put_complete(key(root, "sampleproj/docs"), entry, NOW, 1, None);
        cache.save(&path).expect("the cache is written");

        let mut loaded = Cache::load(&path, NOW + 1);
        let entry = loaded
            .get(&key(root, "sampleproj/docs"))
            .expect("the folder was saved");

        assert!(entry.listing.detailed);
        assert_eq!(entry.listing.files, vec!["a.txt"]);
        assert_eq!(
            entry.listing.details,
            vec![FileDetail {
                name: "a.txt".to_string(),
                revision: "1.2".to_string(),
                timestamp: "2026-11-22 10:04:11".to_string(),
                options: "-kb".to_string(),
            }]
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_file_only_scan_is_marked_detailed() {
        let mut cache = Cache::default();
        let k = key("root", "repo");

        let entry = cache
            .put_files(k, listing(&["new.txt"], &[]), NOW, 1)
            .expect("the files were stored");

        assert!(entry.listing.detailed);
    }

    #[test]
    fn the_saved_file_names_its_fields_and_version() {
        let path = temp_file("fields");
        let root = ":pserver:ann@host:/repo";
        let mut cache = Cache::default();
        cache.put_partial(
            key(root, "sampleproj"),
            listing(&["a.txt"], &["docs"]),
            NOW,
            1,
        );
        cache.save(&path).expect("the cache is written");

        let text = std::fs::read_to_string(&path).expect("the cache file");
        let table: toml::Table = text.parse().expect("the cache is TOML");
        assert_eq!(
            table.get("version").and_then(toml::Value::as_integer),
            Some(1)
        );
        let folders = table
            .get("folder")
            .and_then(toml::Value::as_array)
            .expect("the folders");
        assert_eq!(folders.len(), 1);
        let folder = folders[0].as_table().expect("a folder table");
        assert_eq!(folder.get("root").and_then(toml::Value::as_str), Some(root));
        assert_eq!(
            folder.get("repository").and_then(toml::Value::as_str),
            Some("sampleproj")
        );
        assert_eq!(
            folder.get("complete").and_then(toml::Value::as_bool),
            Some(false)
        );
        assert_eq!(
            folder.get("checked").and_then(toml::Value::as_integer),
            Some(NOW as i64)
        );
        assert_eq!(
            folder
                .get("dirs")
                .and_then(toml::Value::as_array)
                .map(|items| items.len()),
            Some(1)
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_missing_file_starts_an_empty_cache() {
        let path = temp_file("missing").with_file_name("not-there.toml");
        let cache = Cache::load(&path, NOW);
        assert!(cache.is_empty());
        assert!(!cache.is_dirty());
    }

    #[test]
    fn a_corrupt_file_starts_an_empty_cache() {
        let path = temp_file("corrupt");
        std::fs::write(&path, "this is not TOML [").unwrap();
        let cache = Cache::load(&path, NOW);
        assert!(cache.is_empty());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_listing_older_than_a_week_is_dropped_on_load() {
        let path = temp_file("expired");
        let root = "root";
        let mut cache = Cache::default();
        cache.put_complete(
            key(root, "old"),
            listing(&["a.txt"], &[]),
            NOW - MAX_AGE_SECONDS - 1,
            1,
            None,
        );
        cache.put_complete(key(root, "new"), listing(&["b.txt"], &[]), NOW, 1, None);
        cache.save(&path).expect("the cache is written");

        let mut loaded = Cache::load(&path, NOW);
        assert!(loaded.get(&key(root, "old")).is_none());
        assert!(loaded.get(&key(root, "new")).is_some());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn the_cache_file_lives_in_the_program_data_folder() {
        assert_eq!(cache_file(), crate::diag::data_dir().join(FILE_NAME));
    }
}
