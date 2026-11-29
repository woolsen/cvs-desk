//! `release` and its dry-run update report.

use std::io::{BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use cvsdesk::client::passfile::scramble;

use crate::common::*;

/// A fake pserver for `release`. Its report is the reference's child `cvs -n -q update`
/// (release.c:135-146), so the first connection carries that request and a second one carries
/// `Argument`/`release` after the user answers.
fn release_session(
    name: &str,
    args: &[&str],
    scan_reply: &'static [u8],
    reply: &'static [u8],
    input: &[u8],
    prepare: impl FnOnce(&Path),
) -> (std::process::Output, Vec<String>, Vec<String>, PathBuf) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let root = format!(":pserver:ann@127.0.0.1:{}:/repo", port);
    let server = std::thread::spawn(move || {
        let password = scrambled_secret();
        let mut scan_lines = Vec::new();
        let mut release_lines = Vec::new();

        // The dry-run update: `cvs -n -q update`, with the global options it implies.
        let Some(stream) = accept_within(&listener) else {
            return (scan_lines, release_lines);
        };
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut writer = stream;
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
            .write_all(b"Valid-requests Root Valid-responses Global_option Case Utf8\nok\n")
            .unwrap();
        assert_eq!(line(&mut reader), "Global_option -n");
        assert_eq!(line(&mut reader), "Global_option -q");
        assert_eq!(line(&mut reader), "UseUnchanged");
        assert_eq!(line(&mut reader), "Case");
        assert_eq!(line(&mut reader), "Utf8");
        loop {
            let text = line(&mut reader);
            let done = text == "update";
            scan_lines.push(text);
            if done {
                break;
            }
        }
        writer.write_all(scan_reply).unwrap();
        writer.flush().unwrap();
        drop(writer);

        // A "no" answer ends the command; the reference sends no release request then.
        let Some(stream) = accept_for(&listener, std::time::Duration::from_secs(2)) else {
            return (scan_lines, release_lines);
        };
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut writer = stream;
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
        loop {
            let text = line(&mut reader);
            let done = text == "release";
            release_lines.push(text);
            if done {
                break;
            }
        }
        writer.write_all(reply).unwrap();
        writer.flush().unwrap();
        (scan_lines, release_lines)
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
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let out = child.wait_with_output().unwrap();
    let (scan_lines, release_lines) = server.join().unwrap();
    std::fs::remove_dir_all(&pass_dir).ok();
    (out, scan_lines, release_lines, dir)
}

#[test]
fn release_reports_altered_files_and_sends_the_release_request() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, scan, lines, dir) = release_session(
        "release-altered",
        &["release", "."],
        b"M M hello.txt\nok\n",
        b"ok\n",
        b"y\n",
        |dir| {
            // The dry-run update must see one local change to report `M hello.txt`.
            std::fs::write(dir.join("hello.txt"), "changed\n").unwrap();
        },
    );
    assert!(
        out.status.success(),
        "stdout: {}\nstderr: {}",
        text(&out.stdout),
        text(&out.stderr)
    );
    assert_eq!(scan.last().map(String::as_str), Some("update"));
    assert_eq!(
        scan[0], "Argument --",
        "the update request starts with the separator"
    );
    let stdout = text(&out.stdout);
    assert!(
        stdout.contains("M hello.txt"),
        "the update report should name the altered file:\n{}",
        stdout
    );
    assert!(
        stdout.contains("You have [1] altered files in this repository."),
        "{}",
        stdout
    );
    assert!(
        stdout.contains("Are you sure you want to release directory `.': "),
        "{}",
        stdout
    );
    assert_eq!(lines, ["Argument .", "release"]);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn release_declined_by_the_user_sends_no_release_request() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    // The reference runs its dry-run update before it asks (release.c:193-235), so the scan
    // connection still happens; a "no" answer must stop before the release request.
    let (out, scan, release, dir) = release_session(
        "release-declined",
        &["release", "."],
        b"ok\n",
        b"ok\n",
        b"n\n",
        |_| {},
    );
    assert!(
        out.status.success(),
        "stdout: {}\nstderr: {}",
        text(&out.stdout),
        text(&out.stderr)
    );
    assert_eq!(scan.last().map(String::as_str), Some("update"));
    assert!(
        release.is_empty(),
        "a declined release must not send the request: {:?}",
        release
    );
    assert!(
        text(&out.stderr).contains("** `release' aborted by user choice."),
        "{}",
        text(&out.stderr)
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn release_d_deletes_the_folder_it_released() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, scan, lines, dir) = release_session(
        "release-delete",
        &["release", "-d", "sub"],
        b"M M one.txt\nok\n",
        b"ok\n",
        b"y\n",
        |dir| {
            versioned_subfolder(
                dir,
                "sub",
                "mod/sub",
                "/one.txt/1.1/Tue Nov 24 09:53:00 2026//\nD\n",
            );
            std::fs::write(dir.join("sub").join("one.txt"), "changed\n").unwrap();
        },
    );
    assert!(
        out.status.success(),
        "stdout: {}\nstderr: {}",
        text(&out.stdout),
        text(&out.stderr)
    );
    assert_eq!(scan.last().map(String::as_str), Some("update"));
    assert!(
        text(&out.stdout)
            .contains("Are you sure you want to release (and delete) directory `sub': "),
        "{}",
        text(&out.stdout)
    );
    assert_eq!(lines, ["Argument sub", "release"]);
    assert!(
        !dir.join("sub").exists(),
        "the released folder should be gone"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn release_without_a_directory_prints_the_usage() {
    let dir = scratch("release-usage");
    let out = Command::new(cvs())
        .current_dir(&dir)
        .env_remove("CVSROOT")
        .args(["-d", ":pserver:ann@127.0.0.1:1:/repo", "release"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr).contains("Usage: cvs release [-d] directories..."),
        "{}",
        text(&out.stderr)
    );
    std::fs::remove_dir_all(&dir).ok();
}
