//! Repository queries that need no working copy: `rlog`, `rannotate`, `init`,
//! `history`, and `rdiff`.

use std::io::{BufReader, Write};
use std::net::TcpListener;
use std::process::Command;

use cvsdesk::client::passfile::scramble;

use crate::common::*;

/// Run one repository query against a fake pserver and return its output together with the
/// protocol lines the client sent after the opening handshake.
///
/// The query always runs in a fresh folder with no `CVS` in it: `rlog`, `rannotate`, `init`,
/// `history` and `rdiff` need no working copy. The fake server offers no capabilities beyond
/// `Root` and `Valid-responses`, so the only prologue line is `UseUnchanged`.
///
/// A client that never connects (a command this build does not implement yet) is reported as
/// no lines at all after ten seconds, so a broken command fails the assertion instead of
/// hanging the test run.
fn repo_query(
    name: &str,
    args: &[&str],
    reply: &'static [u8],
) -> (std::process::Output, Vec<String>) {
    let rootless = args.first().is_some_and(|arg| *arg == "init");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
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
        // `init` is rootless: the reference sends no `Root` before it (client.c:4461-4467).
        if !rootless {
            assert!(line(&mut reader).starts_with("Root /repo"));
        }
        assert!(line(&mut reader).starts_with("Valid-responses "));
        assert_eq!(line(&mut reader), "valid-requests");
        writer
            .write_all(
                b"Valid-requests Root Valid-responses rlog rannotate history rdiff init\nok\n",
            )
            .unwrap();

        let mut lines = Vec::new();
        loop {
            let text = line(&mut reader);
            // `init` carries the repository path on its own request line; the others are the
            // bare command name.
            let done = matches!(text.as_str(), "rlog" | "rannotate" | "history" | "rdiff")
                || text.starts_with("init ");
            lines.push(text);
            if done {
                break;
            }
        }
        writer.write_all(reply).unwrap();
        writer.flush().unwrap();
        lines
    });

    let dir = scratch(&format!("query-{}", name));
    assert!(
        !dir.join("CVS").exists(),
        "the query must not need a working copy"
    );
    let pass_dir = scratch(&format!("query-{}-pass", name));
    let passfile = pass_dir.join(".cvspass");
    let root = format!(":pserver:ann@127.0.0.1:{}:/repo", port);
    let mut pass = root.as_bytes().to_vec();
    pass.push(b' ');
    pass.extend_from_slice(&scramble(b"secret"));
    pass.push(b'\n');
    std::fs::write(&passfile, pass).unwrap();

    let out = Command::new(cvs())
        .env("CVS_PASSFILE", &passfile)
        .current_dir(&dir)
        .args(["-d", &root])
        .args(args)
        .output()
        .unwrap();
    let lines = server.join().unwrap();
    std::fs::remove_dir_all(&dir).ok();
    std::fs::remove_dir_all(&pass_dir).ok();
    (out, lines)
}

#[test]
fn rlog_sends_the_module_and_nothing_else() {
    let (out, lines) = repo_query("rlog-default", &["rlog", "mod"], b"ok\n");
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        ["UseUnchanged", "Argument --", "Argument mod", "rlog"]
    );
}

#[test]
fn rlog_sends_n_alone() {
    let (out, lines) = repo_query("rlog-n", &["rlog", "-N", "mod"], b"ok\n");
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "UseUnchanged",
            "Argument -N",
            "Argument --",
            "Argument mod",
            "rlog"
        ]
    );
}

#[test]
fn rlog_widens_one_revision_to_a_range() {
    let (out, lines) = repo_query("rlog-r", &["rlog", "-r1.1", "mod"], b"ok\n");
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "UseUnchanged",
            "Argument -r1.1:1.1",
            "Argument --",
            "Argument mod",
            "rlog"
        ]
    );
}

#[test]
fn rlog_sends_a_date_as_its_own_argument() {
    let (out, lines) = repo_query("rlog-d", &["rlog", "-d", "2020-01-01", "mod"], b"ok\n");
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        vec![
            "UseUnchanged".to_string(),
            "Argument -d".to_string(),
            format!("Argument {}", local_midnight(2020, 1, 1)),
            "Argument --".to_string(),
            "Argument mod".to_string(),
            "rlog".to_string(),
        ]
    );
}

#[test]
fn rannotate_sends_a_revision_as_two_arguments() {
    let (out, lines) = repo_query("rannotate-r", &["rannotate", "-r", "1.1", "mod"], b"ok\n");
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "UseUnchanged",
            "Argument -r",
            "Argument 1.1",
            "Argument --",
            "Argument mod",
            "rannotate"
        ]
    );
}

#[test]
fn rannotate_sends_a_date_as_its_own_argument() {
    let (out, lines) = repo_query(
        "rannotate-d",
        &["rannotate", "-D", "2020-01-01", "mod"],
        b"ok\n",
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        vec![
            "UseUnchanged".to_string(),
            "Argument -D".to_string(),
            format!("Argument {}", local_midnight(2020, 1, 1)),
            "Argument --".to_string(),
            "Argument mod".to_string(),
            "rannotate".to_string(),
        ]
    );
}

