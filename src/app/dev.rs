//! Startup switches that only a development build has.
//!
//! They open a window on saved data, or photograph it, so the README images and a check
//! of a dialog need no CVS server. `--font-info` is here too: it reports the system font
//! chain a bug report would need. A release binary has none of them, and none of the code
//! they reach is compiled into it.

/// What a development build was asked to open, or photograph, at startup.
#[cfg(debug_assertions)]
#[derive(Default)]
pub(crate) struct DevStartup {
    /// Save a photograph of the window here, then close.
    pub(crate) shot: Option<String>,
    /// Show the File History window on a saved `cvs log` reply.
    pub(crate) history: bool,
    /// Show the diff window on a saved pair, with no server or click.
    pub(crate) diff: bool,
    /// Open the Preferences dialog.
    pub(crate) prefs: bool,
    /// Open the Checkout dialog.
    pub(crate) checkout: bool,
    /// Open the Credentials dialog.
    pub(crate) credentials: bool,
    /// Show the Tags window on a saved `cvs log -h` reply.
    pub(crate) tags: bool,
    /// Open the About window.
    pub(crate) about: bool,
    /// Open the Software Update window on a made-up release.
    pub(crate) update: bool,
    /// Show the window in this language for this run only, without touching settings.
    /// A development check uses it to photograph or inspect the Chinese window.
    pub(crate) lang: Option<super::Language>,
}

/// A release build has no development switches.
#[cfg(not(debug_assertions))]
#[derive(Default)]
pub(crate) struct DevStartup;
