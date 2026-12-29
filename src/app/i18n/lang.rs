//! The language the window speaks, how a first start chooses it, and where the user's
//! explicit choice is remembered. This is a desktop-application concern: the CVS library
//! knows nothing about it.

use std::io;
use std::path::Path;

use toml::Table;

/// The settings key this application owns. `Prefs` leaves unknown keys alone, so saving
/// the rest of the settings never removes it.
pub(crate) const LANGUAGE_KEY: &str = "P_Language";

/// The languages CVS Desk can show. The token is what the settings file stores.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Language {
    En,
    ZhHans,
}

impl Language {
    pub(crate) const fn token(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::ZhHans => "zh-CN",
        }
    }

    /// The name shown in the language picker, written in that language.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::ZhHans => "简体中文",
        }
    }

    /// Read a saved token. Unknown values are treated as if the user had never chosen.
    pub(crate) fn from_token(text: &str) -> Option<Self> {
        if text.eq_ignore_ascii_case("en") {
            Some(Self::En)
        } else if text.eq_ignore_ascii_case("zh-CN") {
            Some(Self::ZhHans)
        } else {
            None
        }
    }

    /// Map a Windows LANGID to a language. The lower ten bits are the primary language;
    /// any Chinese display language uses the one Chinese catalog this program carries.
    pub(crate) const fn from_ui_language(langid: u16) -> Self {
        const LANG_CHINESE: u16 = 0x04;
        if langid & 0x03ff == LANG_CHINESE {
            Self::ZhHans
        } else {
            Self::En
        }
    }

    /// What a first start should show: the Windows display language, falling back to
    /// English when no answer is available.
    pub(crate) fn system_ui() -> Self {
        #[cfg(windows)]
        {
            // SAFETY: GetUserDefaultUILanguage takes no arguments and has no preconditions.
            let langid = unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() };
            Self::from_ui_language(langid)
        }
        #[cfg(not(windows))]
        {
            Self::En
        }
    }
}

/// Read `P_Language` from settings text. A missing key, a malformed file or an unknown
/// language all mean "the user has not chosen yet".
pub(crate) fn parse_language(text: &str) -> Option<Language> {
    let table: Table = text.parse().ok()?;
    table
        .get(LANGUAGE_KEY)
        .and_then(|value| value.as_str())
        .and_then(Language::from_token)
}

/// Put `P_Language` into settings text, keeping every other key. An existing file's
/// header is kept as it was; a new file gets the same header the settings writer uses.
pub(crate) fn merge_language(text: Option<&str>, language: Option<Language>) -> String {
    let mut table: Table = text
        .and_then(|text| text.parse::<Table>().ok())
        .unwrap_or_default();
    match language {
        Some(language) => {
            table.insert(
                LANGUAGE_KEY.to_string(),
                toml::Value::String(language.token().to_string()),
            );
        }
        None => {
            table.remove(LANGUAGE_KEY);
        }
    }
    let mut out = String::from("# CVS Desk settings. TOML.\n");
    let body = toml::to_string(&table).unwrap_or_default();
    if !body.is_empty() {
        out.push('\n');
        out.push_str(&body);
        if !body.ends_with('\n') {
            out.push('\n');
        }
    }
    out
}

pub(crate) fn load_saved_language() -> Option<Language> {
    let path = cvsdesk::layout::settings_file()?;
    load_from_path(&path)
}

/// Remember the user's explicit choice in the same settings file `Prefs` uses. The caller
/// saves `Prefs` first when it also changes, so a legacy text file has already been
/// converted to TOML before this runs.
pub(crate) fn save_language(language: Language) -> io::Result<()> {
    let path = cvsdesk::layout::settings_file()
        .ok_or_else(|| io::Error::new(io::ErrorKind::Other, "no settings path"))?;
    save_to_path(&path, language)
}

fn load_from_path(path: &Path) -> Option<Language> {
    let text = std::fs::read_to_string(path).ok()?;
    parse_language(&text)
}