#[test]
fn rannotate_r_is_client_side_only() {
    let (out, lines) = repo_query("rannotate-R", &["rannotate", "-R", "mod"], b"ok\n");
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        ["UseUnchanged", "Argument --", "Argument mod", "rannotate"]
    );
}

#[test]
fn a_repository_query_routes_m_to_stdout_and_e_to_stderr() {
    let (out, lines) = repo_query(
        "query-channels",
        &["rlog", "mod"],
        b"M a history line\nE a server note\nok\n",
    );
    assert_eq!(
        lines,
        ["UseUnchanged", "Argument --", "Argument mod", "rlog"]
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(
        text(&out.stdout).contains("a history line"),
        "{}",
        text(&out.stdout)
    );
    assert!(
        text(&out.stderr).contains("a server note"),
        "{}",
        text(&out.stderr)
    );
}

#[test]
fn a_server_error_response_fails_the_query() {
    let (out, _) = repo_query(
        "query-error",
        &["rannotate", "mod"],
        b"error 1 no such module\n",
    );
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr).contains("no such module"),
        "{}",
        text(&out.stderr)
    );
}

#[test]
fn rlog_with_no_arguments_reports_the_missing_module() {
    // The reference client sends the bare `rlog` request and the server answers the missing
    // module (log.c:239-240 only prints usage for a `-H` style call, not for an empty list).
    let (out, lines) = repo_query("rlog-noargs", &["rlog"], b"error 1 no modules specified\n");
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr).contains("no modules specified"),
        "{}",
        text(&out.stderr)
    );
    assert_eq!(lines, ["UseUnchanged", "Argument --", "rlog"]);
}

#[test]
fn help_names_the_repository_queries_with_their_reference_summaries_and_synonyms() {
    let commands = Command::new(cvs()).arg("--help-commands").output().unwrap();
    let commands = text(&commands.stdout);
    assert!(
        commands.contains("rannotate    Show last revision where each line of module was modified"),
        "{}",
        commands
    );
    assert!(
        commands.contains("rlog         Print out history information for a module"),
        "{}",
        commands
    );

    let synonyms = Command::new(cvs()).arg("--help-synonyms").output().unwrap();
    let synonyms = text(&synonyms.stdout);
    assert!(
        synonyms.contains("        rannotate     rann ra"),
        "{}",
        synonyms
    );
    assert!(
        synonyms.contains("        rlog          rl"),
        "{}",
        synonyms
    );

    let help = Command::new(cvs())
        .args(["-H", "rannotate"])
        .output()
        .unwrap();
    let help = text(&help.stdout);
    assert!(
        help.starts_with("Usage: cvs rannotate [-lRfF] [-r rev] [-D date] [files...]\n\t-l\tLocal directory only, no recursion."),
        "{}",
        help
    );
    assert!(
        help.ends_with("(Specify the --help global option for a list of other help options)\n"),
        "{}",
        help
    );

    let help = Command::new(cvs()).args(["-H", "rlog"]).output().unwrap();
    let help = text(&help.stdout);
    assert!(
        help.starts_with("Usage: cvs rlog [-lRhtNb] [-r[revisions]] [-d dates] [-s states]\n    [-w[logins]] [files...]\n"),
        "{}",
        help
    );
    assert!(
        help.contains("\t-r[revisions]\tA comma-separated list of revisions to print:"),
        "{}",
        help
    );
    assert!(
        help.ends_with("(Specify the --help global option for a list of other help options)\n"),
        "{}",
        help
    );
}

#[test]
fn init_sends_the_repository_path_and_nothing_else() {
    let (out, lines) = repo_query("init", &["init"], b"ok\n");
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(lines, ["init /repo"]);
}

#[test]
fn init_refuses_arguments_before_any_connection() {
    let dir = scratch("init-args");
    let out = Command::new(cvs())
        .current_dir(&dir)
        .env_remove("CVSROOT")
        .args(["-d", ":pserver:ann@127.0.0.1:1:/repo", "init", "extra"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr).contains("Usage: cvs init"),
        "{}",
        text(&out.stderr)
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn history_sends_the_report_flag_and_the_timezone() {
    let (out, lines) = repo_query("history-c", &["history", "-c"], b"ok\n");
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "UseUnchanged",
            "Argument -c",
            "Argument -z",
            "Argument +0000",
            "history"
        ]
    );
}

#[test]
fn history_sends_a_date_as_its_own_argument() {
    let (out, lines) = repo_query("history-d", &["history", "-a", "-D", "2020-01-01"], b"ok\n");
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        vec![
            "UseUnchanged".to_string(),
            "Argument -a".to_string(),
            "Argument -o".to_string(),
            "Argument -D".to_string(),
            format!("Argument {}", local_midnight(2020, 1, 1)),
            "Argument -z".to_string(),
            "Argument +0000".to_string(),
            "history".to_string(),
        ]
    );
}

