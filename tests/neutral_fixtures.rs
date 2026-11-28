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
//! hold the placeholders the project already uses, not a record of what leaked. A
//! failure names the file, the line and the rule, never the value: this repository is
//! public, and a CI log is not the place to print the data being removed.
//!
//! Rules:
//! - a drive path must start under a placeholder root;
//! - `/home/<name>` must be `/home/cvs` or `/home/ann`, and `/Users/<name>` must be
//!   `/Users/ann`;
//! - a server path must start under a sample repository, such as `/srv/cvs/project`;
//! - a repository fixture, wherever it is passed (`app.repository`, `Parser::new`,
//!   `server_cache::key`, `remember_*`, `retain_descendants`, `forget_subtree`, a
//!   `CVS/Repository` write), must start with a sample module such as `sampleproj`;
//! - no ticket number may appear anywhere;
//! - a log author must be one of the fixture people.

use std::fs;
use std::path::{Path, PathBuf};

/// The people a fixture may name. `Woolsen` is the project's own author.
const PEOPLE: &[&str] = &["ann", "bob", "Woolsen"];

/// The first folder of a repository fixture, and of a server path under a sample root.
const SAMPLE_MODULES: &[&str] = &[
    "sampleproj",
    "sample",
    "docs",
    "doc",
    "mod",
    "module",
    "proj",
    "project",
    "repo",
    "src",
];

/// Folders a drive path may start with, checked after the drive letter. `Users` needs
/// one more segment, `ann` or `example`, which [`drive_allowed`] checks.
const DRIVE_FOLDERS: &[(&str, &[&str])] = &[
    (
        "c:",
        &[
            "work",
            "repo",
            "repo3",
            "repos",
            "cvsdesk-demo",
            "users",
            "windows",
        ],
    ),
    ("d:", &["work", "out", "example", "repo"]),
    // The password that looks like a drive path, in the root parser's tests.
    ("p:", &["x"]),
    ("z:", &["cvsdesk-no-such-drive"]),
];

/// Server roots a fixture may place a project under, in a reply path or a request.
const SERVER_ROOTS: &[&str] = &[
    "/srv/cvs/project",
    "/srv/other",
    "/var/lib/cvs",
    "/opt/example",
    "/data/example",
];

/// The places a repository fixture is passed to the code under test.
const MODULE_SITES: &[&str] = &[
    ".repository = ",
    "Parser::new(",
    "server_cache::key(",
    "remember_complete(",
    "remember_partial(",
    "forget_subtree(",
    "retain_descendants(",
    "parse(&lines, ",
    "join(\"Repository\")",
];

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
        // The self-tests below build offending values at runtime; reading this file
        // would flag the builders rather than a fixture.
        if path
            .file_name()
            .is_some_and(|name| name == "neutral_fixtures.rs")
        {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else {
            continue; // An image or another binary file.
        };
        let shown = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .display()
            .to_string();
        for (index, line) in text.lines().enumerate() {
            for rule in inspect(line) {
                problems.push(format!("{shown}:{}: {rule}", index + 1));
            }
        }
    }

    assert!(
        problems.is_empty(),
        "a fixture carries data from a real workplace; rename it:\n\n{}",
        problems.join("\n")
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
            Some("rs" | "md" | "toml" | "yml" | "yaml" | "hbs" | "rc" | "txt" | "json")
        ) {
            out.push(path);
        }
    }
}

/// The rules one line of source breaks. Each entry names the rule and never the value.
fn inspect(line: &str) -> Vec<String> {
    let mut problems = Vec::new();
    drive_paths(line, &mut problems);
    home_paths(line, &mut problems);
    server_paths(line, &mut problems);
    ticket_number(line, &mut problems);
    log_author(line, &mut problems);
    module_fixtures(line, &mut problems);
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
                '"' | '\''
                    | '`'
                    | '('
                    | '='
                    | ','
                    | ' '
                    | '\t'
                    | '['
                    | '{'
                    | '<'
                    | '>'
                    | '|'
                    | ':'
                    | '/'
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
                    '"' | '\'' | '`' | ')' | ',' | ';' | ']' | '}' | ' ' | '\t' | '\n' | '@'
                )
            {
                end += 1;
            }
            let raw: String = chars[index..end].iter().collect();
            if !drive_allowed(&collapse_backslashes(&raw)) {
                problems.push("drive path outside a placeholder root".into());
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
        return user == "ann" || user == "example" || user == "ann@example.com";
    }
    true
}