fn save_to_path(path: &Path, language: Language) -> io::Result<()> {
    let existing = match std::fs::read_to_string(path) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    if let Some(text) = &existing {
        if !text.trim().is_empty() && text.parse::<Table>().is_err() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "settings file is not TOML",
            ));
        }
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let merged = merge_language(existing.as_deref(), Some(language));
    std::fs::write(path, merged)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_use_stable_settings_tokens() {
        assert_eq!(Language::En.token(), "en");
        assert_eq!(Language::ZhHans.token(), "zh-CN");
        assert_eq!(Language::from_token("en"), Some(Language::En));
        assert_eq!(Language::from_token("zh-CN"), Some(Language::ZhHans));
        assert_eq!(Language::from_token("zh-cn"), Some(Language::ZhHans));
        assert_eq!(Language::from_token("fr"), None);
        assert_eq!(Language::from_token(""), None);
    }

    #[test]
    fn a_chinese_windows_display_language_selects_simplified_chinese() {
        assert_eq!(Language::from_ui_language(0x0804), Language::ZhHans);
        assert_eq!(Language::from_ui_language(0x0404), Language::ZhHans);
        assert_eq!(Language::from_ui_language(0x0c04), Language::ZhHans);
        assert_eq!(Language::from_ui_language(0x1004), Language::ZhHans);
    }

    #[test]
    fn other_windows_display_languages_select_english() {
        assert_eq!(Language::from_ui_language(0x0409), Language::En);
        assert_eq!(Language::from_ui_language(0x0411), Language::En);
        assert_eq!(Language::from_ui_language(0x0407), Language::En);
        assert_eq!(Language::from_ui_language(0), Language::En);
    }

    #[test]
    fn the_system_choice_is_one_of_the_supported_languages() {
        let language = Language::system_ui();
        assert!(matches!(language, Language::En | Language::ZhHans));
    }

    #[test]
    fn the_language_key_is_read_without_disturbing_other_settings() {
        let text = "# CVS Desk settings. TOML.\n\nP_Language = \"zh-CN\"\nP_User = \"ann\"\n";
        assert_eq!(parse_language(text), Some(Language::ZhHans));
        assert_eq!(parse_language("P_User = \"ann\"\n"), None);
        assert_eq!(parse_language("P_Language = \"fr-FR\"\n"), None);
        assert_eq!(parse_language("not toml"), None);
    }

    #[test]
    fn merging_a_language_keeps_every_other_setting() {
        let text = "# CVS Desk settings. TOML.\n\nP_User = \"ann\"\nP_QuietOption = true\n";
        let merged = merge_language(Some(text), Some(Language::ZhHans));
        let table: toml::Table = merged.parse().expect("valid TOML");
        assert_eq!(
            table.get("P_Language").and_then(|value| value.as_str()),
            Some("zh-CN")
        );
        assert_eq!(
            table.get("P_User").and_then(|value| value.as_str()),
            Some("ann")
        );
        assert_eq!(
            table.get("P_QuietOption").and_then(|value| value.as_bool()),
            Some(true)
        );
    }

    #[test]
    fn merging_into_a_missing_file_starts_a_toml_file() {
        let merged = merge_language(None, Some(Language::En));
        let table: toml::Table = merged.parse().expect("valid TOML");
        assert_eq!(
            table.get("P_Language").and_then(|value| value.as_str()),
            Some("en")
        );
        assert!(merged.starts_with("# CVS Desk settings. TOML.\n"));
    }

    #[test]
    fn a_saved_language_survives_a_round_trip_on_disk() {
        let dir = std::env::temp_dir().join(format!("cvsdesk-lang-{}", std::process::id()));
        let path = dir.join("cvsdesk-settings.toml");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, "P_User = \"ann\"\n").unwrap();

        save_to_path(&path, Language::ZhHans).unwrap();
        assert_eq!(load_from_path(&path), Some(Language::ZhHans));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("P_User = \"ann\""), "other settings survive");
        assert_eq!(load_from_path(&dir.join("missing.toml")), None);

        save_to_path(&path, Language::En).unwrap();
        assert_eq!(load_from_path(&path), Some(Language::En));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_non_toml_settings_file_is_not_overwritten() {
        let dir = std::env::temp_dir().join(format!("cvsdesk-lang-old-{}", std::process::id()));
        let path = dir.join("cvsdesk-settings.toml");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, "P_User = ann\n").unwrap();

        assert!(save_to_path(&path, Language::ZhHans).is_err());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "P_User = ann\n",
            "an unreadable existing file is left for the settings loader"
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}
