//! Bilingual names for enum values that the reusable CVS library labels in English for
//! its own CLI and public API. The window maps them to its own wording here.

use cvsdesk::entries::State;

use super::{tr, Language};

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
