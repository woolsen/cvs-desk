//! Bilingual names for enum values that the reusable CVS library labels in English for
//! its own CLI and public API. The window maps them to its own wording here.

use cvsdesk::entries::{Note, State};

use super::{tr, trf, Language};

/// A remark from reading a folder, worded for the window rather than the library.
pub(crate) fn entry_note(note: &Note, lang: Language) -> String {
    match note {
        Note::EntriesDecoded { replaced: 0 } => trf!(
            lang,
            "Entries: read as GBK (code page 936)",
            "Entries：按 GBK（代码页 936）读取"
        ),
        Note::EntriesDecoded { replaced } => trf!(
            lang,
            "Entries: read as GBK; {replaced} character(s) could not be decoded",
            "Entries：按 GBK 读取；有 {replaced} 个字符无法解码",
            replaced = replaced
        ),
        Note::EntriesLogApplied { count } => trf!(
            lang,
            "Note: applied {count} unfinished change(s) from 'CVS/Entries.Log' - an earlier cvs command did not finish",
            "提示：已应用“CVS/Entries.Log”中的 {count} 项未完成更改——之前有一条 cvs 命令没有正常结束",
            count = count
        ),
        Note::EntriesUnreadable { dir } => trf!(
            lang,
            "Warning: cannot read the 'Entries' file in '{dir}'",
            "警告：无法读取“{dir}”中的“Entries”文件",
            dir = dir.display()
        ),
        Note::DuplicateEntries { dir } => trf!(
            lang,
            "Warning: duplicated entry in the 'CVS/Entries' file in directory '{dir}'",
            "警告：目录“{dir}”中的“CVS/Entries”文件有重复条目",
            dir = dir.display()
        ),
        Note::NotAProject { dir } => trf!(
            lang,
            "Warning: no 'CVS' control folder in '{dir}' - this is not a project folder yet",
            "警告：“{dir}”中没有“CVS”控制文件夹——这还不是项目文件夹",
            dir = dir.display()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn folder_notes_are_worded_in_both_languages() {
        let dir = PathBuf::from(r"D:\work");
        let note = Note::NotAProject { dir: dir.clone() };
        assert_eq!(
            entry_note(&note, Language::En),
            r"Warning: no 'CVS' control folder in 'D:\work' - this is not a project folder yet"
        );
        assert_eq!(
            entry_note(&note, Language::ZhHans),
            "警告：“D:\\work”中没有“CVS”控制文件夹——这还不是项目文件夹"
        );

        let note = Note::EntriesDecoded { replaced: 0 };
        assert_eq!(
            entry_note(&note, Language::ZhHans),
            "Entries：按 GBK（代码页 936）读取"
        );
        let note = Note::EntriesDecoded { replaced: 2 };
        assert_eq!(
            entry_note(&note, Language::ZhHans),
            "Entries：按 GBK 读取；有 2 个字符无法解码"
        );

        let note = Note::EntriesLogApplied { count: 1 };
        assert_eq!(
            entry_note(&note, Language::ZhHans),
            "提示：已应用“CVS/Entries.Log”中的 1 项未完成更改——之前有一条 cvs 命令没有正常结束"
        );
    }
}

pub(crate) fn state_label(state: State, lang: Language) -> &'static str {
    match state {
        State::Unchanged => tr(lang, "Up-to-date", "已是最新"),
        State::Modified => tr(lang, "Locally Modified", "本地已修改"),
        State::Added => tr(lang, "Locally Added", "本地已添加"),
        State::Removed => tr(lang, "Locally Removed", "本地已移除"),
        State::Conflict => tr(lang, "Unresolved Conflict", "未解决的冲突"),
        State::NeedsPatch => tr(lang, "Needs Patch", "需要打补丁"),
        State::Missing => tr(lang, "Missing locally", "本地缺失"),
        State::Unknown => tr(lang, "Untracked", "未跟踪"),
        State::Folder => tr(lang, "Folder", "文件夹"),
        State::Remote => tr(lang, "On server", "位于服务器"),
    }
}
