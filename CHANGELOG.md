# Changelog

All notable changes to CVS Desk are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project uses
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.2] - 2026-12-30

### Fixed

- A working copy whose `CVS/Repository` paths were shortened by an older release is corrected
  from the working copy root when a folder is read or walked. Creating an empty server folder
  now derives its path from the corrected folder, so two sibling folders can no longer create
  same-named folders that both point at the same repository path.
- A GBK `CVS/Repository` whose bytes also form valid UTF-8 is decoded with the folder's
  `Entries` encoding, so Chinese folder paths are read and repaired correctly.

## [0.2.1] - 2026-12-30

### Added

- A first start with no saved folder now opens an empty start page instead of the generated
  sample working copy. The sample is kept for development screenshots and tests; a remembered
  sample path from an older version is removed and treated as no folder open.
- **Update All (Including New Folders)** now fetches selected server-only items too: a server
  folder gets an empty working-folder skeleton and is updated with its contents, and a server
  file gets a placeholder record before its update.
- Folder reading remarks (GBK decoding, unfinished `Entries.Log` changes, unreadable or
  duplicated entries, and a missing `CVS` folder) follow the interface language, in English or
  Simplified Chinese.

### Changed

- The message shown after creating an empty folder no longer adds that files stay on the
  server.

### Fixed

- Folders created by **Update All (Including New Folders)** record their own full repository
  path in `CVS/Repository`; a new nested folder used to take its parent's path and could not
  be updated on its own later.

## [0.2.0] - 2026-12-29

### Added

- English and Simplified Chinese interface. A first start follows the Windows display language;
  a language chosen in Preferences is remembered and applied at once.
- Action results appear in a message bar above the status bar, with an icon and colour for
  success, information, warning or error, a close button, and **View console** for command
  failures. Dialog validation errors are shown inside the dialog instead of the status bar.
- Clicking the blank part of the file list or pressing Esc clears the selection.

### Changed

- A folder's repository listing no longer walks the module's whole subtree with `rlog -R`.
  Direct subfolders are read with a `cvs -n update -d` preview in a throwaway probe folder, so
  large modules open quickly; each folder's names are still cached for reuse. The status bar
  now names file reading and subfolder reading separately, and Stop cancels a folder scan.
- **Update All (Including New Folders)** updates the selected local items, or the current
  folder and its subfolders when nothing is selected. Previously it ignored the selection.
- The bundled client puts the preview switch before the command as the reference does,
  `cvs -n update`; `cvs update -n` remains accepted as an extension. `cvs release` uses the
  same global form for its check.

### Fixed

- A subfolder created while checking out a module whose path has several segments keeps its
  whole repository path in `CVS/Repository`; it used to be shortened.
- Status output expands tab characters to eight-column stops, so columns line up.
- A status query with no files to report says so instead of leaving the pane empty.

## [0.1.3] - 2026-12-02

### Added

- A Windows installer (`cvsdesk-*-windows-x64-setup.exe`) built with Inno Setup. It installs
  for the current account under `%LOCALAPPDATA%\Programs\CVSDesk` and never asks for
  administrator approval. The setup offers to add the install folder to the user `PATH`, so a
  new terminal can run `cvs`. A shared machine installs it per account, or uses the portable
  zip.
- **Remove**, **Move to Trash** and **Unedit** ask before they run, name the files they will
  affect, and warn that Unedit discards local edits.

### Changed

- An installed copy keeps its settings in `%APPDATA%\CVSDesk\cvsdesk-settings.toml`. The
  portable zip carries `portable.txt` and keeps `cvsdesk-settings.toml` beside the programs,
  as before.
- **Help > Check for Updates** runs the release's setup for an installed copy, and keeps the
  in-place two-program update for a portable copy.
- `cvsdesk.exe` is now a GUI-subsystem program, so starting it from the Start menu or
  Explorer no longer flashes a console window. `cvs.exe` remains a console program.

### Fixed

- Folders that exist only on the server are listed again. A visit still reads the open
  folder's files, then a names-only subtree walk finds the child folders when the saved
  list has never been verified; **Refresh server list** runs that walk as well. Previously
  a shallow working copy showed the server's files but none of its folders.

## [0.1.2] - 2026-11-30

### Added

- **Help > Check for Updates** reads the latest release from GitHub, downloads the package
  with a progress bar, checks it against `SHA256SUMS.txt`, and replaces the two programs in
  place. The window offers a restart, and the next start deletes the replaced image.
- The repository names a folder shows are kept for a week in
  `%LOCALAPPDATA%\CVSDesk\server-names.toml`. A folder read less than an hour ago opens
  from the file; an older one is shown at once and checked again in the background.
  Every read, a visit and **Refresh server list** alike, uses `cvs -z9 rlog -r -N -l -R`,
  so it stays on the open folder's files and a module on top of a huge subtree opens at
  once instead of walking every folder below it. A stopped read stays stopped for ten
  minutes, and Refresh asks again at once; a successful commit or folder update drops the
  saved names so a removed file cannot come back.
