//! Fixtures must not carry data from a real workplace.
//!
//! Every test that talks to an imaginary server uses invented names: `ann` and `bob`
//! for people, `host` and `example.com` for machines, and paths under `D:\example` or
//! `C:\work`. A real account name, ticket number, drive path or module tree is easy to
//! copy into a fixture while fixing a bug, and just as easy to miss in review. This
//! test reads the sources, the tests and the docs, and fails on anything that looks
//! like it came from a real machine or a real project.
//!
//! When it fails, rename the fixture; do not add the name to the lists below. The lists
//! hold the placeholders the project already uses, not a record of what leaked.
//!
//! Rules:
//! - a drive path must start under a placeholder root (`C:\work`, `D:\example`, ...);
//! - `/home/<name>` must be `/home/cvs`, and `/Users/<name>` must be `/Users/ann`;
//! - the path in an `RCS file:` reply must start under a placeholder server root;
//! - no ticket number may appear anywhere;
//! - a log author must be one of the fixture people;
//! - a repository fixture must be a lowercase module path, not a product tree.

use std::fs;
use std::path::{Path, PathBuf};

/// The people a fixture may name. `Woolsen` is the project's own author.
const PEOPLE: &[&str] = &["ann", "bob", "Woolsen", ""];

/// Folders a drive path may start with, checked after the drive letter. `Users` needs
/// one more segment, `ann` or `example`, which [`drive_allowed`] checks.
const DRIVE_FOLDERS: &[(&str, &[&str])] = &[
    (
        "c:",
        &[
            "work",
            "temp",
            "repo",
            "repo3",
            "repos",
            "cvs",
            "cvsdesk-demo",
            "users",
            "windows",
            "old",
            "other",
            "a",
            "elsewhere",
        ],
    ),
    ("d:", &["work", "out", "example", "repo"]),
    // The password that looks like a drive path, in the root parser's tests.
    ("p:", &["x"]),
    ("z:", &["cvsdesk-no-such-drive"]),
];

/// Server roots a repository path may sit under, as an `RCS file:` reply prints them.
const SERVER_ROOTS: &[&str] = &["/repo", "/var/lib/cvs", "/srv/cvs", "/home/cvs"];

#[test]
fn fixtures_use_invented_names() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    for folder in ["src", "tests", "docs", ".github"] {
        collect(&root.join(folder), &mut files);
    }
    for name in [
        "README.md",
        "CHANGELOG.md",
        "SECURITY.md",
        "Cargo.toml",
        "build.rs",
    ] {
        files.push(root.join(name));
    }

    let mut problems = Vec::new();
    for path in files {
        let Ok(text) = fs::read_to_string(&path) else {
            continue; // An image or another binary file.
        };
        let shown = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .display()
            .to_string();
        for (index, line) in text.lines().enumerate() {
            for problem in inspect(line) {
                problems.push(format!("{shown}:{}: {problem}\n    {line}", index + 1));
            }
        }
    }

    assert!(
        problems.is_empty(),
        "a fixture carries data from a real workplace; rename it:\n\n{}",
        problems.join("\n\n")
    );
}

/// Append every file a rule should read. Binaries are skipped by extension, and the
/// build output and the repository internals are never walked.
fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let name = entry.file_name();
            if name == ".git" || name == "target" {
                continue;
            }
            collect(&path, out);
        } else if matches!(
            path.extension().and_then(|ext| ext.to_str()),
            Some("rs" | "md" | "toml" | "yml" | "yaml" | "hbs" | "rc")
        ) {
            out.push(path);
        }
    }
}

/// Everything wrong with one line of source. Each message names the rule, not the
/// value, so the report does not repeat the data it is there to remove.
fn inspect(line: &str) -> Vec<String> {
    let mut problems = Vec::new();
    drive_paths(line, &mut problems);
    home_paths(line, &mut problems);
    rcs_path(line, &mut problems);
    ticket_number(line, &mut problems);
    log_author(line, &mut problems);
    repository(line, &mut problems);
    problems
}

