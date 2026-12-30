//! The dialogs: one module per window, with the command its button runs.

use cvsdesk::prefs::Prefs;

use crate::app::App;

mod about;
pub(crate) mod checkout;
mod command_line;
mod commit;
pub(super) mod confirm;
mod connection;
pub(crate) use connection::ConnectionForm;
pub(crate) mod credentials;
pub(super) mod history;
mod import;
mod preferences;
mod repository;
pub(super) mod tags;
mod update;

pub(super) enum Dialog {
    Checkout(Box<checkout::CheckoutDialog>),
    Import {
        vendor: String,
        release: String,
        message: String,
        module: String,
        connection: ConnectionForm,
    },
    Tags(Box<tags::TagsState>),
    Commit {
        text: String,
        force: bool,
    },
    Credentials(Box<credentials::CredentialsState>),
    Preferences {
        tab: usize,
        draft: Box<Prefs>,
        language: crate::app::i18n::Language,
    },
    CommandLine {
        text: String,
    },
    History(Box<history::HistoryState>),
    /// A file's diff window opened on its own, without the File History list beside it.
    Diff(Box<history::HistoryState>),
    About,
    /// The Software Update window. Its run lives in `App::update`.
    Update,
    /// A destructive action waiting for the reader to confirm it. The window only
    /// draws these fields; `action` says what a confirmation runs.
    Confirm {
        title: String,
        message: String,
        confirm_label: String,
        names: Vec<String>,
        action: confirm::ConfirmAction,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum DialogAction {
    Close,
    Checkout,
    ListModules,
    Import,
    TagsCreate,
    TagsDelete,
    TagsRetry,
    TagsDetail,
    Commit,
    CredentialsLogin,
    SavePrefs,
    RunLine,
    HistoryRefresh,
    ConfirmRun,
    UpdateDownload,
    UpdateCancel,
    UpdateRetry,
    UpdateRestart,
}

impl App {
    pub(super) fn ui_dialogs(&mut self, ctx: &egui::Context) {
        let sel_names = self.selected_local_names();
        let cvsroot = self.root.clone();
        let history_globals = self.prefs.globals();
        // A check photographs the main window without taking focus, so dialogs opened by
        // one must not raise themselves over whatever the user is doing. The history and
        // diff windows are drawn inside that main window for the photograph.
        let photographing = self.taking_shot();
        let raise_windows = !photographing;
        let busy = self.runner.running;
        let lang = self.lang;
        let has_cvs = self.has_cvs;
        let base = self.base_dir();
        let action = {
            let Some(d) = &mut self.dialog else {
                return;
            };
            match d {
                Dialog::Checkout(state) => {
                    checkout::show(ctx, state.as_mut(), &base, has_cvs, busy, lang)
                }
                Dialog::Import {
                    vendor,
                    release,
                    message,
                    module,
                    connection,
                } => import::show(
                    ctx,
                    vendor,
                    release,
                    message,
                    module,
                    connection,
                    &self.prefs,
                    lang,
                ),
                Dialog::Tags(state) => tags::show(ctx, state, busy, has_cvs, lang),
                Dialog::Commit { text, force } => commit::show(ctx, text, force, &sel_names, lang),
                Dialog::Credentials(state) => credentials::show(ctx, state, busy, lang),
                Dialog::Preferences {
                    tab,
                    draft,
                    language,
                } => preferences::show(ctx, tab, draft, language),
                Dialog::CommandLine { text } => command_line::show(ctx, text, &cvsroot, lang),
                Dialog::History(state) => history::show(
                    ctx,
                    state,
                    &history_globals,
                    raise_windows,
                    photographing,
                    lang,
                ),
                Dialog::Diff(state) => history::show_diff(
                    ctx,
                    state,
                    &history_globals,
                    raise_windows,
                    photographing,
                    lang,
                ),
                Dialog::About => about::show(ctx, lang),
                Dialog::Update => match self.update.as_ref() {
                    Some(job) => update::show(ctx, job, lang),
                    None => Some(DialogAction::Close),
                },
                Dialog::Confirm {
                    title,
                    message,
                    confirm_label,
                    names,
                    ..
                } => confirm::show(ctx, title, message, confirm_label, names, lang),
            }
        };
        if let Some(a) = action {
            self.handle_dialog_action(a, ctx);
        }
    }

    fn handle_dialog_action(&mut self, a: DialogAction, ctx: &egui::Context) {
        match a {
            DialogAction::Close => {
                // Closing another window must not throw away an installed update that is
                // only waiting for its restart.
                if matches!(&self.dialog, Some(Dialog::Update)) {
                    self.update = None;
                }
                self.dialog = None;
                self.tag_waiting = None;
                return;
            }
            DialogAction::UpdateDownload => {
                if let Some(job) = self.update.as_mut() {
                    job.download();
                }
                return;
            }
            DialogAction::UpdateCancel => {
                if let Some(job) = self.update.as_mut() {
                    job.cancel();
                }
                return;
            }
            DialogAction::UpdateRetry => {
                if let Some(job) = self.update.as_mut() {
                    job.retry();
                }
                return;
            }
            DialogAction::UpdateRestart => {
                self.restart_after_update(ctx);
                return;
            }
            DialogAction::TagsCreate => {
                tags::create(self);
                return;
            }
            DialogAction::TagsDelete => {
                tags::delete(self);
                return;
            }
            DialogAction::TagsRetry => {
                self.request_tags();
                return;
            }
            DialogAction::TagsDetail => {
                tags::request_detail(self);
                return;
            }
            DialogAction::ListModules => {
                checkout::list_modules(self);
                return;
            }
            DialogAction::HistoryRefresh => {
                if let Some(Dialog::History(state)) = self.dialog.as_ref() {
                    let dir = state.dir().to_path_buf();
                    let root = state.root().to_string();
                    let file = state.file().to_string();
                    let row = (self.has_folder && self.dir.as_path() == state.dir())
                        .then(|| self.rows.iter().find(|row| row.name == file))
                        .flatten();
                    let working = row
                        .map(|row| row.revision.clone())
                        .unwrap_or_else(|| state.working().to_string());
                    let working_state = row.map(|row| row.state).unwrap_or(state.working_state());
                    self.request_history(dir, root, file, working, working_state, true, false);
                }
                return;
            }
            _ => {}
        }
        let Some(d) = self.dialog.take() else {
            return;
        };
        match a {
            DialogAction::Checkout => {
                if let Some(d) = checkout::apply(self, d) {
                    self.dialog = Some(d);
                }
            }
            DialogAction::Import => import::apply(self, d),
            DialogAction::Commit => commit::apply(self, d),
            DialogAction::ConfirmRun => {
                if let Dialog::Confirm { names, action, .. } = d {
                    match action {
                        confirm::ConfirmAction::Command(cmd) => self.cvs_command_names(cmd, names),
                        confirm::ConfirmAction::Trash => self.trash_names(names),
                    }
                }
            }
            DialogAction::CredentialsLogin => credentials::apply(self, d),
            DialogAction::SavePrefs => preferences::apply(self, d),
            DialogAction::RunLine => command_line::apply(self, d),
            DialogAction::Close
            | DialogAction::ListModules
            | DialogAction::TagsCreate
            | DialogAction::TagsDelete
            | DialogAction::TagsRetry
            | DialogAction::TagsDetail
            | DialogAction::HistoryRefresh
            | DialogAction::UpdateDownload
            | DialogAction::UpdateCancel
            | DialogAction::UpdateRetry
            | DialogAction::UpdateRestart => {}
        }
    }
}
