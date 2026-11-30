# Tests

The project has three test layers.

## 1. Unit tests next to the code

Each rule lives in its own module with its tests beside it.

| Module | What its tests check |
|---|---|
| `core/text.rs` | UTF-8 passes through, GBK is recognised, the same text in either encoding comes out equal, and a sequence that cannot be decoded is counted rather than swallowed |
| `core/entries.rs` | the file-state rule, the 24-character timestamp compare, the day-column rule, and every known date shape |
| `core/prefs.rs` | the TOML settings round-trip, the old text file still loads, and remembered names stay newest-first without duplicates |
| `core/layout.rs` | a zip copy keeps its settings beside itself, an installed copy uses `%APPDATA%`, and both install modes are told apart |
| `core/update.rs` | the release check, the checksum, the archive reader, and the in-place swap |
| `core/graph.rs` | one node per revision, branches hang off a trunk revision, and one lane per branch |
| `core/util.rs` | shortening text counts characters, not bytes |
| `src/main.rs` | the wording for a busy or failed command, and that a requested stop is not an error |

Run them all:

```text
cargo test
```

## 2. Tests against a real working copy

`tests/real_folder.rs` reads an actual CVS working copy. It is **read-only and never runs
`cvs`**, so no account or password is involved.

These tests are `#[ignore]`d because a folder on one computer is not there on another. Point
`CVSDESK_REAL_FOLDER` at any working copy and run:

```text
set CVSDESK_REAL_FOLDER=C:\work\my-project
cargo test --test real_folder -- --ignored --nocapture
```

They prove what a made-up sample cannot:

- the `CVS/Entries` files written by CVSNT are really GBK, not UTF-8;
- **every** name read from those files matches a file or folder on disk, which is the check
  that the decoding is right rather than merely plausible;
- `CVS/Root` and `CVS/Repository` parse into a connection kind, host, port, and path;
- a file recorded with revision `0` shows as added;
- the real account name appears in **no** file in the project.

The last test walks the project's own files, skipping `target/` and `.git/`, and fails if it
finds the account name anywhere.

## 3. Tests for the `cvs` program

`tests/client/` runs the actual `cvs.exe` against an in-process pserver, so it needs no
account and no network. The tests are grouped by command: `cli`, `checkout`, `queries`,
`add_remove`, `tag`, `watch`, `commit`, `update`, `release`, `import`, and `transport`.
Shared fake-server and working-copy fixtures sit in `common`.

```text
cargo test --test client
```

The client's compatibility notes are in `docs/CVS-CLIENT.md`.

## Fixtures

A test that needs a server uses invented names: `ann` and `bob`, `host`, `example.com`,
paths under `C:\work` or `D:\example`, and a repository such as `sampleproj/src`.
`tests/neutral_fixtures.rs` reads `src/`, `tests/`, `docs/`, `.github/` and the root
documents, and fails when a fixture carries a drive or UNC path outside those placeholders,
a real `/home` account, a server path outside a sample repository, a `cvs rlog` module or
repository fixture outside a sample module, an all-capitals folder name, a quoted product
name, a ticket number, or an unknown log author. The report names the file, the line and
the rule, never the value, because a CI log on a public repository is not the place to
print the data being removed.

The rules match shapes, not meaning: a sentence, a file name or a commit message copied
from real work is not detected, so review those by hand.

## Credentials

Nothing here stores a password, and nothing needs one. CVS does not write a password into
`CVS/Root`; that file contains the account name and host only. If a live `cvs` test is added
later, it must read the account and password from environment variables at run time, and any
local file holding them must stay in `.gitignore`.
