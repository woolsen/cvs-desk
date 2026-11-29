//! The command line surface: version, help, `noop`, rootless errors, aliases, and
//! unknown commands.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::process::Command;
use std::sync::mpsc;

use cvsdesk::client::passfile::scramble;

use crate::common::*;

#[test]
fn version_needs_no_server_and_names_the_protocol_it_speaks() {
    let out = Command::new(cvs()).arg("--version").output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("Concurrent Versions System"), "{}", text);
    assert!(text.contains("1.11.1.3"), "{}", text);
}

#[test]
fn help_commands_lists_the_commands_that_exist() {
    let out = Command::new(cvs()).arg("--help-commands").output().unwrap();
    // CVS itself exits 1 for help, so callers that ignore the code still see the text.
    assert_eq!(out.status.code(), Some(1));
    let text = String::from_utf8_lossy(&out.stdout);
    for name in ["login", "logout", "noop", "version"] {
        assert!(text.contains(name), "{} missing from:\n{}", name, text);
    }
}

#[test]
fn a_pserver_noop_goes_through_the_real_handshake() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = mpsc::channel();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut writer = stream;
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line.trim_end(), "BEGIN AUTH REQUEST");
        line.clear();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line.trim_end(), "/repo");
        line.clear();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line.trim_end(), "ann");
        line.clear();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line.trim_end(), scrambled_secret());
        line.clear();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line.trim_end(), "END AUTH REQUEST");
        writer.write_all(b"I LOVE YOU\n").unwrap();

        line.clear();
        reader.read_line(&mut line).unwrap();
        assert!(line.starts_with("Root /repo"), "{}", line);
        line.clear();
        reader.read_line(&mut line).unwrap();
        assert!(line.starts_with("Valid-responses "), "{}", line);
        line.clear();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line.trim_end(), "valid-requests");
        writer
            .write_all(b"Valid-requests Root Valid-responses noop\nok\n")
            .unwrap();
        line.clear();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line.trim_end(), "UseUnchanged");
        line.clear();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line.trim_end(), "noop");
        writer.write_all(b"ok\n").unwrap();
        writer.flush().unwrap();
        tx.send(()).unwrap();
    });

    let dir = scratch("pserver");
    let passfile = dir.join(".cvspass");
    let root = format!(":pserver:ann@127.0.0.1:{}:/repo", port);
    let mut line = root.as_bytes().to_vec();
    line.push(b' ');
    line.extend_from_slice(&scramble(b"secret"));
    line.push(b'\n');
    std::fs::write(&passfile, line).unwrap();

    let out = Command::new(cvs())
        .env("CVS_PASSFILE", &passfile)
        .args(["-d", &root, "noop"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    rx.recv().unwrap();
    server.join().unwrap();
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_command_with_no_root_says_so_and_fails() {
    let dir = scratch("no-root");
    let out = Command::new(cvs())
        .current_dir(&dir)
        .env_remove("CVSROOT")
        .arg("noop")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(text.contains("No CVSROOT specified"), "{}", text);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn official_aliases_reach_their_commands() {
    for (alias, usage) in [
        ("ann", "Usage: cvs annotate"),
        ("blame", "Usage: cvs annotate"),
        ("get", "Usage:\n  cvs checkout"),
        ("com", "Usage: cvs commit"),
        ("lo", "Usage: cvs log"),
        ("logon", "Usage: cvs login"),
        ("lgn", "Usage: cvs login"),
        ("stat", "Usage: cvs status"),
        ("upd", "Usage: cvs update"),
        ("ve", "Usage: cvs version"),
        ("ver", "Usage: cvs version"),
    ] {
        let out = Command::new(cvs()).arg("-H").arg(alias).output().unwrap();
        assert_eq!(out.status.code(), Some(1), "{}", alias);
        assert!(
            text(&out.stdout).starts_with(usage),
            "{} showed:\n{}",
            alias,
            text(&out.stdout)
        );
    }

    let synonyms = Command::new(cvs()).arg("--help-synonyms").output().unwrap();
    let synonyms = text(&synonyms.stdout);
    for line in [
        "annotate      ann blame",
        "checkout      co get",
        "commit        ci com",
        "log           lo",
        "login         logon lgn",
        "status        st stat",
        "update        up upd",
        "version       ve ver",
    ] {
        assert!(
            synonyms.contains(line),
            "{} missing from:\n{}",
            line,
            synonyms
        );
    }
}

#[test]
fn an_unknown_command_is_named_as_such() {
    let out = Command::new(cvs()).arg("frobnicate").output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr).contains("unknown command: `frobnicate'"),
        "{}",
        text(&out.stderr)
    );
}