- Rows that are only on the server show the head revision, keyword mode and recorded time
  the repository reports.
- The tag browser selects a row and shows the change its tag points at.

### Changed

- **File > Checkout…** and **Import…** take the connection as fields: authentication,
  host, port, user name, password and repository path. Only `pserver` and `ext` are offered,
  the two methods the bundled client supports; a raw CVSROOT stays under
  **Advanced (CVSROOT)**. The Checkout window no longer shows the recent-root row.
- The key beside the working copy's root in the status bar opens **Credentials**, where a
  `pserver` password is typed. A command that stops for a missing password opens the same
  window and runs again after the login succeeds. A small dot on the key says whether a
  password is saved.
- **Edit** opens a file with the program Windows associates with its type, the way Explorer
  does; a file with no association asks which program to use.
- File history gives revisions and tags their own columns, shows whole author names, and
  stacks the selected revision's details under the list.
- Getting a file that is only on the server writes one placeholder `CVS/Entries` line and
  runs `update`; cvs treats the missing file as lost, checks out the head, and replaces
  the line with the server's revision and keyword mode. The `rlog -h` probe and the
  subtree scan that followed the fetch are gone, and one fetched file keeps the saved
  names.

### Fixed

- An `:ext:` root that names a user now passes `-l user` to `CVS_RSH`; previously the
  shell used its own default account.
- The side-by-side diff no longer draws a note after a file without a final newline.

### Removed

- **Tools > Login…** and **Logout**. The key in the status bar opens the password prompt for
  the working copy on screen, and a command that needs a password asks for it. The bundled
  `cvs.exe` still offers `logout` from a console.
- The Viewer field and the Programs tab in Preferences. The settings file's `P_Editor` key
  is dropped on the next save; Windows' file associations replace both.
- The bottom pane's Log and Diff tabs. File History and the diff window keep single-file
  history and comparison; multi-file and folder diffs are gone.
- **Query > Compare with…** and the diff defaults in Preferences, which only existed to
  feed the Diff tab.
- **Query > Repository History…** and its bottom pane tab. The bundled client still
  answers `cvs history` from **Tools > Command Line…** and from `cvs.exe`.

## [0.1.1] - 2026-11-28

### Added

- The Checkout window takes a folder for the working copy and opens it when the checkout
  finishes, so a module can be checked out under a name other than its own.
- A new repository can be checked out in one flow: an optional pserver password is sent
  through a login first, and the same fields return with a warning when the command fails.
- File history and the side-by-side diff open as native windows. The diff paints changed
  words, lets text be selected, marks the overview lane, and can compare any two revisions.
- **Query > Compare with…** compares the selected file against a revision or tag on the server.
- Sticky tags show beside revisions in file history, with a folder hint when the tag covers
  only part of the tree.
- A diagnostics log for bug reports: **Help > Open Log Folder** and **Help > Copy Diagnostics**
  show and copy it, and `--log-level debug` adds per-phase detail.
- Keyboard shortcuts move between folders and files and through lists, and Delete removes
  the selected rows.

### Changed

- Fixed-pitch text is set in the bundled JetBrains Mono.
- The file list shows every name by default.
- The status bar shows only the CVS root; command output and errors stay in the console.
- The branch graph rounds its lanes into the trunk.

### Fixed

- Checkout sent the tag as `-d` and a bare `-r`, so the module landed in a folder named
  after the tag. The tag, the read-only switch and the optional destination are now sent
  where cvs reads them.
- A checkout no longer sends `-r HEAD`, which wrote a sticky tag that blocked commits.
- Saved roots and the checkout context stay intact when the folder changes or a command is
  retried; a password typed into a root stays out of the command line, recent roots and
  settings.
- A password that looks like a drive path is no longer taken for one.
- The window keeps running when wgpu cannot reconfigure a surface after a display change.
- The newest tag shows first in the log.
- Read-only files in a checked-out tree are removed with the temporary session.

## [0.1.0] - 2026-11-27

### Added

- Initial public release.
- Folder tree and file list with per-file state: modified, added, missing, unmodified, and more.
- Update, commit, diff, log, status, annotate, history, tag, and branch operations.
- Revision graph and tag browser.
- Checkout, import, release, and repository browsing.
- Built-in `cvs` client with `:pserver:` and `:ext:` support, `.cvspass`, the Windows CVSNT
  password store, `~/.cvsrc`, and Gzip-stream compression.
- GBK and UTF-8 control-file decoding, so Chinese file names work.
- A generated sample working copy for use without a server.

[Unreleased]: https://github.com/woolsen/cvs-desk/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/woolsen/cvs-desk/releases/tag/v0.2.0
[0.1.3]: https://github.com/woolsen/cvs-desk/releases/tag/v0.1.3
[0.1.2]: https://github.com/woolsen/cvs-desk/releases/tag/v0.1.2
[0.1.1]: https://github.com/woolsen/cvs-desk/releases/tag/v0.1.1
[0.1.0]: https://github.com/woolsen/cvs-desk/releases/tag/v0.1.0
