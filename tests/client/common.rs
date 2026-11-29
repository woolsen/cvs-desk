//! Shared fixtures: the built `cvs` binary, scratch folders, and fake pservers.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use cvsdesk::client::passfile::scramble;
use cvsdesk::client::work::codec;

/// `CVS_PASSFILE` is process-wide; tests that use it take turns.
pub(crate) static ENV_LOCK: Mutex<()> = Mutex::new(());

pub(crate) fn cvs() -> &'static str {
    env!("CARGO_BIN_EXE_cvs")
}

/// What the server sees for the test password; it unscrambles it before checking.
pub(crate) fn scrambled_secret() -> String {
    String::from_utf8(scramble(b"secret")).unwrap()
}

pub(crate) fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "cvsdesk-cli-{}-{}-{}",
        std::process::id(),
        name,
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Read one protocol line from the fake server's client. A closed pipe ends the test with a
/// clear message: without this, a loop that waits for a request the client never sends would
/// read `""` forever and grow its line list until the process runs out of memory.
pub(crate) fn line<R: BufRead>(reader: &mut R) -> String {
    let mut text = String::new();
    let read = reader.read_line(&mut text).unwrap();
    assert!(
        read != 0,
        "the client closed the connection before sending the expected line"
    );
    text.trim_end_matches(['\r', '\n']).to_string()
}

/// Accept one connection, or give up after ten seconds so a client that never connects (a
/// command this build does not dispatch yet) fails its assertion instead of hanging the run.
pub(crate) fn accept_within(listener: &TcpListener) -> Option<std::net::TcpStream> {
    accept_for(listener, std::time::Duration::from_secs(10))
}

pub(crate) fn accept_for(
    listener: &TcpListener,
    wait: std::time::Duration,
) -> Option<std::net::TcpStream> {
    listener.set_nonblocking(true).unwrap();
    let deadline = std::time::Instant::now() + wait;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                // Windows hands back a socket that inherited the listener's non-blocking flag.
                stream.set_nonblocking(false).unwrap();
                return Some(stream);
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if std::time::Instant::now() > deadline {
                    return None;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(e) => panic!("accept failed: {}", e),
        }
    }
}

/// The reference's text for a local midnight, in UTC: `31 Dec 2019 16:00:00 -0000`.
pub(crate) fn local_midnight(year: i32, month: u32, day: u32) -> String {
    use chrono::{Local, NaiveDate, TimeZone};
    let naive = NaiveDate::from_ymd_opt(year, month, day)
        .unwrap()
        .and_hms_opt(0, 0, 0)
        .unwrap();
    let utc = Local
        .from_local_datetime(&naive)
        .single()
        .unwrap()
        .with_timezone(&chrono::Utc);
    format!("{} -0000", utc.format("%-d %b %Y %H:%M:%S"))
}

pub(crate) fn text(output: &[u8]) -> String {
    String::from_utf8_lossy(output).replace("\r\n", "\n")
}

/// A fresh working copy of module `mod` with `hello.txt` at revision 1.1.
pub(crate) fn working_copy(name: &str, root: &str) -> PathBuf {
    let dir = scratch(name);
    std::fs::create_dir_all(dir.join("CVS")).unwrap();
    std::fs::write(dir.join("CVS").join("Root"), format!("{}\n", root)).unwrap();
    std::fs::write(dir.join("CVS").join("Repository"), "mod\n").unwrap();
    std::fs::write(
        dir.join("CVS").join("Entries"),
        "/hello.txt/1.1/Tue Nov 24 09:52:53 2026//\nD\n",
    )
    .unwrap();
    std::fs::write(dir.join("hello.txt"), "hello\n").unwrap();
    dir
}

/// Give `name` an entry whose date is the file's own time, so a state line says `Unchanged`.
pub(crate) fn record_current_time(dir: &Path, name: &str, revision: &str) {
    let date = codec::asctime(
        std::fs::metadata(dir.join(name))
            .unwrap()
            .modified()
            .unwrap(),
    );
    std::fs::write(
        dir.join("CVS").join("Entries"),
        format!("/{}/{}/{date}//\nD\n", name, revision),
    )
    .unwrap();
}

/// A versioned subfolder with its own repository path and index, for nested tests.
pub(crate) fn versioned_subfolder(dir: &Path, name: &str, repository: &str, entries: &str) {
    let folder = dir.join(name);
    std::fs::create_dir_all(folder.join("CVS")).unwrap();
    std::fs::write(
        folder.join("CVS").join("Repository"),
        format!("{}\n", repository),
    )
    .unwrap();
    std::fs::write(folder.join("CVS").join("Entries"), entries).unwrap();
}

/// Run one working-copy command against a fake pserver.
///
/// The fake server offers `Case` and `Utf8`, reads the opening requests, then collects every
/// line up to the command name and writes `reply`. The work folder is filled by `prepare` and
/// handed back so a test can inspect what the command wrote.
pub(crate) fn working_session(
    name: &str,
    args: &[&str],
    reply: &'static [u8],
    prepare: impl FnOnce(&Path),
) -> (std::process::Output, Vec<String>, PathBuf, String) {
    working_session_with(name, args, "Case Utf8", reply, prepare)
}

/// The same, but with the capabilities this fake server offers. The client reads them to
/// decide which optional prologue lines and folder markers it may send (`Case`, `Utf8`,
/// `Sticky`, `Static-directory`).
pub(crate) fn working_session_with(
    name: &str,
    args: &[&str],
    capabilities: &'static str,
    reply: &'static [u8],
    prepare: impl FnOnce(&Path),
) -> (std::process::Output, Vec<String>, PathBuf, String) {
    session_run(name, args, capabilities, reply, prepare)
}

pub(crate) fn session_run(
    name: &str,
    args: &[&str],
    capabilities: &'static str,
    reply: &'static [u8],
    prepare: impl FnOnce(&Path),
) -> (std::process::Output, Vec<String>, PathBuf, String) {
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
        let mut lines = Vec::new();
        loop {
            let text = line(&mut reader);
            let done = matches!(
                text.as_str(),
                "add"
                    | "remove"
                    | "tag"
                    | "rtag"
                    | "update"
                    | "diff"
                    | "ci"
                    | "admin"
                    | "release"
                    | "import"
                    | "noop"
            );
            lines.push(text);
            if done {
                break;
            }
        }
        writer.write_all(reply).unwrap();
        writer.flush().unwrap();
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
        .args(args);
    let out = command.output().unwrap();
    let lines = server.join().unwrap();
    std::fs::remove_dir_all(&pass_dir).ok();
    (out, lines, dir, root)
}

/// Run a command that must fail before any connection is attempted.
pub(crate) fn failing_command(
    name: &str,
    args: &[&str],
    prepare: impl FnOnce(&Path),
) -> (std::process::Output, PathBuf) {
    let dir = working_copy(name, ":pserver:ann@127.0.0.1:1:/repo");
    prepare(&dir);
    let out = Command::new(cvs())
        .current_dir(&dir)
        .env_remove("CVSROOT")
        .args(["-d", ":pserver:ann@127.0.0.1:1:/repo"])
        .args(args)
        .output()
        .unwrap();
    (out, dir)
}
