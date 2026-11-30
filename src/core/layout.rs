//! Where this copy of the program lives and keeps its settings.
//!
//! A copy extracted from the release zip keeps everything together: the settings file sits
//! beside the programs and an update replaces the programs in place. An installed copy is
//! different. It lives under `Program Files` for every account, or under the user's own
//! programs folder; neither folder is a place to write settings, so an installed copy uses
//! `%APPDATA%\CVSDesk`. The `portable.txt` marker the zip carries is what tells the two
//! apart, and a settings file already written beside the programs counts as the same
//! promise for a copy made before the marker existed.

use std::path::{Path, PathBuf};

/// The marker a portable copy carries beside its programs.
pub const PORTABLE_MARKER: &str = "portable.txt";
/// The settings file's name, in whichever folder this copy uses.
pub const SETTINGS_FILE: &str = "cvsdesk-settings.toml";
/// The name the settings file had before the TOML format.
pub const LEGACY_SETTINGS_FILE: &str = "cvsdesk-settings.txt";
/// The folder an installed copy keeps its settings in, under `%APPDATA%`.
pub const FOLDER: &str = "CVSDesk";
/// The installer's identity. The uninstall entry it writes also records the install mode,
/// which is how a copy in a folder of the user's choosing still knows what it is.
pub const INSTALL_ID: &str = "{7E2C1F0A-6B3D-4A5E-9C8D-2F4B6A1C9D37}";

/// How this copy of the program was put on the machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Install {
    /// Extracted from the zip, or a copy that keeps its files together. Settings are
    /// written beside the programs, and an update replaces them in place.
    Portable,
    /// Installed for one account, under `%LOCALAPPDATA%\Programs`.
    User,
    /// Installed for every account, under `Program Files`.
    Machine,
}

impl Install {
    pub fn is_portable(self) -> bool {
        matches!(self, Self::Portable)
    }

    pub fn is_machine(self) -> bool {
        matches!(self, Self::Machine)
    }
}

/// The folder holding the running program, which is where a portable copy keeps everything.
pub fn program_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()?
        .parent()
        .map(Path::to_path_buf)
}

/// How this copy of the program was installed.
pub fn install() -> Install {
    let Some(dir) = program_dir() else {
        return Install::Portable;
    };
    classify(
        &dir,
        local_programs().as_deref(),
        &program_files(),
        registry_scope(&dir),
    )
}

/// The folder the settings file goes in.
pub fn settings_dir() -> Option<PathBuf> {
    settings_dir_for(install(), program_dir(), appdata())
}

/// The settings file this copy reads and writes.
pub fn settings_file() -> Option<PathBuf> {
    settings_dir().map(|dir| dir.join(SETTINGS_FILE))
}

/// Files an older copy may have written, in the order they are worth trying. The list
/// covers the text format, and a settings file left beside the programs by a portable
/// copy the user later replaced with the installer.
pub fn legacy_settings_files() -> Vec<PathBuf> {
    let mut files = Vec::new();
    if let Some(dir) = settings_dir() {
        files.push(dir.join(LEGACY_SETTINGS_FILE));
    }
    if let Some(dir) = program_dir() {
        files.push(dir.join(SETTINGS_FILE));
        files.push(dir.join(LEGACY_SETTINGS_FILE));
    }
    files.dedup();
    files
}

/// True when `dir` is one of the entries on this process's `PATH`. The installer's update
/// uses it to keep the one answer the user gave about the `cvs` command.
pub fn path_has_dir(dir: &Path) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|entry| same_dir(&entry, dir))
}

/// The rule behind [`install`], with the machine's folders passed in so it can be tested
/// without one. `recorded` is what the installer wrote, when it can still be read.
fn classify(
    dir: &Path,
    local_programs: Option<&Path>,
    program_files: &[PathBuf],
    recorded: Option<Install>,
) -> Install {
    if dir.join(PORTABLE_MARKER).is_file() || settings_beside(dir) {
        return Install::Portable;
    }
    if let Some(scope) = recorded {
        return scope;
    }
    if local_programs.is_some_and(|base| within(dir, base)) {
        return Install::User;
    }
    if program_files.iter().any(|base| within(dir, base)) {
        return Install::Machine;
    }
    // A copy in a folder this program knows nothing about is treated like the zip: it
    // keeps its settings beside itself, which is the only place it can be sure about.
    Install::Portable
}

fn settings_beside(dir: &Path) -> bool {
    dir.join(SETTINGS_FILE).is_file() || dir.join(LEGACY_SETTINGS_FILE).is_file()
}

fn settings_dir_for(
    install: Install,
    program: Option<PathBuf>,
    appdata: Option<PathBuf>,
) -> Option<PathBuf> {
    match install {
        Install::Portable => program,
        Install::User | Install::Machine => appdata.map(|dir| dir.join(FOLDER)),
    }
}

fn appdata() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(PathBuf::from)
}

fn local_programs() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|dir| dir.join("Programs"))
}

fn program_files() -> Vec<PathBuf> {
    let mut folders = Vec::new();
    for name in ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"] {
        if let Some(dir) = std::env::var_os(name) {
            let dir = PathBuf::from(dir);
            if !folders.contains(&dir) {
                folders.push(dir);
            }
        }
    }
    folders
}

