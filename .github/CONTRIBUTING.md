# Contributing

Thanks for taking an interest in CVS Desk. Bug reports and feature requests are welcome.

## Bug reports and feature requests

Open an issue with:

- what you expected to happen;
- what happened instead;
- the steps to reproduce it;
- your Windows version and Rust version, if the problem is a build or runtime issue.

Do not include real CVS account names, host names, passwords, `.cvspass` contents, or
`CVS/Root` files from a private repository.

Security problems are not handled in public issues. See [SECURITY.md](../SECURITY.md).

## Code contributions

Code contributions require a signed contributor license agreement. The agreement grants the
project a copyright license and a patent license, so the project can also be offered under
different commercial terms. Contact `woolsen@qq.com` for the current agreement before sending
a pull request with code.

Small documentation fixes and typo corrections do not need the agreement.

## Build and test

```text
cargo build
cargo test
cargo test --test client
```

The optional real-working-copy test is read-only:

```text
set CVSDESK_REAL_FOLDER=C:\work\my-project
cargo test --test real_folder -- --ignored --nocapture
```

### Screenshots and saved data

A development build has switches that open a window on saved data or photograph it, so the
README images and a look at a dialog need no CVS server. A release build has none of them,
and the code they reach is not compiled in:

```text
set TMP=C:\cvsdesk-demo
set TEMP=C:\cvsdesk-demo
cargo run -- --screenshot docs/screenshots/main.png
cargo run -- --screenshot docs/screenshots/history.png --show-graph
cargo run -- --screenshot docs/screenshots/diff.png --show-diff
cargo run -- --screenshot docs/screenshots/tags.png --show-tags
cargo run -- --screenshot docs/screenshots/checkout.png --show-checkout
cargo run -- --show-prefs
cargo run -- --show-credentials
cargo run -- --show-update
cargo run -- --show-about
cargo run -- --font-info
```

Add `--lang zh-CN` to any of those commands to inspect the Chinese window without changing
saved settings; `--lang en` selects English. The switch exists only in development builds.

Set `TMP` and `TEMP` to a fictional folder before the commands (in PowerShell, set
`$env:TMP` and `$env:TEMP`). A screenshot run opens the generated sample working copy and
ignores the folder this machine opened last, so no account name or real path appears in an
image. The history and diff windows are drawn inside the main window for the photograph; a
normal run opens them as separate windows.

Run `cargo fmt` before sending a pull request. CI also runs `cargo fmt --check`,
`cargo build --locked --all-targets`, and `cargo test --locked` on `windows-latest`.

## Layout and code rules

- `src/core/` holds the rules: control-file decoding, file states, settings, and the revision
  graph. Rules get tests beside them in the same file.
- `src/client/` holds the CVS protocol and working-copy implementation used by the `cvs`
  program.
- `src/app/` is the egui window. Keep it a thin layer; do not put rules there.
- The window speaks English and Simplified Chinese. User-visible text must go through the
  desktop app's `tr(...)`/`trf!(...)` helpers or a `Notice`; do not pass raw English literals
  to egui text widgets. `tests/ui_text_guard.rs` rejects new ones. Put a full sentence in
  each language with named placeholders instead of joining translated fragments.
- `src/core/` and `src/client/` stay language-neutral: return data, protocol output and
  errors for the host program to present. The window owns `Language`, the Windows display
  language check, the language setting and the translation helpers; do not add UI text or
  platform language code to the library.
- CVS control files are read through `core::text::decode`, because they may be GBK rather than
  UTF-8.
- File timestamps are compared as 24-character UTC asctime strings, not as numeric timestamps.
- Fixtures use invented data only: `ann`, `bob` and `host`, paths under `C:\work` or
  `D:\example`, and a repository such as `sampleproj/src`. Never paste a real account name,
  ticket number, drive path or project tree into a test or a document;
  `tests/neutral_fixtures.rs` fails `cargo test` on one.

## Commit and pull request conventions

The main branch uses short English commit subjects in the Conventional Commits form:

```text
feat: add tag browser dialog
fix: decode GBK entries with the console code page
docs: add public README
refactor: store settings as TOML
test: cover branch graph layout
chore: remove local build workarounds
ci: build and test on windows-latest
```

Pull request titles must follow the same form. Commits inside your branch may use your own
style; the maintainer merges pull requests with a squash commit that uses the pull request
title.

## Credentials

Never commit a real account name, host name, password, `.cvspass` file, or a working copy's
`CVS/Root`. Use environment variables for any test that needs a live server, and keep local
files out of Git. The same rule covers fixtures: a log reply, a repository path or a commit
message copied from real work stays out of the repository, and `tests/neutral_fixtures.rs`
checks it.

## License

By contributing, you agree that your contribution is licensed under `AGPL-3.0-only`, in
addition to the copyright and patent license in the contributor license agreement.