/// `C:\work\repo` and `C:/work/repo`, including the escaped spelling `"C:\\work"`.
fn drive_paths(line: &str, problems: &mut Vec<String>) {
    let chars: Vec<char> = line.chars().collect();
    let mut index = 0;
    while index + 2 < chars.len() {
        let letter = chars[index];
        let boundary = index == 0
            || matches!(
                chars[index - 1],
                '"' | '\'' | '(' | '=' | ',' | ' ' | '\t' | '[' | '{' | '<' | '>' | '|' | ':'
            );
        if letter.is_ascii_alphabetic()
            && chars[index + 1] == ':'
            && (chars[index + 2] == '\\' || chars[index + 2] == '/')
            && boundary
        {
            let mut end = index;
            while end < chars.len()
                && !matches!(
                    chars[end],
                    '"' | '\'' | ')' | ',' | ';' | ']' | '}' | ' ' | '\t' | '\n' | '@'
                )
            {
                end += 1;
            }
            let raw: String = chars[index..end].iter().collect();
            let path = collapse_backslashes(&raw);
            if !drive_allowed(&path) {
                problems.push(format!(
                    "a drive path must start under a placeholder root: {path}"
                ));
            }
            index = end;
        } else {
            index += 1;
        }
    }
}

/// Collapse each run of backslashes to one, so a raw string and an escaped one read the
/// same way.
fn collapse_backslashes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            out.push('\\');
            while chars.clone().next() == Some('\\') {
                chars.next();
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Whether a drive path starts with one of the placeholder folders of [`DRIVE_FOLDERS`].
fn drive_allowed(path: &str) -> bool {
    let parts: Vec<String> = path
        .split(['\\', '/'])
        .map(|part| part.to_ascii_lowercase())
        .collect();
    let (Some(drive), Some(folder)) = (parts.first(), parts.get(1)) else {
        return false;
    };
    let Some((_, folders)) = DRIVE_FOLDERS.iter().find(|(name, _)| name == drive) else {
        return false;
    };
    // A bare drive root and its parent are navigation samples, not a workplace path.
    if folder.is_empty() || folder == ".." {
        return true;
    }
    if !folders.contains(&folder.as_str()) {
        return false;
    }
    // A user's own folder carries the account name; it must be a fixture person.
    if folder == "users" {
        let user = parts.get(2).map(String::as_str).unwrap_or_default();
        return user == "ann" || user == "example" || user.starts_with("ann@");
    }
    true
}

/// `/home/<name>` and `/Users/<name>`: only the placeholder account.
fn home_paths(line: &str, problems: &mut Vec<String>) {
    for prefix in ["/home/", "/Users/"] {
        let mut rest = line;
        while let Some(at) = rest.find(prefix) {
            rest = &rest[at + prefix.len()..];
            let name: String = rest
                .chars()
                .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_' || *ch == '-')
                .collect();
            if name.is_empty() {
                continue;
            }
            let allowed = if prefix == "/home/" {
                name == "cvs" || name == "ann"
            } else {
                name == "ann"
            };
            if !allowed {
                problems.push(format!(
                    "{prefix}{name} names a real account; use the fixture one"
                ));
            }
        }
    }
}

/// The repository path an `RCS file:` reply prints must be a placeholder server root.
fn rcs_path(line: &str, problems: &mut Vec<String>) {
    const MARK: &str = "RCS file: ";
    let Some(at) = line.find(MARK) else {
        return;
    };
    let rest = line[at + MARK.len()..].trim_start();
    let path = rest.trim_end_matches(['"', '\'', ','].as_slice());
    let path = path.strip_suffix(",v").unwrap_or(path);
    if path.starts_with('/') && !SERVER_ROOTS.iter().any(|root| covers(path, root)) {
        problems.push(format!(
            "an RCS path must sit under a placeholder server root: {path}"
        ));
    }
}

/// Whether `path` is `root` or sits below it.
fn covers(path: &str, root: &str) -> bool {
    path == root || path.starts_with(&format!("{root}/"))
}

/// A work ticket number, five or six digits and a counter, which never belongs in a
/// fixture.
fn ticket_number(line: &str, problems: &mut Vec<String>) {
    let bytes: Vec<char> = line.chars().collect();
    for (at, ch) in bytes.iter().enumerate() {
        if *ch != '-' {
            continue;
        }
        let before = digits_before(&bytes, at);
        let after = digits_after(&bytes, at);
        if (5..=7).contains(&before) && (1..=4).contains(&after) {
            problems.push("a ticket number looks like real work; use a sample".into());
        }
    }
}

fn digits_before(chars: &[char], at: usize) -> usize {
    let mut count = 0;
    let mut index = at;
    while index > 0 && chars[index - 1].is_ascii_digit() {
        count += 1;
        index -= 1;
    }
    count
}

fn digits_after(chars: &[char], at: usize) -> usize {
    let mut count = 0;
    let mut index = at + 1;
    while index < chars.len() && chars[index].is_ascii_digit() {
        count += 1;
        index += 1;
    }
    count
}

/// A `cvs log` author, either in a reply fixture or assigned in a test.
fn log_author(line: &str, problems: &mut Vec<String>) {
    if line.contains("author:") && line.contains("state:") {
        if let Some(value) =
            between(line, "author:", ";").or_else(|| between(line, "author:", "\n"))
        {
            check_person(&value, problems);
        }
    }
    if let Some(at) = line.find(".author = ") {
        if let Some(value) = quoted(&line[at..]) {
            check_person(&value, problems);
        }
    }
}

fn check_person(value: &str, problems: &mut Vec<String>) {
    let name = value.trim();
    if name.is_empty() || !name.chars().all(|ch| ch.is_ascii_alphanumeric()) {
        return; // Code, not a fixture.
    }
    if !PEOPLE.contains(&name) {
        problems.push(format!("{name} is not a fixture person; use ann or bob"));
    }
}

fn between(line: &str, start: &str, end: &str) -> Option<String> {
    let at = line.find(start)? + start.len();
    let rest = &line[at..];
    let stop = rest.find(end).unwrap_or(rest.len());
    Some(rest[..stop].to_string())
}

fn quoted(text: &str) -> Option<String> {
    let at = text.find('"')? + 1;
    let rest = &text[at..];
    let stop = rest.find('"')?;
    Some(rest[..stop].to_string())
}

/// A repository fixture is a lowercase module path; a real product name has capitals,
/// hyphens and folders such as `Product` that no sample project needs.
fn repository(line: &str, problems: &mut Vec<String>) {
    let Some(at) = line.find(".repository = ") else {
        return;
    };
    let Some(value) = quoted(&line[at..]) else {
        return;
    };
    let allowed = !value.is_empty()
        && value.chars().all(|ch| {
            ch.is_ascii_lowercase() || ch.is_ascii_digit() || matches!(ch, '/' | '_' | '.' | '-')
        });
    if !allowed {
        problems.push(format!(
            "a repository fixture must be a lowercase sample path: {value}"
        ));
    }
}

#[test]
fn a_real_drive_path_is_refused() {
    // Built in two parts so this file does not carry the path it refuses.
    let line = format!(r#"let dir = "{}:\team\project\src";"#, "C");
    assert_eq!(inspect(&line).len(), 1, "{}", inspect(&line).join("; "));
}

#[test]
fn a_placeholder_drive_path_is_accepted() {
    for line in [
        r#"let dir = "C:\work\repo";"#,
        r#"let dir = r"D:\example\projects\proj";"#,
        r#"let root = ":pserver:ann@host:C:\repos\team@corp";"#,
        r#"let dir = r"C:\Users\ann\repo";"#,
    ] {
        assert!(inspect(line).is_empty(), "{line}: {:?}", inspect(line));
    }
}

#[test]
fn a_ticket_number_is_refused() {
    // Built in two parts so this file does not carry a real-looking number.
    let line = format!(
        "let message = \"{} 合并说明\";",
        format!("{}-{}", "712345", "2")
    );
    assert_eq!(inspect(&line).len(), 1, "{}", inspect(&line).join("; "));
}

#[test]
fn a_placeholder_version_is_accepted() {
    for line in [
        "let tag = \"release_1_4\";",
        "date: 2026-11-26 15:36;",
        "let root = \":pserver:ann@host:/repo\";",
    ] {
        assert!(inspect(line).is_empty(), "{line}: {:?}", inspect(line));
    }
}