/// True when `dir` is `base` or a folder below it, ignoring case and a trailing separator.
fn within(dir: &Path, base: &Path) -> bool {
    let dir = normalized(dir);
    let base = normalized(base);
    dir == base || dir.starts_with(&(base + "\\"))
}

/// True when two spellings name the same folder.
fn same_dir(left: &Path, right: &Path) -> bool {
    let left = unquoted(left);
    let right = unquoted(right);
    normalized(&left) == normalized(&right)
}

fn unquoted(path: &Path) -> PathBuf {
    let text = path.display().to_string();
    let text = text.trim();
    let text = text.strip_prefix('"').unwrap_or(text);
    let text = text.strip_suffix('"').unwrap_or(text);
    PathBuf::from(text)
}

fn normalized(path: &Path) -> String {
    let text = path.display().to_string().replace('/', "\\");
    let text = text.trim_end_matches('\\');
    text.to_ascii_lowercase()
}

#[cfg(windows)]
fn registry_scope(dir: &Path) -> Option<Install> {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;

    let subkey =
        format!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{INSTALL_ID}_is1");
    for (root, scope) in [
        (HKEY_LOCAL_MACHINE, Install::Machine),
        (HKEY_CURRENT_USER, Install::User),
    ] {
        let Ok(key) = RegKey::predef(root).open_subkey(&subkey) else {
            continue;
        };
        let Ok(path) = key.get_value::<String, _>("Inno Setup: App Path") else {
            continue;
        };
        if same_dir(dir, Path::new(&path)) {
            return Some(scope);
        }
    }
    None
}

#[cfg(not(windows))]
fn registry_scope(_dir: &Path) -> Option<Install> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "cvsdesk-layout-{}-{name}-{stamp}",
            std::process::id()
        ))
    }

    #[test]
    fn the_marker_makes_a_copy_portable_whatever_folder_it_is_in() {
        let dir = scratch("portable");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(PORTABLE_MARKER), b"portable\n").unwrap();
        let programs = dir.join("local-programs");
        assert_eq!(
            classify(&dir, Some(&programs), &[], Some(Install::Machine)),
            Install::Portable
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_beside_the_programs_count_as_the_same_promise() {
        let dir = scratch("legacy");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(LEGACY_SETTINGS_FILE), b"P_User = ann\n").unwrap();
        assert_eq!(
            classify(&dir, None, &[], Some(Install::Machine)),
            Install::Portable
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_copy_the_installer_registered_keeps_its_scope() {
        let dir = scratch("registered");
        std::fs::create_dir_all(&dir).unwrap();
        // A custom folder the path rules would not recognise.
        assert_eq!(
            classify(&dir, None, &[], Some(Install::Machine)),
            Install::Machine
        );
        assert_eq!(
            classify(&dir, None, &[], Some(Install::User)),
            Install::User
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_default_folders_name_their_scope() {
        let dir = scratch("folders");
        std::fs::create_dir_all(&dir).unwrap();
        let local = dir.join("AppData").join("Local").join("Programs");
        let files = vec![dir.join("Program Files")];
        let user = local.join("CVSDesk");
        let machine = dir.join("Program Files").join("CVSDesk");
        assert_eq!(classify(&user, Some(&local), &files, None), Install::User);
        assert_eq!(
            classify(&machine, Some(&local), &files, None),
            Install::Machine
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_outside_the_known_ones_stays_portable() {
        let dir = scratch("unknown");
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(classify(&dir, None, &[], None), Install::Portable);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_installed_copy_keeps_its_settings_in_the_user_profile() {
        let appdata = PathBuf::from("C:\\Users\\ann\\AppData\\Roaming");
        let program = PathBuf::from("C:\\work\\cvsdesk");
        assert_eq!(
            settings_dir_for(
                Install::Machine,
                Some(program.clone()),
                Some(appdata.clone())
            ),
            Some(appdata.join(FOLDER))
        );
        assert_eq!(
            settings_dir_for(Install::User, Some(program.clone()), Some(appdata.clone())),
            Some(appdata.join(FOLDER))
        );
        assert_eq!(
            settings_dir_for(Install::Portable, Some(program.clone()), Some(appdata)),
            Some(program)
        );
    }

    #[test]
    fn a_path_entry_is_compared_without_case_or_a_trailing_separator() {
        assert!(same_dir(
            Path::new("C:\\work\\cvsdesk\\"),
            Path::new("c:\\work\\cvsdesk")
        ));
        assert!(same_dir(
            Path::new("\"D:\\work\\tools\\cvsdesk\""),
            Path::new("d:\\work\\tools\\cvsdesk\\")
        ));
        assert!(!same_dir(
            Path::new("C:\\work\\cvsdesk2"),
            Path::new("C:\\work\\cvsdesk")
        ));
    }

    #[test]
    fn a_folder_below_a_known_one_belongs_to_it() {
        let base = Path::new("C:\\work\\repo");
        assert!(within(Path::new("c:\\work\\repo\\cvsdesk"), base));
        assert!(within(base, base));
        assert!(!within(Path::new("C:\\work\\repo2"), base));
    }
}
