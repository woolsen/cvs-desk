//! `watch`, `edit`, and `unedit`.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use cvsdesk::client::passfile::scramble;

use crate::common::*;

/// One protocol line from the client, or `None` when the pipe has closed.
fn next_line(reader: &mut BufReader<std::net::TcpStream>) -> Option<String> {
    let mut text = String::new();
    let read = reader.read_line(&mut text).ok()?;
    if read == 0 {
        return None;
    }
    Some(text.trim_end_matches(['\r', '\n']).to_string())
}

/// Run one watch-mode command against a fake pserver.
///
/// The fake server offers `Case` and `Utf8`, reads the opening requests, then collects every
/// line up to the request that ends the command: `noop` for `edit` and `unedit`, the
/// `watch-*` request for `watch`. `editors` is answered with `editors_reply`; the closing
/// request is answered with `reply`. `input` is written to the command's stdin.
fn watch_session(
    name: &str,
    args: &[&str],
    reply: &'static [u8],
    editors_reply: &'static [u8],
    input: Option<&[u8]>,
    prepare: impl FnOnce(&Path),
) -> (std::process::Output, Vec<String>, PathBuf) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let root = format!(":pserver:ann@127.0.0.1:{}:/repo", port);
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut writer = stream;
        let password = scrambled_secret();
        for expected in [
            "BEGIN AUTH REQUEST",
            "/repo",
            "ann",
            password.as_str(),
            "END AUTH REQUEST",
        ] {
            assert_eq!(line(&mut reader), expected);
        }
        writer.write_all(b"I LOVE YOU\n").unwrap();
        assert!(line(&mut reader).starts_with("Root /repo"));
        assert!(line(&mut reader).starts_with("Valid-responses "));
        assert_eq!(line(&mut reader), "valid-requests");
        writer
            .write_all(b"Valid-requests Root Valid-responses Case Utf8\nok\n")
            .unwrap();
        assert_eq!(line(&mut reader), "UseUnchanged");
        assert_eq!(line(&mut reader), "Case");
        assert_eq!(line(&mut reader), "Utf8");

        let mut lines = Vec::new();
        while let Some(text) = next_line(&mut reader) {
            if text == "editors" {
                lines.push(text);
                writer.write_all(editors_reply).unwrap();
                writer.flush().unwrap();
                continue;
            }
            let done = matches!(
                text.as_str(),
                "noop" | "watch-on" | "watch-off" | "watch-add" | "watch-remove"
            );
            lines.push(text);
            if done {
                let _ = writer.write_all(reply);
                let _ = writer.flush();
                break;
            }
        }
        lines
    });

    let dir = working_copy(name, &root);
    prepare(&dir);

    let pass_dir = scratch(&format!("{}-pass", name));
    let passfile = pass_dir.join(".cvspass");
    let mut pass = root.as_bytes().to_vec();
    pass.push(b' ');
    pass.extend_from_slice(&scramble(b"secret"));
    pass.push(b'\n');
    std::fs::write(&passfile, pass).unwrap();

    let mut command = Command::new(cvs());
    command
        .env("CVS_PASSFILE", &passfile)
        .current_dir(&dir)
        .args(["-d", &root])
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if input.is_some() {
        command.stdin(Stdio::piped());
    } else {
        command.stdin(Stdio::null());
    }
    let mut child = command.spawn().unwrap();
    if let Some(bytes) = input {
        child.stdin.take().unwrap().write_all(bytes).unwrap();
    }
    let out = child.wait_with_output().unwrap();
    let lines = server.join().unwrap();
    std::fs::remove_dir_all(&pass_dir).ok();
    (out, lines, dir)
}

fn make_readonly(path: &Path) {
    let mut permissions = std::fs::metadata(path).unwrap().permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(path, permissions).unwrap();
}

fn is_readonly(path: &Path) -> bool {
    std::fs::metadata(path).unwrap().permissions().readonly()
}

