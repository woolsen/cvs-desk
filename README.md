<p align="center">
  <img src="assets/cvsdesk-256.png" width="112" alt="CVS Desk">
</p>

# CVS Desk

[![CI](https://github.com/woolsen/cvs-desk/actions/workflows/ci.yml/badge.svg)](https://github.com/woolsen/cvs-desk/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/woolsen/cvs-desk)](https://github.com/woolsen/cvs-desk/releases/latest)
[![License](https://img.shields.io/badge/license-AGPL--3.0--only-blue)](LICENSE)

CVS Desk is a Windows desktop front end for CVS, written in Rust with egui. It ships with its
own CVS client, so the desktop program does not need an external `cvs.exe`. The diff, file
history and tag tools are part of the window instead of separate programs.

CVS Desk is at version 0.1. The window and the bundled client are usable today; expect details
to change before 1.0.

![CVS Desk main window](docs/screenshots/main.png)

<table>
  <tr>
    <td width="50%">
      <a href="docs/screenshots/history.png"><img src="docs/screenshots/history.png" width="100%" alt="File History"></a>
      <br>
      <sub><b>File History.</b> Revisions, branches, tags and details in one window.</sub>
    </td>
    <td width="50%">
      <a href="docs/screenshots/diff.png"><img src="docs/screenshots/diff.png" width="100%" alt="Side-by-side diff"></a>
      <br>
      <sub><b>Diff.</b> Any two revisions side by side, with no external diff tool.</sub>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <a href="docs/screenshots/tags.png"><img src="docs/screenshots/tags.png" width="100%" alt="Tags and branches"></a>
      <br>
      <sub><b>Tags.</b> Browse, create and delete tags or branches.</sub>
    </td>
    <td width="50%">
      <a href="docs/screenshots/checkout.png"><img src="docs/screenshots/checkout.png" width="100%" alt="Checkout"></a>
      <br>
      <sub><b>Checkout.</b> Connect and pick a module; the client is built in.</sub>
    </td>
  </tr>
</table>

## Features

- Folder navigation and file list with per-file state: modified, added, missing, unmodified, and
  more.
- Update, commit, diff, log, status, annotate, history, tag, and branch operations.
- Revision graph and tag browser.
- Checkout, import, and repository browsing. Less common commands, such as `release`, remain in
  the bundled `cvs.exe`.
- Built-in `cvs` client with `:pserver:` and `:ext:` support, `.cvspass`, the Windows CVSNT
  password store, `~/.cvsrc`, and Gzip-stream compression.
- Reads GBK and UTF-8 control files, so Chinese file names work.
- English and Simplified Chinese interface; the first start follows the Windows display
  language and a language chosen in Preferences is remembered and applied immediately.
- Starts on an empty start page when no folder is chosen, with an open-folder action and a
  checkout action.
- **Help > Check for Updates** reads the latest release from GitHub, checks the download's
  SHA-256, and installs it: an installed copy runs the release's setup, and a portable copy
  replaces its two programs in place.

## Getting a working copy

A repository that already exists on the server needs no setup there: a checkout writes a
working copy into the folder you choose.

1. **File > Checkout…**. Fill in **Authentication**, **Host**, **Port** (pserver only),
   **User name**, **Password** (pserver only), and **Repository path**. Then the module, and
   a tag or branch if you want one. **Folder** names the working-copy folder: leave it empty
   to use the module's name under the folder the window shows, or type an absolute or
   relative path. The window opens the folder when the checkout finishes. An existing
   CVSROOT can still be pasted under **Advanced (CVSROOT)**.
2. For an existing `:pserver:` working copy with no saved password, click the key beside the
   root in the status bar, or let a command stop for the password. The Credentials window
   opens; after Login the command runs again. cvs saves the password in `.cvspass`.
3. **Modify > Update** brings the folder and its subfolders in line with the repository.
   `Update All (Including New Folders)` updates the selected items (fetching server-only
   files and folders too), or the current folder and its subfolders when nothing is
   selected. **Modify > Commit…** sends changes back, and **Query > Query Update** previews
   an update without writing anything.

The bundled `cvs.exe` does the same from a console:

```text
cd /d D:\work
cvs -d :pserver:ann@host:/repo checkout -d proj proj
```

## Download

Prebuilt binaries for 64-bit Windows 10 and 11 are on the
[releases page](https://github.com/woolsen/cvs-desk/releases/latest). Two packages are
published; both ship `cvsdesk.exe`, the standalone `cvs.exe`, the licence notices and the
screenshots this file uses. No external CVS is required.

**Installer** — `cvsdesk-*-windows-x64-setup.exe`. Run it and CVS Desk is installed for the
current account under `%LOCALAPPDATA%\Programs\CVSDesk`; it never asks for administrator
approval. The setup also offers to put the install folder on `PATH`, so a new terminal can run
`cvs` directly. Installed copies keep their settings in
`%APPDATA%\CVSDesk\cvsdesk-settings.toml`, and **Check for Updates** runs the release's setup
without elevation. On a shared machine each account runs the setup for itself; the portable
zip below needs no installation at all.

**Portable zip** — `cvsdesk-*-windows-x64.zip`. Extract it anywhere and run `cvsdesk.exe`.
The folder carries `portable.txt`, so settings stay in `cvsdesk-settings.toml` beside the
programs and **Check for Updates** replaces the two programs in place.

The build is not code-signed yet, so Windows SmartScreen may say the publisher is unknown. Each release includes `SHA256SUMS.txt`; compare the hash of the
file you downloaded with it:

```text
Get-FileHash .\cvsdesk-*-windows-x64-setup.exe -Algorithm SHA256
```

## Documentation

- [The `cvs` program](https://github.com/woolsen/cvs-desk/blob/main/docs/CVS-CLIENT.md):
  commands, connections, and the protocol details the client follows.
- [CVS compatibility](https://github.com/woolsen/cvs-desk/blob/main/docs/CVS-COMPATIBILITY.md):
  what is covered, and what is not.
- [CHANGELOG.md](CHANGELOG.md): what changed in each release.
- [Troubleshooting](#troubleshooting): graphics backend and logs.

## Known limitations

- Windows 10 or 11, 64-bit. The window needs a working OpenGL driver; see
  [Troubleshooting](#troubleshooting) for the fallback.
- `:local:` is not supported, and the client has no server mode, so it cannot read an RCS
  repository without a server.
- `:sspi:`, `:ntserver:`, `:kserver:`, `:gserver:`, and the pserver `proxy=` option are refused
  with a clear message. `CVS_CLIENT_PORT`, Kerberos, and SSPI are not supported.
- The window covers the common operations; the bundled `cvs.exe` has the full command line.

## Build

Building needs Rust stable with the MSVC toolchain:

```text
cargo build --release
```

This produces `cvsdesk.exe` and `cvs.exe` in `target\release`.

```text
cargo run --release
```

With no folder argument and no previous folder, the program opens an empty start page where a
folder can be opened or a module checked out. Development builds still use a generated sample
working copy for `--screenshot` and the `--show-…` switches. Pass a folder to open it directly:

```text
cargo run --release -- C:\work\my-project
```

An installed copy keeps its settings in `%APPDATA%\CVSDesk\cvsdesk-settings.toml`. A portable
copy, run from the extracted zip, keeps `cvsdesk-settings.toml` beside the executable.

## Test

```text
cargo test
```

The client test runs the real `cvs.exe` against an in-process pserver, so it needs no network
or account. [tests/README.md](https://github.com/woolsen/cvs-desk/blob/main/tests/README.md)
describes the optional test against a real working copy.

## Troubleshooting

The window draws through OpenGL, which keeps memory use low. A remote desktop session or a
virtual machine may offer no usable OpenGL, and then the window cannot open. Name another
backend before starting the program:

```text
set WGPU_BACKEND=vulkan
cvsdesk.exe
```

`WGPU_BACKEND=dx12` does the same on a machine whose Vulkan driver is missing. On one Intel
integrated GPU the same window needed about 73 MB of private memory through OpenGL, against
355 MB through DX12.

CVS Desk keeps a log of what the program was doing: command phases, connection stages,
counts, timings, and error kinds. It does not keep the user's data: no file contents, commit
messages, passwords, CVSROOT/host/user, complete paths, or lists of files touched. A file
name appears only when one file is the failing input.

The log is `cvsdesk.log` under `%LOCALAPPDATA%\CVSDesk\logs`, rotated at 2 MB with two older
files kept. **Help > Open Log Folder** shows it, and **Help > Copy Diagnostics** puts the
program version and the most recent lines on the clipboard.

`--log-level debug` adds per-phase detail, and `CVSDESK_LOG=debug` does the same for a start
that cannot take a switch. The Preferences window can turn the same detail on for the next
start. Old logs are removed after 14 days. A debug log beside a bug report is worth more than
a description of the window alone.

## Contributing

See [CONTRIBUTING.md](https://github.com/woolsen/cvs-desk/blob/main/.github/CONTRIBUTING.md).
Bug reports and feature requests are welcome. Security problems should go through
[SECURITY.md](https://github.com/woolsen/cvs-desk/blob/main/SECURITY.md), not a public issue.
Code contributions require a signed
contributor license agreement so the project can also be offered under different commercial
terms.

## License

CVS Desk is licensed under the GNU Affero General Public License, version 3 only
(`AGPL-3.0-only`). See [LICENSE](LICENSE) for the full text.

Third-party dependencies are listed in `Cargo.lock`; they are mostly MIT or Apache-2.0, with
`encoding_rs` also under BSD-3-Clause. The file-type icons come from Remix Icon (Apache-2.0),
and fixed-pitch text is set in JetBrains Mono (SIL OFL 1.1). Each component keeps its own
license.

Commercial licensing for terms other than AGPL-3.0, and commercial support, are available
separately: [woolsen@qq.com](mailto:woolsen@qq.com).
