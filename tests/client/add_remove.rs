//! `add` and `remove`, including the entries file and untracked files.

use std::path::Path;
use std::process::Command;

use crate::common::*;

/// The Entries text with CRLF folded to LF, so an assertion reads the same on every platform.
fn entries_text(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("CVS").join("Entries"))
        .unwrap()
        .replace("\r\n", "\n")
}

const ADD_NEW_OK: &[u8] = b"E cvs server: scheduling file `new.txt' for addition\n\
Checked-in ./\n/repo/mod/new.txt\n/new.txt/0///\n\
E cvs server: use 'cvs commit' to add this file permanently\nok\n";

const ADD_KB_OK: &[u8] = b"E cvs server: scheduling file `bin.dat' for addition\n\
Checked-in ./\n/repo/mod/bin.dat\n/bin.dat/0//-kb/\n\
E cvs server: use 'cvs commit' to add this file permanently\nok\n";

const ADD_MSG_OK: &[u8] = b"E cvs server: scheduling file `msg.txt' for addition\n\
Checked-in ./\n/repo/mod/msg.txt\n/msg.txt/0///\n\
E cvs server: use 'cvs commit' to add this file permanently\nok\n";

const ADD_FILE_OK: &[u8] = b"E cvs server: scheduling file `file.txt' for addition\n\
Checked-in dir1/\n/repo/mod/dir1/file.txt\n/file.txt/0///\n\
E cvs server: use 'cvs commit' to add this file permanently\nok\n";

const ADD_DIR_OK: &[u8] = b"M Directory /repo/mod/dir1 added to the repository\nok\n";

const REMOVE_OK: &[u8] = b"E cvs server: scheduling `hello.txt' for removal\n\
Checked-in ./\n/repo/mod/hello.txt\n/hello.txt/-1.1///\n\
E cvs server: use 'cvs commit' to remove this file permanently\nok\n";

