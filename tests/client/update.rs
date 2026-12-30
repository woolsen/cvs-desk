//! `update`, `admin`, and `export`.

use std::io::{BufReader, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::Command;

use cvsdesk::client::passfile::scramble;

use crate::common::*;

/// A working copy with one subfolder that carries its own `CVS/Tag` and, optionally, an
/// `CVS/Entries.Static` marker. The top folder has no files, so only the subfolder's block
/// can add lines to the wire.
fn working_copy_with_markers(dir: &Path, tag: Option<&str>, static_dir: bool) {
    std::fs::remove_file(dir.join("hello.txt")).unwrap();
    std::fs::write(dir.join("CVS").join("Entries"), "D/sub////\nD\n").unwrap();
    versioned_subfolder(dir, "sub", "mod/sub", "D\n");
    if let Some(tag) = tag {
        std::fs::write(dir.join("sub").join("CVS").join("Tag"), tag).unwrap();
    }
    if static_dir {
        std::fs::write(dir.join("sub").join("CVS").join("Entries.Static"), "").unwrap();
    }
}

#[test]
fn update_tells_the_server_a_subfolders_sticky_tag_and_static_flag() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) = working_session_with(
        "update-sticky",
        &["update"],
        "Sticky Static-directory",
        b"ok\n",
        |dir| working_copy_with_markers(dir, Some("TBRANCH\r\n"), true),
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "Argument --",
            "Directory .",
            "/repo/mod",
            "Directory sub",
            "/repo/mod/sub",
            "Static-directory",
            "Sticky TBRANCH",
            "Directory .",
            "/repo/mod",
            "update"
        ]
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn update_records_the_full_repository_path_for_new_folders() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, _, dir, _) = working_session(
        "update-new-folder-repository",
        &["update", "-d"],
        b"Clear-static-directory new/\n\
          /repo/mod/new\n\
          Clear-static-directory new/deep/\n\
          /repo/mod/new/deep\n\
          Updated new/deep/\n\
          /repo/mod/new/deep/a.txt\n\
          /a.txt/1.2/Tue Nov 24 09:52:53 2026//\n\
          u=rw,g=rw,o=rw\n\
          6\n\
          hello\n\
          ok\n",
        |_| {},
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    let repository = |relative: &str| {
        std::fs::read_to_string(dir.join(relative).join("CVS").join("Repository"))
            .unwrap()
            .trim()
            .to_string()
    };
    assert_eq!(repository("new"), "mod/new");
    assert_eq!(repository("new/deep"), "mod/new/deep");
    assert_eq!(
        text(&std::fs::read(dir.join("new").join("deep").join("a.txt")).unwrap()),
        "hello\n"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn update_treats_a_missing_file_as_lost_and_writes_the_server_entry() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) = working_session(
        "update-lost",
        &["update", "hello.txt"],
        b"Updated ./\n/repo/mod/hello.txt\n/hello.txt/1.2/Tue Nov 24 09:52:53 2026/-kb/\nu=rw,g=rw,o=rw\n6\nhello\nok\n",
        |dir| {
            std::fs::remove_file(dir.join("hello.txt")).unwrap();
        },
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(
        lines.contains(&"Entry /hello.txt/1.1///".to_string()),
        "a missing file is sent as an entry without a status: {lines:?}"
    );
    assert!(
        !lines
            .iter()
            .any(|line| line == "Unchanged hello.txt" || line == "Modified hello.txt"),
        "the server must see the file as lost, not unchanged: {lines:?}"
    );
    assert_eq!(
        std::fs::read(dir.join("hello.txt")).unwrap(),
        b"hello\n",
        "the binary bytes the server sent are written"
    );
    let entries = std::fs::read_to_string(dir.join("CVS").join("Entries")).unwrap();
    assert!(
        entries.contains("/hello.txt/1.2/") && entries.contains("-kb"),
        "the server's entry and keyword mode replace the placeholder: {entries:?}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn update_says_nothing_about_markers_the_server_cannot_read() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) = working_session_with(
        "update-markers-unsupported",
        &["update"],
        "Case Utf8",
        b"ok\n",
        |dir| working_copy_with_markers(dir, Some("TBRANCH\r\n"), true),
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "Argument --",
            "Directory .",
            "/repo/mod",
            "Directory sub",
            "/repo/mod/sub",
            "Directory .",
            "/repo/mod",
            "update"
        ]
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn an_empty_tag_file_sends_no_sticky_request() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) = working_session_with(
        "update-empty-tag",
        &["update"],
        "Sticky Static-directory",
        b"ok\n",
        |dir| working_copy_with_markers(dir, Some("\r\n"), false),
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "Argument --",
            "Directory .",
            "/repo/mod",
            "Directory sub",
            "/repo/mod/sub",
            "Directory .",
            "/repo/mod",
            "update"
        ]
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn admin_sends_the_message_attached_then_the_files() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) = working_session(
        "admin-m",
        &["admin", "-m", "1.1:message", "hello.txt"],
        b"M RCS file: /repo/mod/hello.txt,v\nok\n",
        |dir| record_current_time(dir, "hello.txt", "1.1"),
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "Argument -m1.1:message",
            "Argument --",
            "Directory .",
            "/repo/mod",
            "Entry /hello.txt/1.1///",
            "Unchanged hello.txt",
            "Argument hello.txt",
            "admin"
        ]
    );
    assert!(
        text(&out.stdout).contains("RCS file: /repo/mod/hello.txt,v"),
        "{}",
        text(&out.stdout)
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn admin_refuses_strict_and_nonstrict_locking_together() {
    let (out, dir) = failing_command("admin-lu", &["admin", "-L", "-U", "hello.txt"], |_| {});
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr).contains("-U and -L are incompatible"),
        "{}",
        text(&out.stderr)
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn admin_sends_a_multiline_description_with_argumentx() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) = working_session(
        "admin-t",
        &["admin", "-t-first line\nsecond line", "hello.txt"],
        b"ok\n",
        |dir| record_current_time(dir, "hello.txt", "1.1"),
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(lines[0], "Argument -t-first line");
    assert_eq!(lines[1], "Argumentx second line");
    assert_eq!(lines[2], "Argument --");
    assert!(lines.contains(&"Argument hello.txt".to_string()));
    assert_eq!(lines.last().map(String::as_str), Some("admin"));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn export_sends_the_export_request_and_writes_no_cvs_folder() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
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
            .write_all(b"Valid-requests Root Valid-responses expand-modules\nok\n")
            .unwrap();
        assert_eq!(line(&mut reader), "UseUnchanged");

        assert_eq!(line(&mut reader), "Argument mod");
        assert_eq!(line(&mut reader), "Directory .");
        assert_eq!(line(&mut reader), "/repo");
        assert_eq!(line(&mut reader), "expand-modules");
        writer.write_all(b"Module-expansion mod\nok\n").unwrap();

        assert_eq!(line(&mut reader), "Argument -N");
        assert_eq!(line(&mut reader), "Argument -r");
        assert_eq!(line(&mut reader), "Argument T1");
        assert_eq!(line(&mut reader), "Argument --");
        assert_eq!(line(&mut reader), "Argument mod");
        assert_eq!(line(&mut reader), "Directory .");
        assert_eq!(line(&mut reader), "/repo");
        assert_eq!(line(&mut reader), "export");

        writer
            .write_all(
                b"E cvs server: Exporting mod\n\
                  M U mod/hello.txt\n\
                  Created mod/\n/repo/mod/hello.txt\n/hello.txt/1.1///\nu=rw,g=rw,o=rw\n3\none",
            )
            .unwrap();
        writer.write_all(b"ok\n").unwrap();
        writer.flush().unwrap();
    });

    let dir = scratch("export");
    let passfile = dir.join(".cvspass");
    let root = format!(":pserver:ann@127.0.0.1:{}:/repo", port);
    let mut pass = root.as_bytes().to_vec();
    pass.push(b' ');
    pass.extend_from_slice(&scramble(b"secret"));
    pass.push(b'\n');
    std::fs::write(&passfile, pass).unwrap();

    let out = Command::new(cvs())
        .env("CVS_PASSFILE", &passfile)
        .current_dir(&dir)
        .args(["-d", &root, "export", "-r", "T1", "mod"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stdout: {}\nstderr: {}",
        text(&out.stdout),
        text(&out.stderr)
    );
    assert_eq!(
        std::fs::read(dir.join("mod").join("hello.txt")).unwrap(),
        b"one"
    );
    assert!(
        !dir.join("mod").join("CVS").exists(),
        "export must not create a CVS folder"
    );
    server.join().unwrap();
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn export_refuses_to_run_inside_a_working_copy() {
    let dir = scratch("export-in-working-copy");
    // The reference refuses when the folder it is about to write already holds a `CVS`
    // entry (checkout.c:553-557); for `export mod` that is `./mod`, not the current folder.
    std::fs::create_dir_all(dir.join("mod").join("CVS")).unwrap();
    std::fs::write(
        dir.join("mod").join("CVS").join("Root"),
        ":pserver:ann@127.0.0.1:1:/repo\n",
    )
    .unwrap();
    std::fs::write(dir.join("mod").join("CVS").join("Repository"), "mod\n").unwrap();
    let out = Command::new(cvs())
        .current_dir(&dir)
        .env_remove("CVSROOT")
        .args([
            "-d",
            ":pserver:ann@127.0.0.1:1:/repo",
            "export",
            "-r",
            "T1",
            "mod",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr).contains("cannot export into a working directory"),
        "{}",
        text(&out.stderr)
    );
    std::fs::remove_dir_all(&dir).ok();
}
