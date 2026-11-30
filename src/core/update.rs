//! Checking GitHub for a newer release, and putting the two programs it ships in place.
//!
//! The window asks only when the user picks Help > Check for Updates, so nothing here runs
//! on its own. The rules are kept apart from the network and the window: the reply is
//! read, checked and unpacked by functions that take bytes and a folder, which is what
//! lets every case be tested without a server.

use std::path::{Path, PathBuf};

/// Where the latest release is announced. GitHub answers with a redirect to the release's
/// page, which is why the API is not used: its unauthenticated quota (60 requests an hour
/// per address) is shared by everyone behind one office router.
pub const RELEASE_LATEST: &str = "https://github.com/woolsen/cvs-desk/releases/latest";

/// The page a reader can open when the program cannot update itself.
pub const RELEASE_PAGE: &str = "https://github.com/woolsen/cvs-desk/releases/latest";

/// Where a release's files are served from.
pub const DOWNLOAD_BASE: &str = "https://github.com/woolsen/cvs-desk/releases/download";

/// The window program this repository builds, and the command-line client beside it.
pub const DESK_EXE: &str = "cvsdesk.exe";
pub const CVS_EXE: &str = "cvs.exe";

/// What an update leaves behind for one start: the replaced image, and the copy that was
/// half written when a start found it.
const OLD: &str = ".old";
const STAGED: &str = ".new";

/// The largest program a release archive may hold. Both programs together are far below
/// this; the limit only stops a malformed archive from being read into memory.
const MAX_EXE_BYTES: u64 = 256 * 1024 * 1024;

/// A version as `Cargo.toml` and a release tag write it: numbers, then an optional
/// pre-release marker. `0.2.0-beta.1` sorts before `0.2.0`.
#[derive(Clone, Debug)]
pub struct Version {
    numbers: Vec<u64>,
    pre: Option<String>,
}

/// What the reply from GitHub means for this program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Check {
    /// A newer release is there, with the addresses its package is read from.
    Newer(Release),
    /// This program is the latest release.
    Current,
}

/// One release: the version, the page a reader can open and the files the program may
/// download to install it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    pub tag: String,
    /// The release page in a browser.
    pub page: String,
    /// The portable package's name inside the release, as the checksum file spells it.
    pub package: String,
    /// The installer's name inside the release, as the checksum file spells it.
    pub setup_name: String,
    pub zip: String,
    pub setup: String,
    pub sums: String,
}

/// The two programs unpacked from a release archive, ready to be written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exes {
    pub desk: Vec<u8>,
    pub cvs: Vec<u8>,
}

impl Version {
    /// Read `v0.1.2` or `0.1.2`, with an optional `-pre` marker. Anything else is refused,
    /// so a tag this program does not understand can never be called newer.
    pub fn parse(text: &str) -> Option<Version> {
        let text = text.trim();
        let text = text.strip_prefix('v').unwrap_or(text);
        let (core, pre) = match text.split_once('-') {
            Some((core, pre)) => (core, Some(pre.to_string())),
            None => (text, None),
        };
        let numbers: Vec<u64> = core
            .split('.')
            .map(|part| part.parse().ok())
            .collect::<Option<_>>()?;
        if numbers.is_empty() || numbers.len() > 4 {
            return None;
        }
        if pre.as_deref().is_some_and(str::is_empty) {
            return None;
        }
        Some(Version { numbers, pre })
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let numbers: Vec<String> = self.numbers.iter().map(u64::to_string).collect();
        write!(f, "{}", numbers.join("."))?;
        if let Some(pre) = &self.pre {
            write!(f, "-{pre}")?;
        }
        Ok(())
    }
}

impl PartialEq for Version {
    fn eq(&self, other: &Self) -> bool {
        // `0.1` and `0.1.0` are the same version, the same way they are when ordered.
        self.cmp(other) == std::cmp::Ordering::Equal
    }
}

impl Eq for Version {}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        let length = self.numbers.len().max(other.numbers.len());
        for index in 0..length {
            let left = self.numbers.get(index).copied().unwrap_or(0);
            let right = other.numbers.get(index).copied().unwrap_or(0);
            match left.cmp(&right) {
                std::cmp::Ordering::Equal => {}
                order => return order,
            }
        }
        // The same numbers: a release is newer than any pre-release of it.
        match (&self.pre, &other.pre) {
            (None, None) => std::cmp::Ordering::Equal,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (Some(_), None) => std::cmp::Ordering::Less,
            (Some(left), Some(right)) => left.cmp(right),
        }
    }
}

