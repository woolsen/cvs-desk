//! Keeps new interface text inside the bilingual helpers.
//!
//! Every label the window shows is written either as a pair in `tr(...)`/`trf!(...)`
//! or as a `Notice`. A raw literal passed straight to an egui text widget would only
//! be English, so this guard rejects it before a release. Brand names, punctuation and
//! technical examples that are the same in every language are listed explicitly.

use std::fs;
use std::path::{Path, PathBuf};

/// Calls whose text argument is passed directly to egui and shown to the reader.
const PATTERNS: &[&str] = &[
    ".button(",
    ".small_button(",
    ".label(",
    ".menu_button(",
    ".heading(",
    ".hint_text(",
    ".on_hover_text(",
    ".on_disabled_hover_text(",
    ".show_tooltip_text(",
    ".set_title(",
    "Window::new(",
    "RichText::new(",
];

/// Literals that stay as written in both languages.
const ALLOWED: &[&str] = &[
    "CVS Desk",
    "·",
    "→",
    "2401",
    ":pserver:user@host:/path",
    "Release_1_0",
];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("the app source folder is readable") {
        let entry = entry.expect("a readable directory entry");
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

/// Everything before the file's final `#[cfg(test)] mod tests`. Test code is full of
/// intentional English sample labels and is not shipped in the window.
fn production_part(text: &str) -> &str {
    if let Some(module) = text.rfind("\nmod tests {") {
        if let Some(cfg) = text[..module].rfind("#[cfg(test)]") {
            return &text[..cfg];
        }
    }
    text
}

fn literal_after(text: &str, from: usize) -> Option<&str> {
    let rest = &text[from..];
    let quote = rest.find('"')?;
    if !rest[..quote].chars().all(char::is_whitespace) {
        return None;
    }
    let body = &rest[quote + 1..];
    let end = body.find('"')?;
    Some(&body[..end])
}

#[test]
fn interface_text_does_not_bypass_the_bilingual_helpers() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("app");
    let mut files = Vec::new();
    rust_files(&root, &mut files);

    let mut violations = Vec::new();
    for path in files {
        let relative = path
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if relative == "tests.rs"
            || relative == "shot.rs"
            || relative == "dev.rs"
            || relative.starts_with("i18n/")
        {
            continue;
        }
        let text = fs::read_to_string(&path).expect("UTF-8 Rust source");
        let production = production_part(&text);
        for pattern in PATTERNS {
            let mut at = 0;
            while let Some(found) = production[at..].find(pattern) {
                let before = at + found;
                let cursor = before + pattern.len();
                if let Some(literal) = literal_after(production, cursor) {
                    if !ALLOWED.contains(&literal) {
                        let line = production[..before].matches('\n').count() + 1;
                        violations.push(format!("{relative}:{line}: {pattern}\"{literal}\""));
                    }
                }
                at = cursor;
            }
        }
    }
    assert!(
        violations.is_empty(),
        "interface text must use tr(...)/trf!(...) or Notice, not raw English literals:\n{}",
        violations.join("\n")
    );
}

#[test]
fn the_guard_reads_a_literal_only_when_it_is_the_widgets_argument() {
    let translated = "ui.button(tr(lang, \"Close\", \"关闭\"))";
    let raw = "ui.button(\n    \"Close\",\n)";
    let at = translated.find(".button(").unwrap() + ".button(".len();
    assert_eq!(literal_after(translated, at), None);
    let at = raw.find(".button(").unwrap() + ".button(".len();
    assert_eq!(literal_after(raw, at), Some("Close"));
}