/// `/home/<name>` and `/Users/<name>`: only the placeholder accounts.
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
                problems.push("home folder outside the placeholder accounts".into());
            }
        }
    }
}

/// An absolute server path such as `/srv/cvs/project/...` must put a sample module
/// directly under one of [`SERVER_ROOTS`].
fn server_paths(line: &str, problems: &mut Vec<String>) {
    for prefix in ["/srv/", "/var/", "/opt/", "/data/"] {
        let mut rest = line;
        while let Some(at) = rest.find(prefix) {
            rest = &rest[at..];
            let path: String = rest
                .chars()
                .take_while(|ch| {
                    !matches!(
                        ch,
                        '"' | '\'' | '`' | ')' | ',' | ';' | ']' | '}' | ' ' | '\t'
                    )
                })
                .collect();
            rest = &rest[path.len().max(1)..];
            // A bare prefix such as "/var/" is a rule constant, not a path.
            if path.ends_with('/') {
                continue;
            }
            if !server_allowed(&path) {
                problems.push("server path outside a sample repository".into());
            }
        }
    }
}

fn server_allowed(path: &str) -> bool {
    let path = path.trim_end_matches([',', ')', '"']);
    for root in SERVER_ROOTS {
        if path == *root {
            return true;
        }
        if let Some(rest) = path.strip_prefix(&format!("{root}/")) {
            let first = rest.split('/').next().unwrap_or_default();
            return SAMPLE_MODULES.contains(&first);
        }
    }
    false
}