/// Read GitHub's answer to [`RELEASE_LATEST`] and decide whether it is newer than
/// `current`. A redirect names the release page; a 404 means the repository has no
/// release yet.
pub fn release_from_redirect(
    status: u16,
    location: Option<&str>,
    current: &str,
) -> Result<Check, String> {
    let Some(location) = location else {
        return Err(match status {
            404 => "GitHub has no release yet".to_string(),
            code => format!("GitHub answered with status {code} instead of a release"),
        });
    };
    if !(300..400).contains(&status) {
        return Err(format!(
            "GitHub answered with status {status} instead of naming a release"
        ));
    }
    let tag = location
        .split("/releases/tag/")
        .nth(1)
        .map(|tail| tail.split(['?', '#']).next().unwrap_or(tail))
        .map(str::trim)
        .filter(|tag| !tag.is_empty() && !tag.contains('/'))
        .ok_or_else(|| format!("GitHub pointed at something that is not a release: {location}"))?;
    let version = Version::parse(tag).ok_or_else(|| format!("unexpected release tag: {tag}"))?;
    let current =
        Version::parse(current).ok_or_else(|| format!("unexpected version: {current}"))?;
    if version <= current {
        return Ok(Check::Current);
    }
    // The release workflow uploads `cvsdesk-v<version>-windows-x64.zip`, the matching
    // `...-setup.exe` and `SHA256SUMS.txt`, so the addresses follow from the tag.
    let package = package_name(&version);
    let setup_name = setup_name(&version);
    let base = format!("{DOWNLOAD_BASE}/{tag}");
    Ok(Check::Newer(Release {
        version,
        tag: tag.to_string(),
        page: location.to_string(),
        package: package.clone(),
        setup_name: setup_name.clone(),
        zip: format!("{base}/{package}"),
        setup: format!("{base}/{setup_name}"),
        sums: format!("{base}/SHA256SUMS.txt"),
    }))
}

/// The portable package's name the release workflow gives a version.
pub fn package_name(version: &Version) -> String {
    format!("cvsdesk-v{version}-windows-x64.zip")
}

/// The installer's name the release workflow gives a version.
pub fn setup_name(version: &Version) -> String {
    format!("cvsdesk-v{version}-windows-x64-setup.exe")
}

/// The lowercase hex SHA-256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write;
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(64);
    for byte in digest.iter() {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// The hash `sums` gives `file`, from a `sha256sum` file: `<hash>  <name>` or
/// `<hash> *<name>`. `None` when the file is not listed.
pub fn hash_for(sums: &str, file: &str) -> Option<String> {
    for line in sums.lines() {
        let Some((hash, name)) = line.trim().split_once(char::is_whitespace) else {
            continue;
        };
        let name = name.trim_start();
        let name = name.strip_prefix('*').unwrap_or(name).trim();
        let name = name.strip_prefix("./").unwrap_or(name);
        if name.eq_ignore_ascii_case(file) {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

/// Check a download against the release's `SHA256SUMS.txt`.
pub fn verify_sha256(bytes: &[u8], sums: &str, file: &str) -> Result<(), String> {
    let wanted =
        hash_for(sums, file).ok_or_else(|| format!("the checksum file does not list {file}"))?;
    let got = sha256_hex(bytes);
    if got != wanted {
        return Err(format!(
            "the download is damaged: {file} has {got}, the release says {wanted}"
        ));
    }
    Ok(())
}

/// Take the two programs out of a release archive. Every other entry is ignored; a name
/// that tries to climb out of the folder is refused.
pub fn exes_from_zip(bytes: &[u8]) -> Result<Exes, String> {
    use std::io::Read;
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))
        .map_err(|error| format!("the download is not a release archive: {error}"))?;
    let mut desk = None;
    let mut cvs = None;
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|error| format!("the archive cannot be read: {error}"))?;
        if entry.is_dir() {
            continue;
        }
        // `enclosed_name` refuses an entry whose path climbs out of the folder.
        let Some(path) = entry.enclosed_name() else {
            continue;
        };
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        let slot = if name.eq_ignore_ascii_case(DESK_EXE) {
            &mut desk
        } else if name.eq_ignore_ascii_case(CVS_EXE) {
            &mut cvs
        } else {
            continue;
        };
        if entry.size() > MAX_EXE_BYTES {
            return Err(format!("{name} in the archive is too large"));
        }
        let mut data = Vec::with_capacity(entry.size() as usize);
        entry
            .read_to_end(&mut data)
            .map_err(|error| format!("the archive cannot be read: {error}"))?;
        *slot = Some(data);
    }
    let desk = desk.ok_or_else(|| format!("the archive has no {DESK_EXE}"))?;
    let cvs = cvs.ok_or_else(|| format!("the archive has no {CVS_EXE}"))?;
    Ok(Exes { desk, cvs })
}

