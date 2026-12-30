//! Text the window shows in English and Simplified Chinese. This belongs to the desktop
//! program, not to the reusable CVS library.
//!
//! Static labels are written as a pair at the call site through [`tr`]. Messages that are
//! stored in state (status bar notices, dialog errors, worker results) use [`Notice`] so
//! they can be rendered in whichever language is current when they are drawn.

mod labels;
mod lang;
mod notice;

pub(crate) use labels::{entry_note, state_label};
pub(crate) use lang::{load_saved_language, save_language, Language};
pub(crate) use notice::Notice;

/// Pick the English or Simplified Chinese text for the current language.
pub(crate) fn tr(lang: Language, en: &'static str, zh: &'static str) -> &'static str {
    match lang {
        Language::En => en,
        Language::ZhHans => zh,
    }
}

/// Fill a full-sentence template in either language. Every message gives both complete
/// sentences and uses named placeholders for raw values (file names, paths, counts):
///
/// ```ignore
/// trf!(lang, "No history for {file}: {reason}", "没有“{file}”的历史记录：{reason}",
///      file = file.display(), reason = reason)
/// ```
///
/// The macro expands to `format!`, so the compiler checks every placeholder and every
/// argument in both languages.
macro_rules! trf {
    ($lang:expr, $en:literal, $zh:literal $(, $name:ident = $value:expr)* $(,)?) => {{
        match $lang {
            $crate::app::i18n::Language::En => format!($en $(, $name = $value)*),
            $crate::app::i18n::Language::ZhHans => format!($zh $(, $name = $value)*),
        }
    }};
}

pub(crate) use trf;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_labels_pick_the_current_language() {
        assert_eq!(tr(Language::En, "File", "文件"), "File");
        assert_eq!(tr(Language::ZhHans, "File", "文件"), "文件");
    }

    #[test]
    fn templates_keep_the_word_order_of_each_language() {
        let file = "main.c";
        let program = "notepad";
        let en = trf!(
            Language::En,
            "Open {file} with {program}",
            "使用{program}打开{file}",
            file = file,
            program = program
        );
        let zh = trf!(
            Language::ZhHans,
            "Open {file} with {program}",
            "使用{program}打开{file}",
            file = file,
            program = program
        );
        assert_eq!(en, "Open main.c with notepad");
        assert_eq!(zh, "使用notepad打开main.c");
    }

    #[test]
    fn values_are_never_reparsed_as_placeholders() {
        let file = "{reason}.txt";
        let reason = "denied";
        let text = trf!(
            Language::En,
            "Could not open “{file}”: {reason}",
            "无法打开“{file}”：{reason}",
            file = file,
            reason = reason
        );
        assert_eq!(text, "Could not open “{reason}.txt”: denied");
    }

    #[test]
    fn stored_notices_render_in_both_languages() {
        let notice = Notice::tr("Preferences saved", "偏好设置已保存");
        assert_eq!(notice.text(Language::En), "Preferences saved");
        assert_eq!(notice.text(Language::ZhHans), "偏好设置已保存");
        let raw = Notice::raw("cvs update: Updating .");
        assert_eq!(raw.text(Language::En), "cvs update: Updating .");
        assert_eq!(raw.text(Language::ZhHans), "cvs update: Updating .");
    }

    #[test]
    fn a_notice_with_values_renders_each_language_when_asked() {
        let file = "main.c".to_string();
        let notice = Notice::new(move |lang| {
            trf!(
                lang,
                "No history for “{file}”",
                "没有“{file}”的历史记录",
                file = file
            )
        });
        assert_eq!(notice.text(Language::En), "No history for “main.c”");
        assert_eq!(notice.text(Language::ZhHans), "没有“main.c”的历史记录");
        let moved = notice.clone();
        assert_eq!(moved.text(Language::ZhHans), "没有“main.c”的历史记录");
    }
}