/// A server answer to a notification: `Notified` names the folder and the file, then `ok`.
const NOTIFIED: &[u8] = b"Notified ./\n/repo/mod/hello.txt\nok\n";

#[test]
fn watch_on_sends_the_folder_block_and_the_request() {
    let (out, lines, dir) = watch_session(
        "watch-on",
        &["watch", "on", "hello.txt"],
        b"ok\n",
        b"ok\n",
        None,
        |dir| record_current_time(dir, "hello.txt", "1.1"),
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "Argument --",
            "Directory .",
            "/repo/mod",
            "Entry /hello.txt/1.1///",
            "Unchanged hello.txt",
            "Argument hello.txt",
            "watch-on"
        ]
    );
    assert!(out.stdout.is_empty() && out.stderr.is_empty());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn watch_off_sends_the_off_request() {
    let (out, lines, dir) = watch_session(
        "watch-off",
        &["watch", "off", "hello.txt"],
        b"ok\n",
        b"ok\n",
        None,
        |dir| record_current_time(dir, "hello.txt", "1.1"),
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(lines.last().map(String::as_str), Some("watch-off"));
    assert_eq!(
        lines,
        [
            "Argument --",
            "Directory .",
            "/repo/mod",
            "Entry /hello.txt/1.1///",
            "Unchanged hello.txt",
            "Argument hello.txt",
            "watch-off"
        ]
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn watch_add_without_an_action_watches_all_three() {
    let (out, lines, dir) = watch_session(
        "watch-add",
        &["watch", "add", "hello.txt"],
        b"ok\n",
        b"ok\n",
        None,
        |dir| record_current_time(dir, "hello.txt", "1.1"),
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "Argument -a",
            "Argument edit",
            "Argument -a",
            "Argument unedit",
            "Argument -a",
            "Argument commit",
            "Argument --",
            "Directory .",
            "/repo/mod",
            "Entry /hello.txt/1.1///",
            "Unchanged hello.txt",
            "Argument hello.txt",
            "watch-add"
        ]
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn watch_add_sends_one_action_per_flag() {
    let (out, lines, dir) = watch_session(
        "watch-add-commit",
        &["watch", "add", "-a", "commit", "hello.txt"],
        b"ok\n",
        b"ok\n",
        None,
        |dir| record_current_time(dir, "hello.txt", "1.1"),
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "Argument -a",
            "Argument commit",
            "Argument --",
            "Directory .",
            "/repo/mod",
            "Entry /hello.txt/1.1///",
            "Unchanged hello.txt",
            "Argument hello.txt",
            "watch-add"
        ]
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn watch_add_takes_repeated_actions_but_not_a_comma_list() {
    let (out, lines, dir) = watch_session(
        "watch-add-two",
        &["watch", "add", "-a", "unedit", "-a", "edit", "hello.txt"],
        b"ok\n",
        b"ok\n",
        None,
        |dir| record_current_time(dir, "hello.txt", "1.1"),
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines[..4],
        [
            "Argument -a",
            "Argument edit",
            "Argument -a",
            "Argument unedit"
        ]
    );
    std::fs::remove_dir_all(&dir).ok();

    let dir = working_copy("watch-add-comma", ":pserver:ann@127.0.0.1:1:/repo");
    let out = Command::new(cvs())
        .current_dir(&dir)
        .env_remove("CVSROOT")
        .args(["-d", ":pserver:ann@127.0.0.1:1:/repo"])
        .args(["watch", "add", "-a", "edit,unedit", "hello.txt"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr).starts_with("Usage: cvs watch "),
        "{}",
        text(&out.stderr)
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn watch_remove_sends_the_remove_request() {
    let (out, lines, dir) = watch_session(
        "watch-remove",
        &["watch", "remove", "-a", "commit", "hello.txt"],
        b"ok\n",
        b"ok\n",
        None,
        |dir| record_current_time(dir, "hello.txt", "1.1"),
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "Argument -a",
            "Argument commit",
            "Argument --",
            "Directory .",
            "/repo/mod",
            "Entry /hello.txt/1.1///",
            "Unchanged hello.txt",
            "Argument hello.txt",
            "watch-remove"
        ]
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn watch_on_with_no_files_names_the_folder_alone() {
    let (out, lines, dir) = watch_session(
        "watch-on-dir",
        &["watch", "on"],
        b"ok\n",
        b"ok\n",
        None,
        |dir| record_current_time(dir, "hello.txt", "1.1"),
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "Argument --",
            "Directory .",
            "/repo/mod",
            "Entry /hello.txt/1.1///",
            "Unchanged hello.txt",
            "watch-on"
        ]
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn watch_l_is_sent_and_r_is_not() {
    let (out, lines, dir) = watch_session(
        "watch-l",
        &["watch", "on", "-l", "hello.txt"],
        b"ok\n",
        b"ok\n",
        None,
        |dir| record_current_time(dir, "hello.txt", "1.1"),
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(lines[0], "Argument -l");
    assert_eq!(lines.last().map(String::as_str), Some("watch-on"));
    assert!(!lines.iter().any(|line| line == "Argument -R"));
    std::fs::remove_dir_all(&dir).ok();

    let (out, lines, dir) = watch_session(
        "watch-r",
        &["watch", "on", "-R", "hello.txt"],
        b"ok\n",
        b"ok\n",
        None,
        |dir| record_current_time(dir, "hello.txt", "1.1"),
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "Argument --",
            "Directory .",
            "/repo/mod",
            "Entry /hello.txt/1.1///",
            "Unchanged hello.txt",
            "Argument hello.txt",
            "watch-on"
        ],
        "-R is the default and must not be sent"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn watch_without_a_subcommand_prints_the_usage() {
    let (out, dir) = failing_command("watch-usage", &["watch"], |_| {});
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr).starts_with(
            "Usage: cvs watch {on|off|add|remove} [-lR] [-a <action>]... [<path>]...\n"
        ),
        "{}",
        text(&out.stderr)
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn watch_refuses_options_before_its_subcommand_and_actions_on_on() {
    for (name, args, complaint) in [
        (
            "watch-l-first",
            vec!["watch", "-l", "on", "hello.txt"],
            None,
        ),
        (
            "watch-on-action",
            vec!["watch", "on", "-a", "commit", "hello.txt"],
            Some("on: invalid option -- a"),
        ),
    ] {
        let (out, dir) = failing_command(name, &args, |_| {});
        assert_eq!(out.status.code(), Some(1));
        let stderr = text(&out.stderr);
        if let Some(complaint) = complaint {
            assert!(stderr.starts_with(complaint), "{}", stderr);
        }
        assert!(
            stderr.contains("Usage: cvs watch {on|off|add|remove}"),
            "{}",
            stderr
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}

#[test]
fn edit_sends_notify_e_and_the_closing_noop() {
    let (out, lines, dir) = watch_session(
        "edit-default",
        &["edit", "hello.txt"],
        NOTIFIED,
        b"ok\n",
        None,
        |dir| make_readonly(&dir.join("hello.txt")),
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(lines[..3], ["Directory .", "/repo/mod", "Notify hello.txt"]);
    let notice: Vec<&str> = lines[3].split('\t').collect();
    assert_eq!(notice.len(), 5, "{}", lines[3]);
    assert_eq!(notice[0], "E");
    assert_eq!(notice[4], "EUC");
    assert_eq!(notice[3], dir.to_string_lossy());
    assert_eq!(lines[4], "noop");
    assert_eq!(lines.len(), 5);
    assert!(out.stdout.is_empty(), "{}", text(&out.stdout));
    assert!(
        !is_readonly(&dir.join("hello.txt")),
        "edit makes the file writable"
    );
    assert_eq!(
        std::fs::read(dir.join("CVS").join("Base").join("hello.txt")).unwrap(),
        b"hello\n",
        "edit keeps the file for unedit"
    );
    let baserev = std::fs::read_to_string(dir.join("CVS").join("Baserev")).unwrap();
    assert!(baserev.contains("Bhello.txt/1.1/"), "{}", baserev);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn edit_l_is_client_side_only() {
    let (out, lines, dir) = watch_session(
        "edit-l",
        &["edit", "-l", "hello.txt"],
        NOTIFIED,
        b"ok\n",
        None,
        |_| {},
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(lines[..3], ["Directory .", "/repo/mod", "Notify hello.txt"]);
    assert!(
        !lines.iter().any(|line| line == "Argument -l"),
        "-l only limits the local walk"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn edit_c_asks_editors_and_stops_when_someone_is_editing() {
    const EDITOR: &[u8] = b"M hello.txt\tann\tWed Nov 25 02:52:56 2026 GMT\thost\tC:/work\nok\n";
    let (out, lines, dir) = watch_session(
        "edit-c",
        &["edit", "-c", "hello.txt"],
        b"ok\n",
        EDITOR,
        None,
        |_| {},
    );
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        lines,
        [
            "Argument --",
            "Directory .",
            "/repo/mod",
            "Entry /hello.txt/1.1///",
            "Is-modified hello.txt",
            "Directory .",
            "/repo/mod",
            "Argument hello.txt",
            "editors",
            "noop"
        ]
    );
    let stdout = text(&out.stdout);
    assert!(stdout.contains("hello.txt\tann"), "{}", stdout);
    assert!(
        text(&out.stderr).contains("cvs [edit aborted]: Files being edited!"),
        "{}",
        text(&out.stderr)
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn unedit_sends_notify_u_and_sets_the_file_read_only() {
    let (out, lines, dir) = watch_session(
        "unedit-default",
        &["unedit", "hello.txt"],
        NOTIFIED,
        b"ok\n",
        None,
        |dir| {
            record_current_time(dir, "hello.txt", "1.1");
            // `unedit` only reports a file that an earlier `edit` put in CVS/Base
            // (edit.c:481-491); without it the reference sends the bare `noop`.
            std::fs::create_dir_all(dir.join("CVS").join("Base")).unwrap();
            std::fs::write(dir.join("CVS").join("Base").join("hello.txt"), b"hello\n").unwrap();
            std::fs::write(dir.join("CVS").join("Baserev"), "Bhello.txt/1.1/\n").unwrap();
        },
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(
        lines.len() >= 5,
        "lines: {:?}\nstderr: {}",
        lines,
        text(&out.stderr)
    );
    assert_eq!(lines[..3], ["Directory .", "/repo/mod", "Notify hello.txt"]);
    let notice: Vec<&str> = lines[3].split('\t').collect();
    assert_eq!(notice.len(), 5, "{}", lines[3]);
    assert_eq!(notice[0], "U");
    assert_eq!(notice[4], "", "unedit carries no watches");
    assert_eq!(lines[4], "noop");
    assert!(is_readonly(&dir.join("hello.txt")));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn unedit_prompts_on_a_modified_file_and_a_declined_answer_leaves_it_alone() {
    let (out, lines, dir) = watch_session(
        "unedit-modified",
        &["unedit", "hello.txt"],
        NOTIFIED,
        b"ok\n",
        None,
        |dir| {
            let base = dir.join("CVS").join("Base");
            std::fs::create_dir_all(&base).unwrap();
            std::fs::write(base.join("hello.txt"), b"hello\n").unwrap();
            std::fs::write(dir.join("CVS").join("Baserev"), "Bhello.txt/1.1/\n").unwrap();
            std::fs::write(dir.join("hello.txt"), b"changed\n").unwrap();
        },
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(lines, ["noop"], "a declined file is not reported");
    assert!(
        text(&out.stdout).contains("hello.txt has been modified; revert changes? "),
        "{}",
        text(&out.stdout)
    );
    assert!(
        !is_readonly(&dir.join("hello.txt")),
        "the declined file keeps its writable bit"
    );
    assert_eq!(
        std::fs::read(dir.join("hello.txt")).unwrap(),
        b"changed\n",
        "the declined file keeps its contents"
    );
    assert!(
        dir.join("CVS").join("Base").join("hello.txt").exists(),
        "a declined unedit keeps the base for a later try"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn unedit_accepts_a_yes_and_marks_the_file_read_only() {
    let (out, lines, dir) = watch_session(
        "unedit-yes",
        &["unedit", "hello.txt"],
        NOTIFIED,
        b"ok\n",
        Some(b"y\n"),
        |dir| {
            let base = dir.join("CVS").join("Base");
            std::fs::create_dir_all(&base).unwrap();
            std::fs::write(base.join("hello.txt"), b"hello\n").unwrap();
            std::fs::write(dir.join("CVS").join("Baserev"), "Bhello.txt/1.1/\n").unwrap();
            std::fs::write(dir.join("hello.txt"), b"changed\n").unwrap();
        },
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(lines[..3], ["Directory .", "/repo/mod", "Notify hello.txt"]);
    assert!(lines[3].starts_with("U\t"), "{}", lines[3]);
    assert_eq!(lines[4], "noop");
    assert_eq!(
        std::fs::read(dir.join("hello.txt")).unwrap(),
        b"hello\n",
        "unedit puts the base copy back"
    );
    assert!(
        !dir.join("CVS").join("Base").join("hello.txt").exists(),
        "the base is consumed"
    );
    assert!(is_readonly(&dir.join("hello.txt")));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn help_names_edit_unedit_and_watch_with_the_reference_text() {
    let commands = Command::new(cvs()).arg("--help-commands").output().unwrap();
    let commands = text(&commands.stdout);
    for line in [
        "        edit         Get ready to edit a watched file",
        "        unedit       Undo an edit command",
        "        watch        Set watches",
    ] {
        assert!(
            commands.contains(line),
            "{} missing from:\n{}",
            line,
            commands
        );
    }

    let synonyms = Command::new(cvs()).arg("--help-synonyms").output().unwrap();
    let synonyms = text(&synonyms.stdout);
    for name in ["edit", "unedit", "watch"] {
        assert!(
            !synonyms.contains(&format!("\n        {:<14}", name)),
            "{} has no synonyms:\n{}",
            name,
            synonyms
        );
    }

    let edit_help = Command::new(cvs()).args(["-H", "edit"]).output().unwrap();
    assert_eq!(
        text(&edit_help.stdout).trim_end_matches('\n'),
        "Usage: cvs edit [-lR] [-a <action>]... [<file>]...\n\
         -l\tLocal directory only, not recursive.\n\
         -R\tProcess directories recursively (default).\n\
         -a\tSpecify action to register for temporary watch, one of:\n\
         \x20 \t`edit', `unedit', `commit', `all', or `none' (defaults to `all').\n\
         (Specify the --help global option for a list of other help options.)"
    );

    let unedit_help = Command::new(cvs()).args(["-H", "unedit"]).output().unwrap();
    assert_eq!(
        text(&unedit_help.stdout).trim_end_matches('\n'),
        "Usage: cvs unedit [-lR] [<file>]...\n\
         -l\tLocal directory only, not recursive.\n\
         -R\tProcess directories recursively (default).\n\
         (Specify the --help global option for a list of other help options.)"
    );

    let watch_help = Command::new(cvs()).args(["-H", "watch"]).output().unwrap();
    assert_eq!(
        text(&watch_help.stdout).trim_end_matches('\n'),
        "Usage: cvs watch {on|off|add|remove} [-lR] [-a <action>]... [<path>]...\n\
         on/off: Turn on/off read-only checkouts of files.\n\
         add/remove: Add or remove notification on actions.\n\
         -l (on/off/add/remove): Local directory only, not recursive.\n\
         -R (on/off/add/remove): Process directories recursively (default).\n\
         -a (add/remove): Specify what actions, one of: `edit', `unedit',\n\
         \x20                `commit', `all', or `none' (defaults to `all').\n\
         (Specify the --help global option for a list of other help options.)"
    );
}