/// Write the unpacked programs into `dir`, keeping the running image as `.old` until the
/// next start can delete it.
pub fn install(dir: &Path, exes: &Exes) -> Result<(), String> {
    if !dir.is_dir() {
        return Err(format!(
            "cannot write the update: {} is not a folder",
            dir.display()
        ));
    }
    // The command-line client is not running, so it is written first: a failure here
    // changes nothing about the window program.
    write_atomic(dir, CVS_EXE, &exes.cvs)?;
    let exe = dir.join(DESK_EXE);
    let old = old_image(&exe);
    let staged = staged_image(&exe);
    std::fs::write(&staged, &exes.desk)
        .map_err(|error| format!("cannot write the update beside {}: {error}", exe.display()))?;
    // Windows forbids overwriting a running image, but allows moving it aside. The new
    // image is already written, so the two renames are the only steps with a window in
    // which the folder holds no program at all.
    if old.exists() {
        std::fs::remove_file(&old)
            .map_err(|error| format!("cannot drop the old copy {}: {error}", old.display()))?;
    }
    std::fs::rename(&exe, &old).map_err(|error| {
        let _ = std::fs::remove_file(&staged);
        format!(
            "cannot move the running program aside ({}): {error}",
            exe.display()
        )
    })?;
    if let Err(error) = std::fs::rename(&staged, &exe) {
        let _ = std::fs::rename(&old, &exe);
        return Err(format!(
            "cannot put the new program in place ({}): {error}",
            exe.display()
        ));
    }
    Ok(())
}

/// Write one file beside the programs and move it over the old one.
fn write_atomic(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    let staged = dir.join(format!("{name}{STAGED}"));
    std::fs::write(&staged, bytes)
        .map_err(|error| format!("cannot write {}: {error}", staged.display()))?;
    std::fs::rename(&staged, dir.join(name))
        .map_err(|error| format!("cannot replace {name}: {error}"))
}

/// Delete what an update or an interrupted update left beside the programs. Called once at
/// startup, before anything else can be running from the folder.
pub fn cleanup(dir: &Path) -> Result<usize, String> {
    let exe = dir.join(DESK_EXE);
    let leftovers = [
        old_image(&exe),
        staged_image(&exe),
        dir.join(format!("{CVS_EXE}{STAGED}")),
    ];
    let mut removed = 0;
    for path in leftovers {
        match std::fs::remove_file(&path) {
            Ok(()) => removed += 1,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("cannot remove {}: {error}", path.display())),
        }
    }
    Ok(removed)
}

/// The name of the image an update replaced: `cvsdesk.exe.old`.
fn old_image(exe: &Path) -> PathBuf {
    let mut name = exe.as_os_str().to_os_string();
    name.push(OLD);
    PathBuf::from(name)
}

