//! Where this copy of the program lives and keeps its settings.
//!
//! A copy extracted from the release zip keeps everything together: the settings file sits
//! beside the programs and an update replaces the programs in place. An installed copy is
//! registered by the installer for one account and lives under `%LOCALAPPDATA%\Programs`;
//! it writes its settings to `%APPDATA%\CVSDesk`, which survives an uninstall. The
//! `portable.txt` marker the zip carries is what tells the two apart, and a settings file
//! already written beside the programs counts as the same promise for a copy made before
//! the marker existed. A folder that is neither marked nor registered (a development
//! build, or the two programs copied out of the zip) stays portable.

use std::path::{Path, PathBuf};

/// The marker a portable copy carries beside its programs.
pub const PORTABLE_MARKER: &str = "portable.txt";
/// The settings file's name, in whichever folder this copy uses.
pub const SETTINGS_FILE: &str = "cvsdesk-settings.toml";
/// The name the settings file had before the TOML format.
pub const LEGACY_SETTINGS_FILE: &str = "cvsdesk-settings.txt";
/// The folder an installed copy keeps its settings in, under `%APPDATA%`.
pub const FOLDER: &str = "CVSDesk";
/// The installer's identity. Its uninstall entry is how a copy in a folder of the user's
/// choosing still knows that it was installed rather than extracted.
pub const INSTALL_ID: &str = "{7E2C1F0A-6B3D-4A5E-9C8D-2F4B6A1C9D37}";

/// How this copy of the program was put on the machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Install {
    /// Extracted from the zip, or a copy that keeps its files together. Settings are
    /// written beside the programs, and an update replaces them in place.
    Portable,
    /// Installed for one account, under `%LOCALAPPDATA%\Programs`.
    Installed,
}

impl Install {
    pub fn is_portable(self) -> bool {
        matches!(self, Self::Portable)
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
    classify(&dir, registered(&dir))
}

/// The rule behind [`install`], with the installer's registration passed in so it can be
/// tested without writing one.
fn classify(dir: &Path, registered: bool) -> Install {
    if dir.join(PORTABLE_MARKER).is_file() || settings_beside(dir) || !registered {
        Install::Portable
    } else {
        Install::Installed
    }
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

/// True when `dir` is one of the entries on this process's `PATH`. An update uses it to
/// keep the one answer the user gave about the `cvs` command.
pub fn path_has_dir(dir: &Path) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|entry| same_dir(&entry, dir))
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
        Install::Installed => appdata.map(|dir| dir.join(FOLDER)),
    }
}

fn appdata() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(PathBuf::from)
}

/// True when the installer registered this folder for the current account.
#[cfg(windows)]
fn registered(dir: &Path) -> bool {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    let subkey =
        format!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{INSTALL_ID}_is1");
    let Ok(key) = RegKey::predef(HKEY_CURRENT_USER).open_subkey(&subkey) else {
        return false;
    };
    let Ok(path) = key.get_value::<String, _>("Inno Setup: App Path") else {
        return false;
    };
    same_dir(dir, Path::new(&path))
}

#[cfg(not(windows))]
fn registered(_dir: &Path) -> bool {
    false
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
        // The marker wins even when the folder is the one the installer registered, which
        // is what a user gets by extracting the zip into their programs folder.
        assert_eq!(classify(&dir, true), Install::Portable);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_beside_the_programs_count_as_the_same_promise() {
        let dir = scratch("legacy");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(LEGACY_SETTINGS_FILE), b"P_User = ann\n").unwrap();
        assert_eq!(classify(&dir, true), Install::Portable);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_registered_folder_without_a_marker_is_installed() {
        let dir = scratch("registered");
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(classify(&dir, true), Install::Installed);
        // Nothing registers a development build or a folder the user copied the two
        // programs into, so those keep everything together.
        assert_eq!(classify(&dir, false), Install::Portable);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_installed_copy_keeps_its_settings_in_the_user_profile() {
        let appdata = PathBuf::from("C:\\Users\\ann\\AppData\\Roaming");
        let program = PathBuf::from("C:\\work\\cvsdesk");
        assert_eq!(
            settings_dir_for(
                Install::Installed,
                Some(program.clone()),
                Some(appdata.clone())
            ),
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
}
