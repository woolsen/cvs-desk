//! `checkout`: text CRLF, `-kb` bytes, UTC entries, and `-d`.

use std::io::{BufReader, Write};
use std::net::TcpListener;
use std::process::Command;

use cvsdesk::client::passfile::scramble;

use crate::common::*;

#[test]
fn checkout_writes_files_entries_and_times_the_way_cvs_does() {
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
            .write_all(b"Valid-requests Root Valid-responses Case Utf8 expand-modules\nok\n")
            .unwrap();
        assert_eq!(line(&mut reader), "UseUnchanged");
        assert_eq!(line(&mut reader), "Case");
        assert_eq!(line(&mut reader), "Utf8");

        assert_eq!(line(&mut reader), "Argument mod");
        assert_eq!(line(&mut reader), "Directory .");
        assert_eq!(line(&mut reader), "/repo");
        assert_eq!(line(&mut reader), "expand-modules");
        writer.write_all(b"Module-expansion mod\nok\n").unwrap();

        assert_eq!(line(&mut reader), "Argument -N");
        assert_eq!(line(&mut reader), "Argument --");
        assert_eq!(line(&mut reader), "Argument mod");
        assert_eq!(line(&mut reader), "Directory .");
        assert_eq!(line(&mut reader), "/repo");
        assert_eq!(line(&mut reader), "co");

        let mut out = Vec::new();
        out.extend_from_slice(b"E cvs server: Updating mod\n");
        // Both files get the same recorded time; the client must write it as UTC asctime.
        out.extend_from_slice(b"Mod-time 01 Jan 2020 00:00:00 -0000\n");
        out.extend_from_slice(b"M U mod/hello.txt\n");
        out.extend_from_slice(
            b"Created mod/\n/repo/mod/hello.txt\n/hello.txt/1.1///\nu=rw,g=rw,o=rw\n7\none\ntwo",
        );
        out.extend_from_slice(b"Mod-time 01 Jan 2020 00:00:00 -0000\n");
        out.extend_from_slice(b"M U mod/bin.dat\n");
        out.extend_from_slice(
            b"Created mod/\n/repo/mod/bin.dat\n/bin.dat/1.1//-kb/\nu=rw,g=rw,o=rw\n3\na\nb",
        );
        out.extend_from_slice(b"ok\n");
        writer.write_all(&out).unwrap();
        writer.flush().unwrap();
    });

    let dir = scratch("checkout");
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
        .args(["-d", &root, "checkout", "mod"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(stdout.matches("U mod/hello.txt").count(), 1, "{}", stdout);
    assert_eq!(stdout.matches("U mod/bin.dat").count(), 1, "{}", stdout);

    let text = std::fs::read(dir.join("mod").join("hello.txt")).unwrap();
    let expected: &[u8] = if cfg!(windows) {
        b"one\r\ntwo"
    } else {
        b"one\ntwo"
    };
    assert_eq!(text, expected, "text files get the platform line ending");
    let binary = std::fs::read(dir.join("mod").join("bin.dat")).unwrap();
    assert_eq!(binary, b"a\nb", "a -kb file is written byte for byte");

    let entries = std::fs::read_to_string(dir.join("mod").join("CVS").join("Entries")).unwrap();
    let entries = entries.replace("\r\n", "\n");
    assert!(
        entries.contains("/hello.txt/1.1/Wed Jan  1 00:00:00 2020//"),
        "{}",
        entries
    );
    assert!(
        entries.contains("/bin.dat/1.1/Wed Jan  1 00:00:00 2020/-kb/"),
        "{}",
        entries
    );
    let repository =
        std::fs::read_to_string(dir.join("mod").join("CVS").join("Repository")).unwrap();
    assert_eq!(repository.trim_end(), "mod");
    let cvs_root = std::fs::read_to_string(dir.join("mod").join("CVS").join("Root")).unwrap();
    assert_eq!(cvs_root.trim_end(), root);

    server.join().unwrap();
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_checkout_destination_renames_the_top_folder_only_on_disk() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut writer = stream;
        for _ in 0..5 {
            line(&mut reader);
        }
        writer.write_all(b"I LOVE YOU\n").unwrap();
        for _ in 0..3 {
            line(&mut reader);
        }
        writer
            .write_all(b"Valid-requests Root Valid-responses expand-modules\nok\n")
            .unwrap();
        assert_eq!(line(&mut reader), "UseUnchanged");
        for _ in 0..4 {
            line(&mut reader);
        }
        writer.write_all(b"Module-expansion mod\nok\n").unwrap();
        for _ in 0..5 {
            line(&mut reader);
        }
        writer
            .write_all(
                b"M U mod/a.txt\nCreated mod/\n/repo/mod/a.txt\n/a.txt/1.1///\nu=rw,g=rw,o=rw\n2\na\nok\n",
            )
            .unwrap();
        writer.flush().unwrap();
    });

    let dir = scratch("destination");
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
        .args(["-d", &root, "checkout", "-d", "out", "mod"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(dir.join("out").join("a.txt").is_file());
    assert!(!dir.join("mod").exists());
    let repository =
        std::fs::read_to_string(dir.join("out").join("CVS").join("Repository")).unwrap();
    assert_eq!(
        repository.trim_end(),
        "mod",
        "the repository path is not renamed"
    );

    server.join().unwrap();
    std::fs::remove_dir_all(&dir).ok();
}