/// A work ticket number, five to eight digits and a counter, which never belongs in a
/// fixture.
fn ticket_number(line: &str, problems: &mut Vec<String>) {
    let chars: Vec<char> = line.chars().collect();
    for (at, ch) in chars.iter().enumerate() {
        if *ch != '-' {
            continue;
        }
        let before = digits_before(&chars, at);
        let after = digits_after(&chars, at);
        if (5..=8).contains(&before) && (1..=4).contains(&after) {
            problems.push("ticket-like number".into());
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

/// Drop the newline a `CVS/Repository` fixture writes, in its escaped or real form.
fn trim_line_end(value: &str) -> &str {
    let mut value = value;
    loop {
        if let Some(rest) = value
            .strip_suffix("\\n")
            .or_else(|| value.strip_suffix("\\r"))
        {
            value = rest;
        } else if let Some(rest) = value
            .strip_suffix('\n')
            .or_else(|| value.strip_suffix('\r'))
        {
            value = rest;
        } else {
            return value;
        }
    }
}

/// A `cvs log` author, in a reply fixture or assigned in a test.
fn log_author(line: &str, problems: &mut Vec<String>) {
    if line.trim_start().starts_with("//") {
        return; // A doc comment shows the shape with an ellipsis, not a value.
    }
    if line.contains("author:") && line.contains("state:") {
        if let Some(at) = line.find("author:") {
            let rest = &line[at + "author:".len()..];
            let stop = rest.find(';').unwrap_or(rest.len());
            check_person(&rest[..stop], problems);
        }
    }
    if let Some(at) = line.find(".author = ") {
        if let Some(value) = quoted(&line[at + ".author = ".len()..], true) {
            check_person(&value, problems);
        }
    }
    if let Some(at) = line.find("author:") {
        let rest = &line[at + "author:".len()..];
        if let Some(value) = quoted(rest, true) {
            check_person(&value, problems);
        }
    }
}

fn check_person(value: &str, problems: &mut Vec<String>) {
    let name = value.trim();
    if name.is_empty() {
        return;
    }
    // A struct field (`author: String`) is code, not a fixture value.
    if !name.chars().all(|ch| ch.is_ascii_alphanumeric()) {
        problems.push("author must be ann or bob, not a real name".into());
        return;
    }
    if !PEOPLE.contains(&name) {
        problems.push("author must be ann or bob".into());
    }
}

/// Read a quoted string that starts within `text`. With `immediate`, only spaces may
/// stand between `text`'s start and the quote; the helper then returns `None` for code
/// such as `author: String::new()`.
fn quoted(text: &str, immediate: bool) -> Option<String> {
    let at = text.find('"')?;
    if immediate && !text[..at].trim().is_empty() {
        return None;
    }
    let rest = &text[at + 1..];
    let stop = rest.find('"')?;
    Some(rest[..stop].to_string())
}

/// A repository fixture is passed in many shapes; every one of them must name a sample
/// module. The module is the first quoted argument that is not a CVSROOT or a path.
fn module_fixtures(line: &str, problems: &mut Vec<String>) {
    for site in MODULE_SITES {
        let Some(at) = line.find(site) else {
            continue;
        };
        let mut rest = &line[at + site.len()..];
        loop {
            let Some(quote) = rest.find('"') else {
                break;
            };
            let after = &rest[quote + 1..];
            let Some(stop) = after.find('"') else {
                break;
            };
            let value = &after[..stop];
            rest = &after[stop + 1..];
            if value.starts_with(':') || looks_like_path(value) {
                continue; // A CVSROOT or a server path, not a module.
            }
            let value = trim_line_end(value);
            if value.contains(['{', '}']) {
                break; // A format argument, not a fixture.
            }
            let first = value.split('/').next().unwrap_or("");
            if value != "." && !SAMPLE_MODULES.contains(&first) {
                problems.push("repository fixture outside a sample module".into());
            }
            break;
        }
    }
}

/// Whether a quoted argument names a machine path rather than a module.
fn looks_like_path(value: &str) -> bool {
    if value.starts_with('/') || value.starts_with('\\') {
        return true;
    }
    let mut chars = value.chars();
    matches!((chars.next(), chars.next()), (Some(letter), Some(':')) if letter.is_ascii_alphabetic())
}

#[test]
fn a_real_drive_path_is_refused() {
    // Built in two parts so this file does not carry the path it refuses.
    let line = format!(r#"let dir = "{}:\team\project\src";"#, "C");
    assert_once(&line, "drive path");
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
fn a_real_home_folder_is_refused() {
    let line = format!("const P: &str = \"/home/{}/repo\";", "somebody");
    assert_once(&line, "home folder");
}

#[test]
fn a_real_server_path_is_refused() {
    let line = format!("\"/srv/cvs/project/{}/module/a.txt,v\"", "SomeCorp");
    assert_once(&line, "server path");
}

#[test]
fn a_real_author_is_refused() {
    for line in [
        format!(".author = \"{}\";", "jdoe"),
        format!("state.history.author = \"{}\";", "jdoe"),
        format!("let node = Node {{ author: \"{}\" }};", "张伟"),
    ] {
        assert_once(&line, "author");
    }
}

#[test]
fn a_real_repository_is_refused() {
    // A lowercase real tree is the shape the old rule missed.
    for line in [
        format!("app.repository = \"{}\";", "crm/product/scripts"),
        format!("server_cache::key(root, \"{}\");", "crm/product"),
    ] {
        assert!(!inspect(&line).is_empty(), "{line} was accepted");
    }
}

#[test]
fn a_ticket_number_is_refused() {
    // Built in two parts so this file does not carry a real-looking number.
    let line = format!(
        "let message = \"{} 合并说明\";",
        format!("{}-{}", "712345", "2")
    );
    assert_once(&line, "ticket");
}

#[test]
fn a_placeholder_version_is_accepted() {
    for line in [
        "let tag = \"release_1_4\";",
        "date: 2026-11-26 15:36;",
        "let root = \":pserver:ann@host:/repo\";",
        "app.repository = \"sampleproj/scripts\";",
        "let mut parser = Parser::new(\"sampleproj/docs\", \"/srv/cvs/project\");",
        "date: 2026/11/19 09:41:13;  author: ann;  state: Exp;",
    ] {
        assert!(inspect(line).is_empty(), "{line}: {:?}", inspect(line));
    }
}

/// Assert that `line` breaks exactly the rule whose name starts with `rule`.
fn assert_once(line: &str, rule: &str) {
    let found = inspect(line);
    assert_eq!(found.len(), 1, "{line}: {:?}", found);
    assert!(found[0].starts_with(rule), "{line}: {:?}", found);
}
