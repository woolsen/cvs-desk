//! Wire transport details: `-z` compression and a quiet `diff` ending.

use std::io::{BufReader, Write};
use std::net::TcpListener;
use std::process::Command;

use cvsdesk::client::passfile::scramble;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;

use crate::common::*;

#[test]
fn z_compresses_the_stream_after_the_handshake() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let Some(stream) = accept_within(&listener) else {
            return Vec::new();
        };
        // Read one byte at a time: the compressed stream starts right after the handshake,
        // and a buffered reader would swallow its first bytes.
        let mut reader = BufReader::with_capacity(1, stream.try_clone().unwrap());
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
            .write_all(b"Valid-requests Root Valid-responses Gzip-stream\nok\n")
            .unwrap();
        // CVS starts compression after the plain behaviour requests, the way the
        // reference client does, and the stream is zlib, despite the request's name.
        assert_eq!(line(&mut reader), "UseUnchanged");
        assert_eq!(line(&mut reader), "Gzip-stream 9");

        let inner = reader.into_inner();
        let mut reader = BufReader::new(ZlibDecoder::new(inner));
        let mut writer = ZlibEncoder::new(writer, Compression::new(9));
        let mut lines = Vec::new();
        loop {
            let text = line(&mut reader);
            lines.push(text.clone());
            if text == "noop" {
                break;
            }
        }
        writer.write_all(b"ok\n").unwrap();
        writer.flush().unwrap();
        lines
    });

    let dir = scratch("z-compressed");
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
        .args(["-z9", "-d", &root, "noop"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stdout: {}\nstderr: {}",
        text(&out.stdout),
        text(&out.stderr)
    );
    assert_eq!(server.join().unwrap(), ["noop"]);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn z_with_a_server_that_cannot_compress_warns_and_stays_plain() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) =
        working_session_with("z-plain", &["-z9", "noop"], "Case Utf8", b"ok\n", |_| {});
    assert!(
        out.status.success(),
        "stdout: {}\nstderr: {}",
        text(&out.stdout),
        text(&out.stderr)
    );
    assert!(
        text(&out.stderr).contains("server doesn't support gzip-file-contents"),
        "{}",
        text(&out.stderr)
    );
    assert_eq!(lines, ["noop"], "the stream must stay uncompressed");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn diff_ends_quietly_at_the_servers_empty_error() {
    let (out, lines, dir, _) = working_session(
        "diff-empty-error",
        &["diff", "hello.txt"],
        b"M Index: hello.txt\nM ===\nerror  \n",
        |_| {},
    );
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(text(&out.stdout), "Index: hello.txt\n===\n");
    // The reference prints the empty message as a blank stderr line and ends the command;
    // this server uses that instead of `ok` when the files differ.
    assert_eq!(text(&out.stderr), "\n");
    assert_eq!(lines.last().map(String::as_str), Some("diff"));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn z_outside_the_range_is_refused_before_any_connection() {
    for level in ["10", "-1", "fast"] {
        let out = Command::new(cvs())
            .args(["-z", level, "noop"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{}", level);
        assert!(
            text(&out.stderr).contains("gzip compression level must be between 0 and 9"),
            "{}: {}",
            level,
            text(&out.stderr)
        );
    }
}