/// The name a new image is written under before it is swapped in: `cvsdesk.exe.new`.
fn staged_image(exe: &Path) -> PathBuf {
    let mut name = exe.as_os_str().to_os_string();
    name.push(STAGED);
    PathBuf::from(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn scratch(name: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "cvsdesk-update-{}-{name}-{stamp}",
            std::process::id()
        ))
    }

    fn zip_with(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, bytes) in entries {
            writer
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    fn redirect(tag: &str) -> String {
        format!("https://github.com/woolsen/cvs-desk/releases/tag/{tag}")
    }

    #[test]
    fn a_version_is_read_with_or_without_the_v() {
        let version = Version::parse("v0.1.2").unwrap();
        assert_eq!(version.to_string(), "0.1.2");
        assert_eq!(Version::parse("0.1.2").unwrap(), version);
        assert_eq!(
            Version::parse("0.2.0-beta.1").unwrap().to_string(),
            "0.2.0-beta.1"
        );
        assert!(Version::parse("").is_none());
        assert!(Version::parse("release").is_none());
        assert!(Version::parse("0..2").is_none());
    }

    #[test]
    fn a_release_is_newer_than_a_prerelease_of_the_same_numbers() {
        let order = ["0.1.1", "0.1.2", "0.2.0-beta.1", "0.2.0"];
        for pair in order.windows(2) {
            let older = Version::parse(pair[0]).unwrap();
            let newer = Version::parse(pair[1]).unwrap();
            assert!(older < newer, "{} must sort before {}", pair[0], pair[1]);
        }
        assert_eq!(
            Version::parse("0.1").unwrap(),
            Version::parse("0.1.0").unwrap(),
            "a missing number is a zero"
        );
    }

    #[test]
    fn a_newer_release_names_the_files_it_ships() {
        let Check::Newer(release) =
            release_from_redirect(302, Some(&redirect("v0.1.2")), "0.1.1").unwrap()
        else {
            panic!("0.1.2 must be newer than 0.1.1");
        };
        assert_eq!(release.version.to_string(), "0.1.2");
        assert_eq!(release.package, "cvsdesk-v0.1.2-windows-x64.zip");
        assert_eq!(release.setup_name, "cvsdesk-v0.1.2-windows-x64-setup.exe");
        assert_eq!(
            release.zip,
            "https://github.com/woolsen/cvs-desk/releases/download/v0.1.2/cvsdesk-v0.1.2-windows-x64.zip"
        );
        assert_eq!(
            release.setup,
            "https://github.com/woolsen/cvs-desk/releases/download/v0.1.2/cvsdesk-v0.1.2-windows-x64-setup.exe"
        );
        assert_eq!(
            release.sums,
            "https://github.com/woolsen/cvs-desk/releases/download/v0.1.2/SHA256SUMS.txt"
        );
        assert_eq!(release.page, redirect("v0.1.2"));
    }

    #[test]
    fn a_redirect_with_a_query_still_names_the_release() {
        let location = format!("{}?expanded=true", redirect("v0.1.2"));
        let Check::Newer(release) = release_from_redirect(302, Some(&location), "0.1.1").unwrap()
        else {
            panic!("0.1.2 must be newer than 0.1.1");
        };
        assert_eq!(release.version.to_string(), "0.1.2");
    }

    #[test]
    fn the_same_release_is_not_newer() {
        assert_eq!(
            release_from_redirect(302, Some(&redirect("v0.1.2")), "0.1.2").unwrap(),
            Check::Current
        );
        assert_eq!(
            release_from_redirect(302, Some(&redirect("v0.1.2")), "0.2.0").unwrap(),
            Check::Current
        );
    }

    #[test]
    fn a_repository_without_a_release_is_an_error() {
        let error = release_from_redirect(404, None, "0.1.1").unwrap_err();
        assert!(error.contains("no release"), "{error}");
    }

    #[test]
    fn an_answer_that_is_not_a_redirect_says_so() {
        let error = release_from_redirect(200, None, "0.1.1").unwrap_err();
        assert!(error.contains("200"), "{error}");
    }

    #[test]
    fn a_redirect_that_is_not_a_release_tag_is_an_error() {
        let error =
            release_from_redirect(302, Some("https://github.com/woolsen/cvs-desk"), "0.1.1")
                .unwrap_err();
        assert!(error.contains("not a release"), "{error}");
    }

    #[test]
    fn the_checksum_is_found_under_its_file_name() {
        let sums = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  \
                    cvsdesk-v0.1.2-windows-x64.zip\n\
                    0f343b0931126a20f133d67c2b018a3e6e1c48aa0d6c2c843e1d5ac4d1b8a2e0 \
                    *other.zip\n";
        assert_eq!(
            hash_for(sums, "cvsdesk-v0.1.2-windows-x64.zip").unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hash_for(sums, "other.zip").unwrap(),
            "0f343b0931126a20f133d67c2b018a3e6e1c48aa0d6c2c843e1d5ac4d1b8a2e0",
            "a binary checksum file marks the name with an asterisk"
        );
        assert!(hash_for(sums, "missing.zip").is_none());
    }

    #[test]
    fn the_sha256_of_abc_is_the_published_one() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn a_damaged_download_does_not_verify() {
        let sums = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  \
                    package.zip\n";
        assert!(verify_sha256(b"abc", sums, "package.zip").is_ok());
        let error = verify_sha256(b"abd", sums, "package.zip").unwrap_err();
        assert!(error.contains("damaged"), "{error}");
        let error = verify_sha256(b"abc", sums, "other.zip").unwrap_err();
        assert!(error.contains("checksum"), "{error}");
    }

    #[test]
    fn the_programs_are_taken_from_the_archive_by_name() {
        let bytes = zip_with(&[
            ("cvsdesk-v0.1.2-windows-x64/cvsdesk.exe", b"new desk"),
            ("cvsdesk-v0.1.2-windows-x64/cvs.exe", b"new cvs"),
            ("cvsdesk-v0.1.2-windows-x64/README.md", b"read me"),
        ]);
        let exes = exes_from_zip(&bytes).unwrap();
        assert_eq!(exes.desk, b"new desk");
        assert_eq!(exes.cvs, b"new cvs");
    }

    #[test]
    fn an_archive_without_the_window_program_is_refused() {
        let bytes = zip_with(&[("cvsdesk-v0.1.2-windows-x64/README.md", b"read me")]);
        let error = exes_from_zip(&bytes).unwrap_err();
        assert!(error.contains(DESK_EXE), "{error}");
    }

    #[test]
    fn a_name_that_climbs_out_of_the_archive_is_ignored() {
        let bytes = zip_with(&[
            ("../cvsdesk.exe", b"evil"),
            ("cvsdesk-v0.1.2-windows-x64/cvsdesk.exe", b"new desk"),
            ("cvsdesk-v0.1.2-windows-x64/cvs.exe", b"new cvs"),
        ]);
        let exes = exes_from_zip(&bytes).unwrap();
        assert_eq!(exes.desk, b"new desk");
    }

    #[test]
    fn install_replaces_both_programs_and_keeps_the_old_image() {
        let dir = scratch("install");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(DESK_EXE), b"old desk").unwrap();
        std::fs::write(dir.join(CVS_EXE), b"old cvs").unwrap();

        let exes = Exes {
            desk: b"new desk".to_vec(),
            cvs: b"new cvs".to_vec(),
        };
        install(&dir, &exes).unwrap();

        assert_eq!(std::fs::read(dir.join(DESK_EXE)).unwrap(), b"new desk");
        assert_eq!(std::fs::read(dir.join(CVS_EXE)).unwrap(), b"new cvs");
        assert_eq!(
            std::fs::read(old_image(&dir.join(DESK_EXE))).unwrap(),
            b"old desk",
            "the image that was running stays until the next start"
        );
        assert!(!staged_image(&dir.join(DESK_EXE)).exists());

        // A second start after the update replaces the newer image again: the old copy
        // is dropped instead of piling up.
        install(&dir, &exes).unwrap();
        assert_eq!(
            std::fs::read(old_image(&dir.join(DESK_EXE))).unwrap(),
            b"new desk"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_keeps_the_programs_when_the_folder_is_not_writable() {
        let dir = scratch("missing");
        // No folder at all: the install must fail without inventing one.
        let error = install(
            &dir,
            &Exes {
                desk: b"new".to_vec(),
                cvs: b"new".to_vec(),
            },
        )
        .unwrap_err();
        assert!(!error.is_empty());
        assert!(!dir.exists());
    }

    #[test]
    fn cleanup_removes_what_an_interrupted_install_left() {
        let dir = scratch("cleanup");
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join(DESK_EXE);
        std::fs::write(old_image(&exe), b"old").unwrap();
        std::fs::write(staged_image(&exe), b"half").unwrap();

        assert_eq!(cleanup(&dir).unwrap(), 2);
        assert!(!old_image(&exe).exists());
        assert!(!staged_image(&exe).exists());
        assert_eq!(cleanup(&dir).unwrap(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
