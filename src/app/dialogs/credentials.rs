//! Credentials: the saved pserver password for the working copy on screen, or for the
//! command that stopped because it had none.

use std::path::PathBuf;

use cvsdesk::cvs::{Cmd, CommandRequest};
use cvsdesk::cvs_client::passfile;
use cvsdesk::cvs_client::root::{Method, Root};

use super::{Dialog, DialogAction};
use crate::app::i18n::{tr, Language, Notice};
use crate::app::ui::typography::small_monospace;
use crate::app::ui::wrap;
use crate::app::{App, LoginPurpose, OutputKind, RetryAfterLogin};

/// The fields the Credentials window keeps between frames.
#[derive(Clone, Debug)]
pub(crate) struct CredentialsState {
    pub root: String,
    pub dir: PathBuf,
    pub password: String,
    /// An error from the login, shown only after it fails.
    pub warning: String,
    /// The command that stopped for a missing password, run after a successful login.
    pub retry: Option<RetryAfterLogin>,
    pub focus_password: bool,
}

impl CredentialsState {
    pub(crate) fn new(root: String, dir: PathBuf, retry: Option<RetryAfterLogin>) -> Self {
        Self {
            root: cvsdesk::entries::clean_root(&root),
            dir,
            password: String::new(),
            warning: String::new(),
            retry,
            focus_password: true,
        }
    }

    /// The root as `.cvspass` keys it: the same text a later login and logout use.
    fn shown_root(&self) -> String {
        match Root::parse(&self.root) {
            Ok(root) if root.method == Method::Pserver => passfile::canonical(&root),
            _ => self.root.clone(),
        }
    }
}

/// Open the credentials for the working copy on screen.
pub(crate) fn open_current(app: &mut App) {
    if app.dialog.is_some() {
        app.notify_warning(Notice::tr(
            "Close the open window first.",
            "请先关闭已打开的窗口。",
        ));
        return;
    }
    if !app.root_is_pserver() {
        return;
    }
    let root = cvsdesk::entries::clean_root(&app.root);
    if root.trim().is_empty() {
        return;
    }
    let state = CredentialsState::new(root, app.dir.clone(), None);
    app.open_dialog(Dialog::Credentials(Box::new(state)));
}

/// Open the credentials for a command that stopped for a missing password.
pub(crate) fn open_retry(app: &mut App, retry: RetryAfterLogin) {
    let root = retry.request.root.clone().unwrap_or_default();
    if root.trim().is_empty() {
        return;
    }
    let state = CredentialsState::new(root, retry.dir.clone(), Some(retry));
    app.open_dialog(Dialog::Credentials(Box::new(state)));
    app.notify_info(Notice::tr("Login needed", "需要登录"));
}

