//! `tag` and `rtag`.

use std::path::Path;
use std::process::Command;

use crate::common::*;

/// A working copy whose one file is unchanged, so `tag` sends `Unchanged`.
fn unchanged_file(dir: &Path) {
    record_current_time(dir, "hello.txt", "1.1");
}

#[test]
fn tag_sends_the_name_before_one_working_copy_block() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) = working_session(
        "tag-default",
        &["tag", "T1"],
        b"M T hello.txt\nok\n",
        unchanged_file,
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "Argument --",
            "Argument T1",
            "Directory .",
            "/repo/mod",
            "Entry /hello.txt/1.1///",
            "Unchanged hello.txt",
            "tag"
        ]
    );
    assert!(
        text(&out.stdout).contains("T hello.txt"),
        "{}",
        text(&out.stdout)
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn tag_b_sends_the_branch_flag_first() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) =
        working_session("tag-b", &["tag", "-b", "B1"], b"ok\n", unchanged_file);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "Argument -b",
            "Argument --",
            "Argument B1",
            "Directory .",
            "/repo/mod",
            "Entry /hello.txt/1.1///",
            "Unchanged hello.txt",
            "tag"
        ]
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn tag_c_sends_the_check_flag() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) =
        working_session("tag-c", &["tag", "-c", "T2"], b"ok\n", unchanged_file);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "Argument -c",
            "Argument --",
            "Argument T2",
            "Directory .",
            "/repo/mod",
            "Entry /hello.txt/1.1///",
            "Unchanged hello.txt",
            "tag"
        ]
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn tag_c_refuses_a_locally_modified_file() {
    // With `-c` the reference sends the file contents and lets the server refuse it
    // (tag.c:247); the two `E` lines below are the server's answer.
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) = working_session(
        "tag-c-modified",
        &["tag", "-c", "T1"],
        b"E cvs server: hello.txt is locally modified\n\
E cvs [server aborted]: correct the above errors first!\n\
error 1 correct the above errors first!\n",
        |dir| {
            std::fs::write(
                dir.join("CVS").join("Entries"),
                "/hello.txt/1.1/Sat Jan  1 00:00:00 2000//\nD\n",
            )
            .unwrap();
        },
    );
    assert_eq!(out.status.code(), Some(1));
    let stderr = text(&out.stderr);
    assert!(
        stderr.contains("cvs server: hello.txt is locally modified"),
        "{}",
        stderr
    );
    assert!(
        stderr.contains("cvs [server aborted]: correct the above errors first!"),
        "{}",
        stderr
    );
    assert!(out.stdout.is_empty(), "{}", text(&out.stdout));
    assert_eq!(
        lines[..4],
        ["Argument -c", "Argument --", "Argument T1", "Directory ."]
    );
    assert_eq!(lines[6], "Modified hello.txt", "{:?}", lines);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn tag_sends_an_unknown_file_as_questionable_without_printing_it() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) = working_session("tag-unknown", &["tag", "T1"], b"ok\n", |dir| {
        unchanged_file(dir);
        std::fs::write(dir.join("extra.txt"), "extra\n").unwrap();
    });
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "Argument --",
            "Argument T1",
            "Directory .",
            "/repo/mod",
            "Entry /hello.txt/1.1///",
            "Unchanged hello.txt",
            "Questionable extra.txt",
            "tag"
        ]
    );
    assert!(
        !text(&out.stdout).contains('?'),
        "tag must not list unknown files: {}",
        text(&out.stdout)
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn tag_b_with_d_warns_and_still_sends_both_flags() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) = working_session(
        "tag-b-d",
        &["tag", "-b", "-d", "T1"],
        b"ok\n",
        unchanged_file,
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains("cvs tag: warning: -b ignored with -d options"),
        "{}",
        text(&out.stderr)
    );
    assert_eq!(lines[..2], ["Argument -b", "Argument -d"]);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn tag_r_and_date_are_mutually_exclusive() {
    let (out, dir) = failing_command(
        "tag-r-and-D",
        &["tag", "-r", "1.1", "-D", "2020-01-01", "T1"],
        |_| {},
    );
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr).contains("cvs [tag aborted]: -r and -D options are mutually exclusive"),
        "{}",
        text(&out.stderr)
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn tag_move_sends_the_move_flag() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) =
        working_session("tag-F", &["tag", "-F", "T1"], b"ok\n", unchanged_file);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "Argument -F",
            "Argument --",
            "Argument T1",
            "Directory .",
            "/repo/mod",
            "Entry /hello.txt/1.1///",
            "Unchanged hello.txt",
            "tag"
        ]
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn tag_d_deletes_the_tag() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) =
        working_session("tag-d", &["tag", "-d", "T1"], b"ok\n", unchanged_file);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "Argument -d",
            "Argument --",
            "Argument T1",
            "Directory .",
            "/repo/mod",
            "Entry /hello.txt/1.1///",
            "Unchanged hello.txt",
            "tag"
        ]
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn tag_r_sends_the_revision_as_two_arguments() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) = working_session(
        "tag-r",
        &["tag", "-r", "1.1", "T7"],
        b"ok\n",
        unchanged_file,
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "Argument -r",
            "Argument 1.1",
            "Argument --",
            "Argument T7",
            "Directory .",
            "/repo/mod",
            "Entry /hello.txt/1.1///",
            "Unchanged hello.txt",
            "tag"
        ]
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn tag_date_sends_the_normalized_date_as_its_own_argument() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) = working_session(
        "tag-D",
        &["tag", "-D", "2020-01-01", "T5"],
        b"ok\n",
        unchanged_file,
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        vec![
            "Argument -D".to_string(),
            format!("Argument {}", local_midnight(2020, 1, 1)),
            "Argument --".to_string(),
            "Argument T5".to_string(),
            "Directory .".to_string(),
            "/repo/mod".to_string(),
            "Entry /hello.txt/1.1///".to_string(),
            "Unchanged hello.txt".to_string(),
            "tag".to_string(),
        ]
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn tag_l_is_sent_and_recursion_is_the_default() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) =
        working_session("tag-l", &["tag", "-l", "T6"], b"ok\n", unchanged_file);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "Argument -l",
            "Argument --",
            "Argument T6",
            "Directory .",
            "/repo/mod",
            "Entry /hello.txt/1.1///",
            "Unchanged hello.txt",
            "tag"
        ]
    );
    std::fs::remove_dir_all(&dir).ok();

    let (out, lines, dir, _) =
        working_session("tag-R", &["tag", "-R", "T7"], b"ok\n", unchanged_file);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "Argument --",
            "Argument T7",
            "Directory .",
            "/repo/mod",
            "Entry /hello.txt/1.1///",
            "Unchanged hello.txt",
            "tag"
        ],
        "-R is the default and must not be sent"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn tag_names_a_nested_file_and_returns_to_the_top() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) = working_session(
        "tag-nested",
        &["tag", "T3", "sub/sub.txt"],
        b"ok\n",
        |dir| {
            versioned_subfolder(dir, "sub", "mod/sub", "");
            std::fs::write(dir.join("sub").join("sub.txt"), "sub\n").unwrap();
            record_current_time(&dir.join("sub"), "sub.txt", "1.1");
        },
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "Argument --",
            "Argument T3",
            "Directory sub",
            "/repo/mod/sub",
            "Entry /sub.txt/1.1///",
            "Unchanged sub.txt",
            "Directory .",
            "/repo/mod",
            "Argument sub/sub.txt",
            "tag"
        ]
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn tag_without_a_name_prints_the_usage() {
    let dir = scratch("tag-no-name");
    let out = Command::new(cvs())
        .current_dir(&dir)
        .env_remove("CVSROOT")
        .args(["-d", ":pserver:ann@127.0.0.1:1:/repo", "tag", "-b"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr).starts_with("Usage: cvs tag [-bcdFflR] [-r rev|-D date] tag [files...]"),
        "{}",
        text(&out.stderr)
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_tag_server_error_fails_the_command() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, _, dir, _) = working_session(
        "tag-error",
        &["tag", "T1"],
        b"error 1 tag failed\n",
        unchanged_file,
    );
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr).contains("tag failed"),
        "{}",
        text(&out.stderr)
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn rtag_sends_only_the_tag_and_the_module() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) =
        working_session("rtag-default", &["rtag", "T3", "mod"], b"ok\n", |_| {});
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        ["Argument --", "Argument T3", "Argument mod", "rtag"]
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn rtag_ab_sends_both_flags_before_the_tag() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) = working_session(
        "rtag-ab",
        &["rtag", "-a", "-b", "B2", "mod"],
        b"ok\n",
        |_| {},
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "Argument -a",
            "Argument -b",
            "Argument --",
            "Argument B2",
            "Argument mod",
            "rtag"
        ]
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn rtag_d_deletes_the_tag() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) =
        working_session("rtag-d", &["rtag", "-d", "T9", "mod"], b"ok\n", |_| {});
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "Argument -d",
            "Argument --",
            "Argument T9",
            "Argument mod",
            "rtag"
        ]
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn rtag_r_sends_the_revision_as_two_arguments() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) = working_session(
        "rtag-r",
        &["rtag", "-r", "1.1", "T8", "mod"],
        b"ok\n",
        |_| {},
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "Argument -r",
            "Argument 1.1",
            "Argument --",
            "Argument T8",
            "Argument mod",
            "rtag"
        ]
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn rtag_date_sends_the_normalized_date_as_its_own_argument() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) = working_session(
        "rtag-D",
        &["rtag", "-D", "2020-01-01", "T9", "mod"],
        b"ok\n",
        |_| {},
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        vec![
            "Argument -D".to_string(),
            format!("Argument {}", local_midnight(2020, 1, 1)),
            "Argument --".to_string(),
            "Argument T9".to_string(),
            "Argument mod".to_string(),
            "rtag".to_string(),
        ]
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn rtag_n_is_sent_to_the_server() {
    let _env = ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (out, lines, dir, _) =
        working_session("rtag-n", &["rtag", "-n", "T10", "mod"], b"ok\n", |_| {});
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "Argument -n",
            "Argument --",
            "Argument T10",
            "Argument mod",
            "rtag"
        ]
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn rtag_without_a_module_prints_the_usage() {
    let dir = scratch("rtag-no-module");
    let out = Command::new(cvs())
        .current_dir(&dir)
        .env_remove("CVSROOT")
        .args(["-d", ":pserver:ann@127.0.0.1:1:/repo", "rtag", "T3"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr)
            .starts_with("Usage: cvs rtag [-abdFflnR] [-r rev|-D date] tag modules..."),
        "{}",
        text(&out.stderr)
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn help_names_tag_and_rtag_with_the_reference_text() {
    let commands = Command::new(cvs()).arg("--help-commands").output().unwrap();
    let commands = text(&commands.stdout);
    assert!(
        commands.contains("        rtag         Add a symbolic tag to a module"),
        "{}",
        commands
    );
    assert!(
        commands
            .contains("        tag          Add a symbolic tag to checked out version of files"),
        "{}",
        commands
    );

    let synonyms = Command::new(cvs()).arg("--help-synonyms").output().unwrap();
    let synonyms = text(&synonyms.stdout);
    assert!(
        synonyms.contains("        tag           ta freeze"),
        "{}",
        synonyms
    );
    assert!(
        synonyms.contains("        rtag          rt rfreeze"),
        "{}",
        synonyms
    );

    let tag_help = Command::new(cvs()).args(["-H", "tag"]).output().unwrap();
    let tag_help = text(&tag_help.stdout);
    assert_eq!(
        tag_help.trim_end_matches('\n'),
        "Usage: cvs tag [-bcdFflR] [-r rev|-D date] tag [files...]\n\
         \t-b\tMake the tag a \"branch\" tag, allowing concurrent development.\n\
         \t-B\tAllows -F and -d to disturb branch tags.  Use with extreme care.\n\
         \t-c\tCheck that working files are unmodified.\n\
         \t-d\tDelete the given tag.\n\
         \t-F\tMove tag if it already exists.\n\
         \t-f\tForce a head revision match if tag/date not found.\n\
         \t-l\tLocal directory only, not recursive.\n\
         \t-R\tProcess directories recursively.\n\
         \t-r rev\tExisting revision/tag.\n\
         \t-D\tExisting date.\n\
         (Specify the --help global option for a list of other help options)"
    );

    let rtag_help = Command::new(cvs()).args(["-H", "rtag"]).output().unwrap();
    let rtag_help = text(&rtag_help.stdout);
    assert_eq!(
        rtag_help.trim_end_matches('\n'),
        "Usage: cvs rtag [-abdFflnR] [-r rev|-D date] tag modules...\n\
         \t-a\tClear tag from removed files that would not otherwise be tagged.\n\
         \t-b\tMake the tag a \"branch\" tag, allowing concurrent development.\n\
         \t-B\tAllows -F and -d to disturb branch tags.  Use with extreme care.\n\
         \t-d\tDelete the given tag.\n\
         \t-F\tMove tag if it already exists.\n\
         \t-f\tForce a head revision match if tag/date not found.\n\
         \t-l\tLocal directory only, not recursive.\n\
         \t-n\tNo execution of 'tag program'.\n\
         \t-R\tProcess directories recursively.\n\
         \t-r rev\tExisting revision/tag.\n\
         \t-D\tExisting date.\n\
         (Specify the --help global option for a list of other help options)"
    );
}