#[test]
fn history_sends_files_before_modules_and_users() {
    let (out, lines) = repo_query(
        "history-order",
        &[
            "history", "-n", "m1", "-f", "a.txt", "-p", "sub", "-u", "ann",
        ],
        b"ok\n",
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "UseUnchanged",
            "Argument -o",
            "Argument -f",
            "Argument a.txt",
            "Argument -p",
            "Argument sub",
            "Argument -n",
            "Argument m1",
            "Argument -u",
            "Argument ann",
            "Argument -z",
            "Argument +0000",
            "history"
        ]
    );
}

#[test]
fn history_refuses_two_report_types() {
    let dir = scratch("history-two-reports");
    let out = Command::new(cvs())
        .current_dir(&dir)
        .env_remove("CVSROOT")
        .args([
            "-d",
            ":pserver:ann@127.0.0.1:1:/repo",
            "history",
            "-c",
            "-o",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr).contains("Only one report type allowed from: \"-Tcomxe\"."),
        "{}",
        text(&out.stderr)
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn history_drops_a_revision_when_a_later_date_overrides_it() {
    let (out, lines) = repo_query(
        "history-date-wins",
        &["history", "-r", "1.1", "-D", "2020-01-01"],
        b"ok\n",
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains("date overriding rev/tag/backto"),
        "{}",
        text(&out.stderr)
    );
    assert_eq!(
        lines,
        vec![
            "UseUnchanged".to_string(),
            "Argument -o".to_string(),
            "Argument -D".to_string(),
            format!("Argument {}", local_midnight(2020, 1, 1)),
            "Argument -z".to_string(),
            "Argument +0000".to_string(),
            "history".to_string(),
        ]
    );
}

#[test]
fn history_without_a_report_asks_for_checked_out_modules() {
    let (out, lines) = repo_query("history-default", &["history"], b"ok\n");
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "UseUnchanged",
            "Argument -o",
            "Argument -z",
            "Argument +0000",
            "history"
        ]
    );
}

#[test]
fn rdiff_sends_one_revision_as_two_arguments() {
    let (out, lines) = repo_query("rdiff-one", &["rdiff", "-r", "1.1", "mod"], b"ok\n");
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "UseUnchanged",
            "Argument -r",
            "Argument 1.1",
            "Argument --",
            "Argument mod",
            "rdiff"
        ]
    );
}

#[test]
fn rdiff_sends_two_revisions_and_the_diff_format_before_them() {
    let (out, lines) = repo_query(
        "rdiff-two",
        &["rdiff", "-u", "-f", "-r", "1.1", "-r", "1.2", "mod"],
        b"ok\n",
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        [
            "UseUnchanged",
            "Argument -f",
            "Argument -u",
            "Argument -r",
            "Argument 1.1",
            "Argument -r",
            "Argument 1.2",
            "Argument --",
            "Argument mod",
            "rdiff"
        ]
    );
}

#[test]
fn rdiff_sends_a_date_as_its_own_argument() {
    let (out, lines) = repo_query("rdiff-date", &["rdiff", "-D", "2020-01-01", "mod"], b"ok\n");
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        lines,
        vec![
            "UseUnchanged".to_string(),
            "Argument -D".to_string(),
            format!("Argument {}", local_midnight(2020, 1, 1)),
            "Argument --".to_string(),
            "Argument mod".to_string(),
            "rdiff".to_string(),
        ]
    );
}

#[test]
fn rdiff_needs_a_revision_or_a_date() {
    let dir = scratch("rdiff-no-rev");
    let out = Command::new(cvs())
        .current_dir(&dir)
        .env_remove("CVSROOT")
        .args(["-d", ":pserver:ann@127.0.0.1:1:/repo", "rdiff", "mod"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr).contains("must specify at least one revision/date!"),
        "{}",
        text(&out.stderr)
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn rdiff_refuses_a_top_two_report_beside_a_revision() {
    let dir = scratch("rdiff-t-rev");
    let out = Command::new(cvs())
        .current_dir(&dir)
        .env_remove("CVSROOT")
        .args([
            "-d",
            ":pserver:ann@127.0.0.1:1:/repo",
            "rdiff",
            "-t",
            "-r",
            "1.1",
            "mod",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr).contains("must not specify revisions/dates with -t option!"),
        "{}",
        text(&out.stderr)
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn rdiff_without_a_module_prints_the_usage() {
    let dir = scratch("rdiff-no-module");
    let out = Command::new(cvs())
        .current_dir(&dir)
        .env_remove("CVSROOT")
        .args(["-d", ":pserver:ann@127.0.0.1:1:/repo", "rdiff", "-r", "1.1"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr).contains("Usage: cvs rdiff"),
        "{}",
        text(&out.stderr)
    );
    std::fs::remove_dir_all(&dir).ok();
}