pub(super) fn show(
    ctx: &egui::Context,
    state: &mut CredentialsState,
    busy: bool,
    lang: Language,
) -> Option<DialogAction> {
    let mut open = true;
    let mut action = None;
    egui::Window::new(tr(lang, "Credentials", "凭据"))
        .open(&mut open)
        .drag_area(egui::WindowDrag::Anywhere)
        .collapsible(false)
        .resizable(false)
        .default_width(480.0)
        .show(ctx, |ui| {
            egui::Grid::new("cvsdesk-credentials")
                .num_columns(2)
                .spacing([10.0, 6.0])
                .show(ui, |ui| {
                    ui.label(tr(lang, "Repository:", "仓库："));
                    wrap::label_in(ui, &state.shown_root(), small_monospace(), false);
                    ui.end_row();
                    ui.label(tr(lang, "Working copy:", "工作副本："));
                    wrap::label_in(
                        ui,
                        &state.dir.display().to_string(),
                        small_monospace(),
                        false,
                    );
                    ui.end_row();
                });
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(tr(lang, "Password:", "密码："));
                let field = ui.add_enabled(
                    !busy,
                    egui::TextEdit::singleline(&mut state.password)
                        .password(true)
                        .desired_width(300.0),
                );
                if state.focus_password && !busy {
                    field.request_focus();
                    state.focus_password = false;
                }
            });
            if !state.warning.is_empty() {
                ui.colored_label(
                    egui::Color32::from_rgb(180, 60, 40),
                    egui::RichText::new(&state.warning).small(),
                );
            }
            if busy {
                ui.label(
                    egui::RichText::new(tr(lang, "Logging in…", "正在登录…"))
                        .small()
                        .weak(),
                );
            }
            ui.separator();
            ui.horizontal(|ui| {
                let ready = !busy && !state.password.trim().is_empty();
                let login = ui.add_enabled(ready, egui::Button::new(tr(lang, "Login", "登录")));
                let login = if busy {
                    login.on_disabled_hover_text(tr(lang, "cvs is already running", "cvs 已在运行"))
                } else if state.password.trim().is_empty() {
                    login.on_disabled_hover_text(tr(lang, "Enter the password", "请输入密码"))
                } else {
                    login
                };
                if login.clicked() {
                    action = Some(DialogAction::CredentialsLogin);
                }
                let close = ui.add_enabled(!busy, egui::Button::new(tr(lang, "Close", "关闭")));
                let close = if busy {
                    close.on_disabled_hover_text(tr(
                        lang,
                        "Wait for the login to finish",
                        "请等待登录完成",
                    ))
                } else {
                    close
                };
                if close.clicked() {
                    action = Some(DialogAction::Close);
                }
            });
        });
    if busy {
        // The login takes a moment; closing the window now would leave its result with
        // nowhere to report. The Close button is disabled too.
        open = true;
    }
    if !open {
        action = Some(DialogAction::Close);
    }
    action
}

/// Start the login and keep the window open while it runs. The retry request is copied to
/// the login purpose; a failed login leaves the window, and the request, for another try.
pub(super) fn apply(app: &mut App, d: Dialog) {
    let Dialog::Credentials(mut state) = d else {
        return;
    };
    let lang = app.lang;
    if app.runner.running {
        state.warning = tr(
            lang,
            "cvs is already running; wait for it to finish.",
            "cvs 已在运行；请等待其完成。",
        )
        .into();
        app.dialog = Some(Dialog::Credentials(state));
        return;
    }
    if state.password.trim().is_empty() {
        state.warning = tr(lang, "Enter the password.", "请输入密码。").into();
        app.dialog = Some(Dialog::Credentials(state));
        return;
    }
    let password = state.password.clone();
    let retry = state.retry.clone();
    let root = state.root.clone();
    state.warning.clear();
    if start_login(app, root, password, retry, state.dir.clone()) {
        app.dialog = Some(Dialog::Credentials(state));
    } else {
        state.warning = tr(
            lang,
            "Could not start the login. See the Console.",
            "无法启动登录。请查看控制台。",
        )
        .into();
        app.dialog = Some(Dialog::Credentials(state));
    }
}

fn start_login(
    app: &mut App,
    root: String,
    password: String,
    retry: Option<RetryAfterLogin>,
    dir: PathBuf,
) -> bool {
    let mut req = CommandRequest::new(Cmd::Login);
    req.root = Some(root);
    req.password = Some(password);
    if app.start_in(dir, req, OutputKind::Console) {
        app.login_purpose = Some(LoginPurpose::Credentials { retry });
        app.notify_busy(Notice::tr("Logging in…", "正在登录…"));
        true
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_password_typed_into_the_root_is_taken_out() {
        let state = CredentialsState::new(
            ":pserver:ann:secret@host:/repo".into(),
            PathBuf::from("C:\\work"),
            None,
        );
        assert_eq!(state.root, ":pserver:ann@host:/repo");
        assert!(!state.shown_root().contains("secret"));
    }

    #[test]
    fn the_window_shows_the_canonical_password_file_key() {
        let state = CredentialsState::new(
            ":pserver:ann@host:/repo".into(),
            PathBuf::from("C:\\work"),
            None,
        );
        assert_eq!(state.shown_root(), ":pserver:ann@host:2401/repo");
    }
}