#[test]
fn add_schedules_a_file_and_writes_the_dummy_timestamp() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) =
        working_session("add-file", &["add", "new.txt"], ADD_NEW_OK, |dir| {
            std::fs::write(dir.join("new.txt"), "new\n").unwrap();
        });
    assert!(
        out.status.success(),
        "stdout: {}\nstderr: {}",
        text(&out.stdout),
        text(&out.stderr)
    );
    assert_eq!(
        lines,
        [
            "Argument --",
            "Directory .",
            "/repo/mod",
            "Is-modified new.txt",
            "Argument new.txt",
            "add"
        ]
    );
    assert!(text(&out.stderr).contains("scheduling file `new.txt' for addition"));
    assert!(text(&out.stderr).contains("use 'cvs commit' to add this file permanently"));
    let entries = entries_text(&dir);
    assert!(
        entries.contains("/new.txt/0/dummy timestamp//"),
        "{}",
        entries
    );
    assert!(entries.trim_end().ends_with("D"), "{}", entries);
    assert!(
        dir.join("new.txt").is_file(),
        "add does not send the contents"
    );
    if cfg!(windows) {
        let raw = std::fs::read(dir.join("CVS").join("Entries")).unwrap();
        assert!(
            raw.windows(2).any(|pair| pair == b"\r\n"),
            "Entries keeps CRLF"
        );
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn add_kb_sends_the_combined_kflag_and_records_it() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) =
        working_session("add-kb", &["add", "-kb", "bin.dat"], ADD_KB_OK, |dir| {
            std::fs::write(dir.join("bin.dat"), b"a\nb").unwrap();
        });
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "Argument -kb",
            "Argument --",
            "Directory .",
            "/repo/mod",
            "Is-modified bin.dat",
            "Argument bin.dat",
            "add"
        ]
    );
    assert!(
        entries_text(&dir).contains("/bin.dat/0/dummy timestamp/-kb/"),
        "{}",
        entries_text(&dir)
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn add_m_sends_the_message_as_its_own_argument() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) = working_session(
        "add-m",
        &["add", "-m", "creation log", "msg.txt"],
        ADD_MSG_OK,
        |dir| {
            std::fs::write(dir.join("msg.txt"), "msg\n").unwrap();
        },
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "Argument -m",
            "Argument creation log",
            "Argument --",
            "Directory .",
            "/repo/mod",
            "Is-modified msg.txt",
            "Argument msg.txt",
            "add"
        ]
    );
    assert!(
        entries_text(&dir).contains("/msg.txt/0/dummy timestamp//"),
        "{}",
        entries_text(&dir)
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn add_directory_creates_its_cvs_files_and_parent_entry() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, root) = working_session("add-dir", &["add", "dir1"], ADD_DIR_OK, |dir| {
        std::fs::create_dir_all(dir.join("dir1")).unwrap();
        std::fs::write(dir.join("dir1").join("file.txt"), "nested\n").unwrap();
    });
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "Argument --",
            "Directory dir1",
            "/repo/mod/dir1",
            "Questionable file.txt",
            "Directory .",
            "/repo/mod",
            "Argument dir1",
            "add"
        ]
    );
    assert!(text(&out.stdout).contains("added to the repository"));
    let entries = entries_text(&dir);
    assert!(entries.contains("D/dir1////"), "{}", entries);
    assert_eq!(
        std::fs::read_to_string(dir.join("dir1").join("CVS").join("Entries"))
            .unwrap()
            .replace("\r\n", "\n"),
        "D\n"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("dir1").join("CVS").join("Repository"))
            .unwrap()
            .trim_end(),
        "mod/dir1"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("dir1").join("CVS").join("Root"))
            .unwrap()
            .trim_end(),
        root
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn add_nested_file_names_both_folders_and_returns_to_the_top() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) = working_session(
        "add-nested",
        &["add", "dir1/file.txt"],
        ADD_FILE_OK,
        |dir| {
            std::fs::create_dir_all(dir.join("dir1").join("CVS")).unwrap();
            std::fs::write(
                dir.join("dir1").join("CVS").join("Repository"),
                "mod/dir1\n",
            )
            .unwrap();
            std::fs::write(dir.join("dir1").join("CVS").join("Entries"), "").unwrap();
            std::fs::write(dir.join("dir1").join("file.txt"), "nested\n").unwrap();
        },
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "Argument --",
            "Directory .",
            "/repo/mod",
            "Directory dir1",
            "/repo/mod/dir1",
            "Is-modified file.txt",
            "Directory .",
            "/repo/mod",
            "Argument dir1/file.txt",
            "add"
        ]
    );
    let entries = std::fs::read_to_string(dir.join("dir1").join("CVS").join("Entries"))
        .unwrap()
        .replace("\r\n", "\n");
    assert!(
        entries.contains("/file.txt/0/dummy timestamp//"),
        "{}",
        entries
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn remove_sends_the_entry_and_an_unchanged_state() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) =
        working_session("remove-file", &["remove", "hello.txt"], REMOVE_OK, |dir| {
            record_current_time(dir, "hello.txt", "1.1")
        });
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
            "remove"
        ]
    );
    assert!(dir.join("hello.txt").is_file(), "without -f the file stays");
    let entries = entries_text(&dir);
    assert!(
        entries.contains("/hello.txt/-1.1/dummy timestamp//"),
        "{}",
        entries
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn remove_f_deletes_the_file_and_sends_no_state() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) = working_session(
        "remove-f",
        &["remove", "-f", "hello.txt"],
        REMOVE_OK,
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
            "Argument hello.txt",
            "remove"
        ]
    );
    assert!(
        !dir.join("hello.txt").exists(),
        "-f deletes the working file"
    );
    assert!(
        entries_text(&dir).contains("/hello.txt/-1.1/dummy timestamp//"),
        "{}",
        entries_text(&dir)
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn remove_leaves_the_entry_when_the_server_still_sees_the_file() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) = working_session(
        "remove-still",
        &["remove", "hello.txt"],
        b"E cvs server: file `hello.txt' still in working directory\n\
E cvs server: 1 file exists; remove it first\nok\n",
        |dir| record_current_time(dir, "hello.txt", "1.1"),
    );
    assert!(out.status.success(), "the reference exits 0 here");
    assert!(lines.contains(&"Entry /hello.txt/1.1///".to_string()));
    let stderr = text(&out.stderr);
    assert!(
        stderr.contains("file `hello.txt' still in working directory"),
        "{}",
        stderr
    );
    assert!(
        stderr.contains("1 file exists; remove it first"),
        "{}",
        stderr
    );
    let entries = entries_text(&dir);
    assert!(!entries.contains("-1.1"), "{}", entries);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn add_a_missing_file_says_nothing_known_about_it() {
    let (out, dir) = failing_command("add-missing", &["add", "missing.txt"], |_| {});
    assert_eq!(out.status.code(), Some(1));
    let stderr = text(&out.stderr);
    assert!(
        stderr.contains("nothing known about missing.txt"),
        "{}",
        stderr
    );
    assert!(!entries_text(&dir).contains("missing.txt"));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn add_a_tracked_file_names_its_version() {
    let (out, dir) = failing_command("add-tracked", &["add", "hello.txt"], |_| {});
    assert_eq!(out.status.code(), Some(1));
    let stderr = text(&out.stderr);
    assert!(
        stderr.contains("hello.txt already exists, with version number 1.1"),
        "{}",
        stderr
    );
    std::fs::remove_dir_all(&dir).ok();
}

const REMOVE_UNKNOWN: &[u8] = b"E cvs server: nothing known about `loose.txt'\nok\n";

#[test]
fn remove_f_an_untracked_file_is_sent_without_an_entry() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) = working_session(
        "remove-untracked-f",
        &["remove", "-f", "loose.txt"],
        REMOVE_UNKNOWN,
        |dir| {
            std::fs::write(dir.join("loose.txt"), "loose\n").unwrap();
        },
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "Argument --",
            "Directory .",
            "/repo/mod",
            "Argument loose.txt",
            "remove"
        ]
    );
    assert!(
        !dir.join("loose.txt").exists(),
        "-f deletes the untracked file"
    );
    assert!(
        text(&out.stderr).contains("nothing known about `loose.txt'"),
        "{}",
        text(&out.stderr)
    );
    assert!(!entries_text(&dir).contains("loose.txt"));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn remove_an_untracked_file_is_sent_and_the_server_answers() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) = working_session(
        "remove-untracked",
        &["remove", "loose.txt"],
        b"E cvs server: file `loose.txt' still in working directory\n\
E cvs server: 1 file exists; remove it first\nok\n",
        |dir| {
            std::fs::write(dir.join("loose.txt"), "loose\n").unwrap();
        },
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "Argument --",
            "Directory .",
            "/repo/mod",
            "Modified loose.txt",
            "u=rw,g=rw,o=rw",
            "6",
            "loose",
            "Argument loose.txt",
            "remove"
        ]
    );
    assert!(dir.join("loose.txt").is_file(), "without -f the file stays");
    let stderr = text(&out.stderr);
    assert!(
        stderr.contains("file `loose.txt' still in working directory"),
        "{}",
        stderr
    );
    assert!(
        stderr.contains("1 file exists; remove it first"),
        "{}",
        stderr
    );
    assert!(!entries_text(&dir).contains("loose.txt"));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn remove_f_an_untracked_file_in_a_subfolder_uses_its_block() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) = working_session(
        "remove-untracked-sub",
        &["remove", "-f", "sub/loose.txt"],
        b"E cvs server: nothing known about `loose.txt'\nok\n",
        |dir| {
            versioned_subfolder(dir, "sub", "mod/sub", "");
            std::fs::write(dir.join("sub").join("loose.txt"), "loose\n").unwrap();
        },
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "Argument --",
            "Directory sub",
            "/repo/mod/sub",
            "Directory .",
            "/repo/mod",
            "Argument sub/loose.txt",
            "remove"
        ]
    );
    assert!(
        !dir.join("sub").join("loose.txt").exists(),
        "-f deletes the file in its own folder"
    );
    assert!(
        text(&out.stderr).contains("nothing known about `loose.txt'"),
        "{}",
        text(&out.stderr)
    );
    assert!(
        !entries_text(&dir).contains("sub/loose.txt"),
        "{}",
        entries_text(&dir)
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn remove_f_deletes_untracked_files_in_two_folders() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) = working_session(
        "remove-untracked-two",
        &["remove", "-f", "sub1/a.txt", "sub2/b.txt"],
        b"E cvs server: nothing known about `a.txt'\n\
E cvs server: nothing known about `b.txt'\nok\n",
        |dir| {
            versioned_subfolder(dir, "sub1", "mod/sub1", "");
            versioned_subfolder(dir, "sub2", "mod/sub2", "");
            std::fs::write(dir.join("sub1").join("a.txt"), "a\n").unwrap();
            std::fs::write(dir.join("sub2").join("b.txt"), "b\n").unwrap();
            std::fs::write(dir.join("sub1").join("keep1.txt"), "keep\n").unwrap();
            std::fs::write(dir.join("sub2").join("keep2.txt"), "keep\n").unwrap();
        },
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "Argument --",
            "Directory sub1",
            "/repo/mod/sub1",
            "Directory sub2",
            "/repo/mod/sub2",
            "Directory .",
            "/repo/mod",
            "Argument sub1/a.txt",
            "Argument sub2/b.txt",
            "remove"
        ]
    );
    assert!(!dir.join("sub1").join("a.txt").exists());
    assert!(!dir.join("sub2").join("b.txt").exists());
    assert!(
        dir.join("sub1").join("keep1.txt").is_file(),
        "another file in the folder must stay"
    );
    assert!(dir.join("sub2").join("keep2.txt").is_file());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn remove_an_untracked_file_in_a_subfolder_sends_modified() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) = working_session(
        "remove-untracked-sub-no-f",
        &["remove", "sub/loose.txt"],
        b"E cvs server: file `loose.txt' still in working directory\n\
E cvs server: 1 file exists; remove it first\nok\n",
        |dir| {
            versioned_subfolder(dir, "sub", "mod/sub", "");
            std::fs::write(dir.join("sub").join("loose.txt"), "loose\n").unwrap();
        },
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "Argument --",
            "Directory sub",
            "/repo/mod/sub",
            "Modified loose.txt",
            "u=rw,g=rw,o=rw",
            "6",
            "loose",
            "Directory .",
            "/repo/mod",
            "Argument sub/loose.txt",
            "remove"
        ]
    );
    assert!(dir.join("sub").join("loose.txt").is_file());
    assert!(
        text(&out.stderr).contains("still in working directory"),
        "{}",
        text(&out.stderr)
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_loose_checked_in_keeps_the_folders_other_entries() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, _, dir, _) = working_session(
        "remove-loose-checkedin",
        &["remove", "-f", "sub/loose.txt"],
        b"Checked-in sub/\n/repo/mod/sub/loose.txt\n/loose.txt/-1.1///\nok\n",
        |dir| {
            versioned_subfolder(
                dir,
                "sub",
                "mod/sub",
                "/kept.txt/1.1/Tue Nov 24 09:52:53 2026//\nD\n",
            );
            std::fs::write(dir.join("sub").join("loose.txt"), "loose\n").unwrap();
        },
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    let entries = std::fs::read_to_string(dir.join("sub").join("CVS").join("Entries"))
        .unwrap()
        .replace("\r\n", "\n");
    assert!(entries.contains("/kept.txt/1.1/"), "{}", entries);
    assert!(
        entries.contains("/loose.txt/-1.1/dummy timestamp//"),
        "{}",
        entries
    );
    assert!(entries.trim_end().ends_with("D"), "{}", entries);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_server_error_leaves_the_entries_alone() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, _, dir, _) = working_session(
        "add-error",
        &["add", "new.txt"],
        b"E cvs server: scheduling file `new.txt' for addition\nerror 1 add failed\n",
        |dir| {
            std::fs::write(dir.join("new.txt"), "new\n").unwrap();
        },
    );
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr).contains("add failed"),
        "{}",
        text(&out.stderr)
    );
    assert!(
        !entries_text(&dir).contains("new.txt"),
        "a failed add must not write the index:\n{}",
        entries_text(&dir)
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn help_names_add_and_remove_with_the_reference_text() {
    let commands = Command::new(cvs()).arg("--help-commands").output().unwrap();
    let commands = text(&commands.stdout);
    assert!(
        commands.contains("        add          Add a new file/directory to the repository"),
        "{}",
        commands
    );
    assert!(
        commands.contains("        remove       Remove an entry from the repository"),
        "{}",
        commands
    );

    let synonyms = Command::new(cvs()).arg("--help-synonyms").output().unwrap();
    let synonyms = text(&synonyms.stdout);
    assert!(
        synonyms.contains("        add           ad new"),
        "{}",
        synonyms
    );
    assert!(
        synonyms.contains("        remove        rm delete"),
        "{}",
        synonyms
    );

    let add_help = Command::new(cvs()).args(["-H", "add"]).output().unwrap();
    let add_help = text(&add_help.stdout);
    assert_eq!(
        add_help.trim_end_matches('\n'),
        "Usage: cvs add [-k rcs-kflag] [-m message] files...\n\
         \t-k rcs-kflag\tUse \"rcs-kflag\" to add the file with the specified\n\
         \t\t\tkflag.\n\
         \t-m message\tUse \"message\" for the creation log.\n\
         (Specify the --help global option for a list of other help options)"
    );

    let remove_help = Command::new(cvs()).args(["-H", "remove"]).output().unwrap();
    let remove_help = text(&remove_help.stdout);
    assert_eq!(
        remove_help.trim_end_matches('\n'),
        "Usage: cvs remove [-flR] [files...]\n\
         \t-f\tDelete the file before removing it.\n\
         \t-l\tProcess this directory only (not recursive).\n\
         \t-R\tProcess directories recursively.\n\
         (Specify the --help global option for a list of other help options)"
    );
}

#[test]
fn remove_f_of_an_added_file_drops_the_entry() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) = working_session(
        "remove-added",
        &["remove", "-f", "new.txt"],
        b"E cvs server: removed `new.txt'\nRemove-entry ./\n/repo/mod/new.txt\nok\n",
        |dir| {
            std::fs::write(dir.join("new.txt"), "new\n").unwrap();
            std::fs::write(
                dir.join("CVS").join("Entries"),
                "/new.txt/0/dummy timestamp//\nD\n",
            )
            .unwrap();
        },
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "Argument --",
            "Directory .",
            "/repo/mod",
            "Entry /new.txt/0///",
            "Argument new.txt",
            "remove"
        ]
    );
    assert!(!dir.join("new.txt").exists());
    let entries = entries_text(&dir);
    assert!(!entries.contains("new.txt"), "{}", entries);
    std::fs::remove_dir_all(&dir).ok();
}
