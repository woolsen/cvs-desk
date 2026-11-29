//! `import`: uploads, ignore rules, keywords, and merge hints.

use std::io::{BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;

use cvsdesk::client::passfile::scramble;
use cvsdesk::client::work::codec;

use crate::common::*;

struct ImportWire {
    lines: Vec<String>,
    files: Vec<(String, Vec<u8>)>,
}

/// Run one `import` against a fake pserver that reads the whole upload, mode lines and file
/// contents included, and answers `ok`.
fn run_import(
    name: &str,
    args: &[&str],
    capabilities: &'static str,
    reply: &'static [u8],
    prepare: impl FnOnce(&Path),
) -> (std::process::Output, ImportWire, PathBuf) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let root = format!(":pserver:ann@127.0.0.1:{}:/repo", port);
    let server = std::thread::spawn(move || {
        let mut wire = ImportWire {
            lines: Vec::new(),
            files: Vec::new(),
        };
        let Some(stream) = accept_within(&listener) else {
            return wire;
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
        let valid = line(&mut reader);
        assert!(valid.starts_with("Valid-responses "));
        assert!(
            valid.split_whitespace().any(|name| name == "MT"),
            "the client must advertise MT for the server to send a merge hint: {}",
            valid
        );
        assert_eq!(line(&mut reader), "valid-requests");
        writer
            .write_all(
                format!("Valid-requests Root Valid-responses {}\nok\n", capabilities).as_bytes(),
            )
            .unwrap();
        assert_eq!(line(&mut reader), "UseUnchanged");
        if capabilities.contains("Case") {
            assert_eq!(line(&mut reader), "Case");
        }
        if capabilities.contains("Utf8") {
            assert_eq!(line(&mut reader), "Utf8");
        }

        loop {
            let text = line(&mut reader);
            if text == "import" {
                wire.lines.push(text);
                break;
            }
            if let Some(file) = text.strip_prefix("Modified ") {
                let _mode = line(&mut reader);
                let length: usize = line(&mut reader).parse().unwrap();
                let mut content = vec![0u8; length];
                reader.read_exact(&mut content).unwrap();
                wire.lines.push(format!("Modified {}", file));
                wire.files.push((file.to_string(), content));
            } else {
                wire.lines.push(text);
            }
        }
        writer.write_all(reply).unwrap();
        writer.flush().unwrap();
        wire
    });

    let dir = scratch(name);
    prepare(&dir);
    let pass_dir = scratch(&format!("{}-pass", name));
    let home = scratch(&format!("{}-home", name));
    let passfile = pass_dir.join(".cvspass");
    let mut pass = root.as_bytes().to_vec();
    pass.push(b' ');
    pass.extend_from_slice(&scramble(b"secret"));
    pass.push(b'\n');
    std::fs::write(&passfile, pass).unwrap();

    let out = Command::new(cvs())
        .env("CVS_PASSFILE", &passfile)
        // The ignore list reads the home folder and CVSIGNORE; a test must not inherit the
        // machine's own `.cvsignore`.
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env_remove("CVSIGNORE")
        .current_dir(&dir)
        .args(["-d", &root])
        .args(args)
        .output()
        .unwrap();
    let wire = server.join().unwrap();
    std::fs::remove_dir_all(&pass_dir).ok();
    std::fs::remove_dir_all(&home).ok();
    (out, wire, dir)
}

#[test]
fn import_uploads_each_file_under_its_folder() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, wire, dir) = run_import(
        "import-basic",
        &[
            "import",
            "-b",
            "1.2.2",
            "-m",
            "first import",
            "mod",
            "vendor",
            "start",
        ],
        "",
        b"ok\n",
        |dir| {
            std::fs::write(dir.join("hello.txt"), b"one\r\n").unwrap();
            std::fs::create_dir_all(dir.join("sub")).unwrap();
            std::fs::write(dir.join("sub").join("two.txt"), b"two\n").unwrap();
        },
    );
    assert!(
        out.status.success(),
        "stdout: {}\nstderr: {}",
        text(&out.stdout),
        text(&out.stderr)
    );
    assert_eq!(
        wire.lines,
        [
            "Argument -b",
            "Argument 1.2.2",
            "Argument -m",
            "Argument first import",
            "Argumentx ",
            "Argument mod",
            "Argument vendor",
            "Argument start",
            "Directory .",
            "/repo/mod",
            "Modified hello.txt",
            "Directory sub",
            "/repo/mod/sub",
            "Modified two.txt",
            "Directory .",
            "/repo/mod",
            "import"
        ]
    );
    assert_eq!(
        wire.files,
        vec![
            ("hello.txt".to_string(), b"one\n".to_vec()),
            ("two.txt".to_string(), b"two\n".to_vec()),
        ]
    );
    assert!(
        !dir.join("CVS").exists(),
        "import must not create a working copy"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn import_skips_ignored_files_and_folders() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, wire, dir) = run_import(
        "import-ignored",
        &["import", "-m", "import", "mod", "vendor", "start"],
        "",
        b"ok\n",
        |dir| {
            std::fs::write(dir.join(".cvsignore"), "secret.txt\ntemp\n").unwrap();
            std::fs::write(dir.join("hello.txt"), b"one\n").unwrap();
            std::fs::write(dir.join("secret.txt"), b"hidden\n").unwrap();
            std::fs::write(dir.join("build.o"), b"object\n").unwrap();
            std::fs::create_dir_all(dir.join("temp")).unwrap();
            std::fs::write(dir.join("temp").join("x.txt"), b"x\n").unwrap();
        },
    );
    assert!(
        out.status.success(),
        "stdout: {}\nstderr: {}",
        text(&out.stdout),
        text(&out.stderr)
    );
    for skipped in ["secret.txt", "build.o", "temp"] {
        assert!(
            !wire.lines.iter().any(|line| line.contains(skipped))
                && !wire.files.iter().any(|(name, _)| name == skipped),
            "{} should have been ignored:\n{:?}",
            skipped,
            wire.lines
        );
    }
    assert!(wire.files.iter().any(|(name, _)| name == "hello.txt"));
    assert!(
        wire.files.iter().any(|(name, _)| name == ".cvsignore"),
        "the .cvsignore file itself is imported"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn import_k_b_sends_the_keyword_flag_and_keeps_binary_bytes() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, wire, dir) = run_import(
        "import-kb",
        &[
            "import", "-k", "b", "-m", "import", "mod", "vendor", "start",
        ],
        "Kopt",
        b"ok\n",
        |dir| {
            std::fs::write(dir.join("data.bin"), b"a\r\nb").unwrap();
        },
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    let keyword = wire
        .lines
        .iter()
        .position(|line| line == "Argument -k")
        .expect("the keyword option is named");
    assert_eq!(wire.lines[keyword + 1], "Argument b");
    let kopt = wire
        .lines
        .iter()
        .position(|line| line == "Kopt -kb")
        .expect("each file names its keyword mode");
    assert_eq!(wire.lines[kopt + 1], "Modified data.bin");
    assert_eq!(wire.files[0].1, b"a\r\nb");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn import_without_a_vendor_or_release_tag_prints_the_usage() {
    let dir = scratch("import-usage");
    let out = Command::new(cvs())
        .current_dir(&dir)
        .env_remove("CVSROOT")
        .args([
            "-d",
            ":pserver:ann@127.0.0.1:1:/repo",
            "import",
            "-m",
            "x",
            "mod",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr)
            .contains("Usage: cvs import [-d] [-k subst] [-I ign] [-m msg] [-b branch]"),
        "{}",
        text(&out.stderr)
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn import_without_a_message_runs_the_editor_and_aborts_on_eof() {
    // The reference opens the server before it runs the editor (import.c:243-251). An
    // unchanged message then asks the a/c/e/! question; EOF there is fatal (logmsg.c:343-351).
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let Some(stream) = accept_within(&listener) else {
            return;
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
        writer.flush().unwrap();
    });

    let dir = scratch("import-no-message");
    let pass_dir = scratch("import-no-message-pass");
    let passfile = pass_dir.join(".cvspass");
    let root = format!(":pserver:ann@127.0.0.1:{}:/repo", port);
    let mut pass = root.as_bytes().to_vec();
    pass.push(b' ');
    pass.extend_from_slice(&scramble(b"secret"));
    pass.push(b'\n');
    std::fs::write(&passfile, pass).unwrap();
    // An editor that exits without touching the message file.
    let editor = if cfg!(windows) {
        "cmd /c exit 0"
    } else {
        "true"
    };
    let out = Command::new(cvs())
        .env("CVS_PASSFILE", &passfile)
        .env("CVSEDITOR", editor)
        .current_dir(&dir)
        .env_remove("CVSROOT")
        .args(["-d", &root, "import", "mod", "vendor", "start"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let stderr = text(&out.stderr);
    assert!(
        stderr.contains("cvs [import aborted]: aborting"),
        "{}",
        stderr
    );
    assert!(
        text(&out.stdout).contains("Log message unchanged or not specified"),
        "{}",
        text(&out.stdout)
    );
    server.join().unwrap();
    std::fs::remove_dir_all(&dir).ok();
    std::fs::remove_dir_all(&pass_dir).ok();
}

#[test]
fn import_d_records_each_files_own_time() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, wire, dir) = run_import(
        "import-dated",
        &["import", "-d", "-m", "import", "mod", "vendor", "start"],
        "Checkin-time",
        b"ok\n",
        |dir| {
            let file = dir.join("hello.txt");
            std::fs::write(&file, b"one\n").unwrap();
            let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_577_836_800);
            codec::set_file_mtime(&file, time).unwrap();
        },
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    let at = wire
        .lines
        .iter()
        .position(|line| line.starts_with("Checkin-time "))
        .expect("the file time is named");
    assert_eq!(wire.lines[at], "Checkin-time 1 Jan 2020 00:00:00 -0000");
    assert_eq!(wire.lines[at + 1], "Modified hello.txt");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn import_refuses_a_module_outside_the_repository() {
    let dir = scratch("import-outside");
    for module in ["../evil", "/absolute"] {
        let out = Command::new(cvs())
            .current_dir(&dir)
            .env_remove("CVSROOT")
            .args([
                "-d",
                ":pserver:ann@127.0.0.1:1:/repo",
                "import",
                "-m",
                "x",
                module,
                "vendor",
                "start",
            ])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{}", module);
        assert!(
            text(&out.stderr).contains("not relative within the repository"),
            "{}: {}",
            module,
            text(&out.stderr)
        );
    }

    // `a/../b` has no leading backreference (`pathname_levels` is 0), so the reference accepts
    // it (subr.c:187-217, import.c:193) and only the transport can fail.
    let out = Command::new(cvs())
        .current_dir(&dir)
        .env_remove("CVSROOT")
        .args([
            "-d",
            ":pserver:ann@127.0.0.1:1:/repo",
            "import",
            "-m",
            "x",
            "a/../b",
            "vendor",
            "start",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let stderr = text(&out.stderr);
    assert!(
        !stderr.contains("not relative within the repository"),
        "{}",
        stderr
    );
    assert!(
        stderr.contains("connect to 127.0.0.1:1 failed"),
        "{}",
        stderr
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn import_prints_the_merge_command_a_conflicting_import_suggests() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, _, dir) = run_import(
        "import-merge",
        &["import", "-m", "import", "mod", "vendor", "start"],
        "",
        b"M N mod/hello.txt\n\
          MT +importmergecmd\n\
          MT conflicts 2\n\
          MT mergetag1 1.1\n\
          MT mergetag2 1.1.1.1\n\
          MT repository /repo/mod\n\
          MT -importmergecmd\n\
          ok\n",
        |dir| {
            std::fs::write(dir.join("hello.txt"), b"one\n").unwrap();
        },
    );
    assert!(
        out.status.success(),
        "stdout: {}\nstderr: {}",
        text(&out.stdout),
        text(&out.stderr)
    );
    let stdout = text(&out.stdout);
    assert!(
        stdout.contains("2 conflicts created by this import."),
        "{}",
        stdout
    );
    assert!(
        stdout.contains("Use the following command to help the merge:"),
        "{}",
        stdout
    );
    assert!(
        stdout.contains("checkout -j1.1 -j1.1.1.1 /repo/mod"),
        "{}",
        stdout
    );
    std::fs::remove_dir_all(&dir).ok();
}
