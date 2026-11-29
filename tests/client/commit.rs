//! `commit`: base forgetting and the message editor.

use std::io::{BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;

use cvsdesk::client::passfile::scramble;

use crate::common::*;

/// An editor that leaves `edited message` in the message file, and a copy of what it was
/// given, so a test can see the template the client put there.
fn message_editor(dir: &Path) -> (String, PathBuf) {
    let seen = dir.join("seen.txt");
    #[cfg(windows)]
    let editor = {
        let script = dir.join("editor.cmd");
        std::fs::write(
            &script,
            "@echo off\r\ncopy /y \"%~1\" \"%~dp0seen.txt\" >nul\r\n> \"%~1\" echo edited message\r\n",
        )
        .unwrap();
        format!("cmd /c {}", script.display())
    };
    #[cfg(unix)]
    let editor = {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join("editor.sh");
        std::fs::write(
            &script,
            "#!/bin/sh\ncp \"$1\" \"$(dirname \"$0\")/seen.txt\"\nprintf 'edited message\\n' > \"$1\"\n",
        )
        .unwrap();
        let mut perms = std::fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script, perms).unwrap();
        format!("sh {}", script.display())
    };
    (editor, seen)
}

#[test]
fn commit_forgets_the_base_for_the_files_it_accepts() {
    let (out, lines, dir, _) = working_session(
        "commit-base",
        &["commit", "-m", "change", "hello.txt"],
        b"Checked-in ./\n/repo/mod/hello.txt\n/hello.txt/1.2//\nok\n",
        |dir| {
            let base = dir.join("CVS").join("Base");
            std::fs::create_dir_all(&base).unwrap();
            std::fs::write(base.join("hello.txt"), b"hello\n").unwrap();
            std::fs::write(dir.join("CVS").join("Baserev"), "Bhello.txt/1.1/\n").unwrap();
        },
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(lines.last().map(String::as_str), Some("ci"));
    assert!(!dir.join("CVS").join("Base").join("hello.txt").exists());
    let baserev = std::fs::read_to_string(dir.join("CVS").join("Baserev")).unwrap_or_default();
    assert!(!baserev.contains("Bhello.txt/"), "{}", baserev);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn commit_without_m_starts_the_editor_and_sends_what_it_wrote() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let root = format!(":pserver:ann@127.0.0.1:{}:/repo", port);
    let server = std::thread::spawn(move || {
        let Some(stream) = accept_within(&listener) else {
            return Vec::new();
        };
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
            .write_all(b"Valid-requests Root Valid-responses\nok\n")
            .unwrap();
        assert_eq!(line(&mut reader), "UseUnchanged");
        let mut lines = Vec::new();
        loop {
            let text = line(&mut reader);
            let done = text == "ci";
            lines.push(text);
            if done {
                break;
            }
        }
        writer.write_all(b"ok\n").unwrap();
        writer.flush().unwrap();
        lines
    });

    let dir = working_copy("commit-editor", &root);
    std::fs::write(dir.join("CVS").join("Template"), "bug id:\n").unwrap();
    let (editor, seen) = message_editor(&dir);
    let pass_dir = scratch("commit-editor-pass");
    let passfile = pass_dir.join(".cvspass");
    let mut pass = root.as_bytes().to_vec();
    pass.push(b' ');
    pass.extend_from_slice(&scramble(b"secret"));
    pass.push(b'\n');
    std::fs::write(&passfile, pass).unwrap();

    let out = Command::new(cvs())
        .env("CVS_PASSFILE", &passfile)
        .env("EDITOR", &editor)
        .env_remove("VISUAL")
        .env_remove("CVSEDITOR")
        .current_dir(&dir)
        .args(["-d", &root, "commit"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stdout: {}\nstderr: {}",
        text(&out.stdout),
        text(&out.stderr)
    );
    let seen = std::fs::read_to_string(&seen)
        .unwrap()
        .replace("\r\n", "\n");
    assert!(
        seen.starts_with("bug id:\n"),
        "the template should open the editor text:\n{}",
        seen
    );
    assert!(
        seen.contains("CVS: Enter Log."),
        "the instructions should follow the template:\n{}",
        seen
    );
    let lines = server.join().unwrap();
    let message = lines
        .iter()
        .position(|line| line == "Argument -m")
        .expect("the message option is sent");
    assert_eq!(lines[message + 1], "Argument edited message");
    assert_eq!(lines.last().map(String::as_str), Some("ci"));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::remove_dir_all(&pass_dir).ok();
}
