//! Checkout: the repository, a module, an optional tag, and whether to check it out
//! read-only.
//!
//! A checkout that fails keeps its fields: the same window comes back with the error, so a
//! missing password or a network drop does not make the user type the module again.

use std::path::{Path, PathBuf};

use cvsdesk::cvs::{Cmd, CommandRequest};

use super::connection;
use super::connection::ConnectionForm;
use super::repository;
use super::{Dialog, DialogAction};
use crate::app::i18n::{tr, trf, Language, Notice};
use crate::app::{App, LoginPurpose, OutputKind};

/// The fields the Checkout window keeps between frames.
#[derive(Clone, Debug)]
pub(crate) struct CheckoutDialog {
    pub tag: String,
    pub readonly: bool,
    pub module: String,
    /// The folder cvs writes the working copy into. Empty means the module's name
    /// under the folder the window shows.
    pub folder: String,
    pub connection: ConnectionForm,
    /// A pserver password for this checkout. It is not kept after the command starts.
    pub password: String,
    /// A problem to show inside the window.
    pub warning: String,
    /// A target the user has already accepted (a folder that is not empty, or a nested one).
    pub confirmed: Option<PathBuf>,
    /// The target of a failed checkout, with the request it belonged to.
    pub retry: Option<RetryTarget>,
    /// The folder a relative `folder` is resolved against. `None` means the folder the
    /// window shows; a failed checkout pins it so a navigation during the command cannot
    /// move the retry elsewhere.
    pub base: Option<PathBuf>,
    /// The root of the working copy at `base`, kept with a pinned target.
    pub base_root: Option<String>,
    /// Whether `base` was a working copy when a failed checkout pinned it.
    pub base_has_cvs: Option<bool>,
}

/// A failed checkout's target. The module and root are part of the key: a retry may only
/// reuse a partially written folder for the same request.
#[derive(Clone, Debug)]
pub(crate) struct RetryTarget {
    path: PathBuf,
    root: String,
    module: String,
}

impl CheckoutDialog {
    pub(crate) fn new(tag: &str, readonly: bool, root: String) -> Self {
        let (root, password) = connection::split_root(&root);
        Self {
            tag: tag.to_string(),
            readonly,
            module: String::new(),
            folder: String::new(),
            connection: ConnectionForm::from_root(&root),
            password: password.unwrap_or_default(),
            warning: String::new(),
            confirmed: None,
            retry: None,
            base: None,
            base_root: None,
            base_has_cvs: None,
        }
    }

    /// A confirmation belongs to the folder and the request that showed it. Editing the
    /// root or module asks again, while a retry of the same request keeps its target.
    fn forget_confirmation_if_request_changed(&mut self, old_root: &str, old_module: &str) {
        if self.connection.root() != old_root || self.module != old_module {
            self.confirmed = None;
        }
    }
}

/// The fields of one successful checkout, offered again when the same root is used.
#[derive(Clone, Debug)]
pub(crate) struct CheckoutMemory {
    root: String,
    module: String,
    folder: String,
    tag: String,
    readonly: bool,
}

impl CheckoutMemory {
    pub(crate) fn from_dialog(dialog: &CheckoutDialog) -> Self {
        let tag = dialog.tag.trim();
        Self {
            root: cvsdesk::entries::clean_root(&dialog.connection.root()),
            module: dialog.module.clone(),
            folder: dialog.folder.clone(),
            tag: if tag.eq_ignore_ascii_case("HEAD") {
                String::new()
            } else {
                dialog.tag.clone()
            },
            readonly: dialog.readonly,
        }
    }

    /// Fill a new window when it is for the same repository. The password is never kept.
    pub(crate) fn restore(&self, dialog: &mut CheckoutDialog) {
        if cvsdesk::entries::clean_root(&dialog.connection.root()) == self.root {
            dialog.module = self.module.clone();
            dialog.folder = self.folder.clone();
            dialog.tag = self.tag.clone();
            dialog.readonly = self.readonly;
        }
    }
}

/// A checkout that passed the window's checks and is about to run or be retried.
#[derive(Clone, Debug)]
pub(crate) struct PendingCheckout {
    dialog: CheckoutDialog,
    target: CheckoutTarget,
    base: PathBuf,
}

impl PendingCheckout {
    /// The fields to offer again after this checkout succeeds.
    pub(crate) fn memory(&self) -> CheckoutMemory {
        CheckoutMemory::from_dialog(&self.dialog)
    }
}

#[cfg(test)]
pub(crate) fn pending_for_test(dialog: CheckoutDialog, base: &Path) -> PendingCheckout {
    let target = checkout_target(base, &dialog.module, &dialog.folder).expect("a test target");
    PendingCheckout {
        dialog,
        target,
        base: base.to_path_buf(),
    }
}

/// Where a checkout writes: the folder to run in, the folder cvs creates, and the name
/// handed to `checkout -d`.
#[derive(Clone, Debug, PartialEq, Eq)]
struct CheckoutTarget {
    run_dir: PathBuf,
    dir: PathBuf,
    name: String,
}

/// Why the module and folder fields do not name a folder cvs can write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CheckoutTargetError {
    NoModule,
    CurrentFolder,
    NoFolderName,
}

impl CheckoutTargetError {
    fn message(self, lang: Language) -> &'static str {
        match self {
            Self::NoModule => tr(lang, "Enter a module to check out.", "请输入要检出的模块。"),
            Self::CurrentFolder => tr(
                lang,
                "Choose a folder other than the one the window shows.",
                "请选择当前窗口所显示文件夹之外的其他文件夹。",
            ),
            Self::NoFolderName => tr(
                lang,
                "Choose a folder with a name under a drive or folder.",
                "请选择位于驱动器或文件夹下且具有名称的文件夹。",
            ),
        }
    }
}

/// What the target folder's current contents allow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DestinationCheck {
    Ready,
    /// The folder has files. The user must click Checkout once to confirm.
    Confirm,
    /// The folder is already a CVS working copy of its own.
    RefuseWorkingCopy,
    /// A file occupies the target path.
    RefuseFile,
    /// The target is a `CVS` metadata folder.
    RefuseMetadata,
}

pub(super) fn show(
    ctx: &egui::Context,
    state: &mut CheckoutDialog,
    base: &Path,
    has_cvs: bool,
    busy: bool,
    lang: Language,
) -> Option<DialogAction> {
    let base = state.base.clone().unwrap_or_else(|| base.to_path_buf());
    let has_cvs = state.base_has_cvs.unwrap_or(has_cvs);
    let old_root = state.connection.root();
    let old_module = state.module.clone();
    let before = (
        state.connection.clone(),
        state.tag.clone(),
        state.module.clone(),
        state.folder.clone(),
        state.password.clone(),
        state.readonly,
    );
    let mut open = true;
    let mut action = None;
    egui::Window::new(tr(lang, "Checkout", "检出"))
        .open(&mut open)
        .drag_area(egui::WindowDrag::Anywhere)
        .collapsible(false)
        .resizable(false)
        .default_width(640.0)
        .show(ctx, |ui| {
            let connection_problem = connection_problem(state, has_cvs, lang);
            repository::show(
                ui,
                &mut state.connection,
                Some(&mut state.password),
                lang,
            );
            if let Some(problem) = &connection_problem {
                ui.colored_label(
                    egui::Color32::from_rgb(150, 90, 0),
                    egui::RichText::new(problem).small(),
                );
            }
            ui.separator();
            ui.label(tr(
                lang,
                "Checkout a module into a folder.",
                "将模块检出到文件夹。",
            ));
            ui.horizontal(|ui| {
                ui.label(tr(lang, "Module:", "模块："));
                ui.add(egui::TextEdit::singleline(&mut state.module).desired_width(220.0));
                let can_list = !busy && connection_problem.is_none();
                let list = ui
                    .add_enabled(
                        can_list,
                        egui::Button::new(tr(lang, "List modules", "列出模块")),
                    )
                    .on_hover_text(tr(
                        lang,
                        "Ask the server for its modules file; the reply appears in the Console",
                        "向服务器请求其 modules 文件；回复会显示在控制台中",
                    ));
                let list = if busy {
                    list.on_disabled_hover_text(tr(
                        lang,
                        "cvs is already running",
                        "cvs 已在运行",
                    ))
                } else if let Some(problem) = &connection_problem {
                    list.on_disabled_hover_text(problem)
                } else {
                    list
                };
                if list.clicked() {
                    action = Some(DialogAction::ListModules);
                }
            });
            ui.horizontal(|ui| {
                ui.label(tr(lang, "Tag / branch:", "标签 / 分支："));
                ui.add(
                    egui::TextEdit::singleline(&mut state.tag)
                        .hint_text(tr(lang, "Empty: HEAD", "留空：HEAD"))
                        .desired_width(220.0),
                );
            });
            ui.horizontal(|ui| {
                ui.label(tr(lang, "Folder:", "文件夹："));
                ui.add(
                    egui::TextEdit::singleline(&mut state.folder)
                        .hint_text(tr(
                            lang,
                            "Empty: the module name under this folder",
                            "留空：在此文件夹下使用模块名",
                        ))
                        .desired_width(300.0),
                );
                let can_pick = module_leaf(&state.module).is_some();
                let pick = ui.add_enabled(
                    can_pick,
                    egui::Button::new(tr(lang, "Choose parent…", "选择上级文件夹…")),
                );
                let pick = if can_pick {
                    pick
                } else {
                    pick.on_disabled_hover_text(tr(
                        lang,
                        "Type the module first",
                        "请先输入模块名",
                    ))
                };
                if pick
                    .on_hover_text(tr(
                        lang,
                        "Pick the parent folder; the module name is added to it",
                        "选择上级文件夹；模块名会追加到其下",
                    ))
                    .clicked()
                {
                    if let Some(dir) = rfd::FileDialog::new()
                        .set_title(tr(
                            lang,
                            "Parent folder for the checkout",
                            "检出的上级文件夹",
                        ))
                        .pick_folder()
                    {
                        let name = module_leaf(&state.module).unwrap_or_default();
                        state.folder = dir.join(name).display().to_string();
                    }
                }
            });
            ui.label(
                egui::RichText::new(tr(
                    lang,
                    "The folder may be absolute or relative to this one, and is created if it is not there yet.",
                    "文件夹可以是绝对路径，也可以相对于当前文件夹；如果不存在会自动创建。",
                ))
                .small()
                .weak(),
            );
            match checkout_target(&base, &state.module, &state.folder) {
                Ok(target) => {
                    let path = target.dir.display().to_string();
                    let mut line = trf!(
                        lang,
                        "Will write: {path}",
                        "将写入：{path}",
                        path = path
                    );
                    match destination_check(
                        &target.dir,
                        state.retry.as_ref(),
                        state.confirmed.as_deref(),
                        &state.connection.root(),
                        &state.module,
                    ) {
                        DestinationCheck::RefuseWorkingCopy => {
                            line.push_str(tr(
                                lang,
                                " — already a CVS working copy",
                                "——已经是 CVS 工作副本",
                            ));
                        }
                        DestinationCheck::RefuseFile => line.push_str(tr(
                            lang,
                            " — a file is in the way",
                            "——目标位置已有同名文件",
                        )),
                        DestinationCheck::RefuseMetadata => {
                            line.push_str(tr(
                                lang,
                                " — a CVS metadata entry",
                                "——这是 CVS 元数据条目",
                            ));
                        }
                        DestinationCheck::Confirm => {
                            line.push_str(tr(lang, " — not empty", "——文件夹非空"));
                        }
                        DestinationCheck::Ready => {}
                    }
                    if has_cvs && target.dir.starts_with(&base) && target.dir != base {
                        line.push_str(tr(
                            lang,
                            " — inside the working copy on screen",
                            "——位于当前显示的工作副本内",
                        ));
                    }
                    ui.label(egui::RichText::new(line).small().weak());
                }
                Err(error) => {
                    ui.label(
                        egui::RichText::new(error.message(lang))
                            .small()
                            .weak(),
                    );
                }
            }
            if !state.warning.is_empty() {
                ui.colored_label(
                    egui::Color32::from_rgb(180, 60, 40),
                    egui::RichText::new(&state.warning).small(),
                );
            }
            if busy {
                ui.colored_label(
                    egui::Color32::from_rgb(180, 80, 0),
                    egui::RichText::new(tr(
                        lang,
                        "cvs is already running; wait for it to finish.",
                        "cvs 已在运行；请等待其完成。",
                    ))
                    .small(),
                );
            }
            ui.checkbox(
                &mut state.readonly,
                tr(lang, "Check out read-only", "以只读方式检出"),
            );
            ui.separator();
            ui.horizontal(|ui| {
                let disabled = if busy {
                    Some(tr(lang, "cvs is already running", "cvs 已在运行"))
                } else if module_leaf(&state.module).is_none() {
                    Some(tr(lang, "Enter a module", "请输入模块"))
                } else if let Some(problem) = &connection_problem {
                    Some(problem.as_str())
                } else {
                    checkout_target(&base, &state.module, &state.folder)
                        .err()
                        .map(|error| error.message(lang))
                };
                let button = ui.add_enabled(
                    disabled.is_none(),
                    egui::Button::new(tr(lang, "Checkout", "检出")),
                );
                let button = match disabled {
                    Some(reason) => button.on_disabled_hover_text(reason),
                    None => button,
                };
                if button.clicked() {
                    action = Some(DialogAction::Checkout);
                }
                let cancel = ui.button(if busy {
                    tr(lang, "Close", "关闭")
                } else {
                    tr(lang, "Cancel", "取消")
                });
                let cancel = if busy {
                    cancel.on_hover_text(tr(
                        lang,
                        "Close this window; the running command continues",
                        "关闭此窗口；正在运行的命令会继续执行",
                    ))
                } else {
                    cancel
                };
                if cancel.clicked() {
                    action = Some(DialogAction::Close);
                }
            });
        });
    if !open {
        action = Some(DialogAction::Close);
    }
    let after = (
        state.connection.clone(),
        state.tag.clone(),
        state.module.clone(),
        state.folder.clone(),
        state.password.clone(),
        state.readonly,
    );
    if before != after {
        // A warning belongs to the fields that produced it.
        state.warning.clear();
    }
    state.forget_confirmation_if_request_changed(&old_root, &old_module);
    action
}

/// The command the window's fields describe. Kept apart from `apply` so the root the
/// dialog names can be tested without starting cvs.
fn request(
    tag: &str,
    readonly: bool,
    module: &str,
    destination: &str,
    root: &str,
) -> CommandRequest {
    let (root, _password) = connection::split_root(root);
    let mut req = CommandRequest::new(Cmd::Checkout);
    // A checkout writes only the named folder; its subfolders stay on the server until
    // Update All runs `update -d`. The folder tree already shows them from the listing.
    req.extra = vec!["-l".to_string()];
    let tag = tag.trim();
    req.tag = if tag.is_empty() || tag.eq_ignore_ascii_case("HEAD") {
        // HEAD is the default. Sending `-r HEAD` would write a sticky tag into the new
        // working copy and make every later commit fail.
        String::new()
    } else {
        tag.to_string()
    };
    req.readonly = readonly;
    req.destination = destination.trim().to_string();
    if !module.trim().is_empty() {
        req.files = vec![module.trim().to_string()];
    }
    req.root = Some(root);
    req
}

/// The read-only command behind the window's List modules button.
fn modules_request(root: &str) -> CommandRequest {
    let (root, _password) = connection::split_root(root);
    let mut req = CommandRequest::new(Cmd::Checkout);
    req.extra = vec!["-c".to_string()];
    req.root = Some(root);
    req
}

/// Resolve the dialog's module and folder fields. An empty folder means the module's own
/// name under the folder the window shows; a folder may be absolute or relative to it.
/// `checkout -d` takes a name beside the process, so the command runs in the target's
/// parent and names only its last part.
fn checkout_target(
    base: &Path,
    module: &str,
    folder: &str,
) -> Result<CheckoutTarget, CheckoutTargetError> {
    let module = module_leaf(module).ok_or(CheckoutTargetError::NoModule)?;
    let folder = folder.trim();
    let target = if folder.is_empty() {
        base.join(module)
    } else {
        let path = PathBuf::from(folder);
        if path.is_absolute() {
            path
        } else {
            base.join(path)
        }
    };
    let target = crate::app::nav::normalize(&target);
    if target == base {
        return Err(CheckoutTargetError::CurrentFolder);
    }
    let name = target
        .file_name()
        .ok_or(CheckoutTargetError::NoFolderName)?
        .to_string_lossy()
        .into_owned();
    let run_dir = target
        .parent()
        .ok_or(CheckoutTargetError::NoFolderName)?
        .to_path_buf();
    Ok(CheckoutTarget {
        run_dir,
        dir: target,
        name,
    })
}

/// The last part of a module path: `tools/proj` is checked out as `proj`.
fn module_leaf(module: &str) -> Option<&str> {
    module
        .trim()
        .rsplit(['/', '\\'])
        .find(|part| !part.trim().is_empty())
        .map(str::trim)
}

/// Whether a target may be written into, or needs one confirmation first.
fn destination_check(
    target: &Path,
    retry: Option<&RetryTarget>,
    confirmed: Option<&Path>,
    root: &str,
    module: &str,
) -> DestinationCheck {
    if target.is_file() {
        return DestinationCheck::RefuseFile;
    }
    if contains_cvs_metadata(target) {
        return DestinationCheck::RefuseMetadata;
    }
    let cvs = target.join("CVS");
    if cvs.exists() && !cvs.is_dir() {
        return DestinationCheck::RefuseMetadata;
    }
    // A folder that already holds CVS belongs to another working copy. The one exception
    // is the folder this same request just created before it failed: retrying it is fine.
    let retrying = retry
        .is_some_and(|retry| retry.path == target && retry.root == root && retry.module == module);
    if cvs.is_dir() && !retrying {
        return DestinationCheck::RefuseWorkingCopy;
    }
    if target.is_dir() && !is_empty_dir(target) && confirmed != Some(target) {
        return DestinationCheck::Confirm;
    }
    DestinationCheck::Ready
}

/// A folder named CVS is only special when it is a working copy's metadata folder.
fn contains_cvs_metadata(target: &Path) -> bool {
    let mut path = PathBuf::new();
    for part in target.components() {
        path.push(part);
        if part
            .as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case("CVS")
            && is_cvs_metadata(&path)
        {
            return true;
        }
    }
    false
}

fn is_cvs_metadata(path: &Path) -> bool {
    path.join("Entries").is_file()
        || path.join("Root").is_file()
        || path.join("Repository").is_file()
}

fn is_empty_dir(path: &Path) -> bool {
    std::fs::read_dir(path)
        .map(|mut entries| entries.next().is_none())
        .unwrap_or(false)
}

/// What the connection still needs, or why the window cannot run it. An empty form may
/// use the working copy on screen, which is what Checkout and Import opened with.
fn connection_problem(state: &CheckoutDialog, has_cvs: bool, lang: Language) -> Option<String> {
    if !state.connection.is_empty() {
        return state.connection.problem_for(lang);
    }
    let pinned = state
        .base_root
        .as_deref()
        .is_some_and(|root| !root.trim().is_empty());
    if has_cvs || pinned {
        None
    } else {
        Some(
            tr(
                lang,
                "Enter a repository, or open a CVS working copy.",
                "请输入仓库连接信息，或打开一个 CVS 工作副本。",
            )
            .to_string(),
        )
    }
}

/// The root to run with: the fields, or the working copy's own when the form is empty. An
/// explicit connection keeps a checkout into another folder on the same repository.
fn effective_root(app: &App, state: &CheckoutDialog) -> Option<String> {
    if !state.connection.is_empty() {
        return state.connection.root_if_ready();
    }
    let fallback = state
        .base_root
        .clone()
        .unwrap_or_else(|| cvsdesk::entries::clean_root(&app.root));
    let fallback = fallback.trim().to_string();
    (!fallback.is_empty()).then_some(fallback)
}

/// Validate the fields, then start a login (when a password was given) or the checkout.
/// A window is returned only when it must stay open, with a warning for the user.
pub(crate) fn apply(app: &mut App, d: Dialog) -> Option<Dialog> {
    let Dialog::Checkout(state) = d else {
        return None;
    };
    let mut state = *state;
    let lang = app.lang;
    let base = state.base.clone().unwrap_or_else(|| app.dir.clone());
    let base_has_cvs = state.base_has_cvs.unwrap_or(app.has_cvs);
    let base_root = state
        .base_root
        .clone()
        .unwrap_or_else(|| cvsdesk::entries::clean_root(&app.root));
    if app.runner.running {
        state.warning = tr(
            lang,
            "cvs is already running; wait for it to finish.",
            "cvs 已在运行；请等待其完成。",
        )
        .into();
        return Some(Dialog::Checkout(Box::new(state)));
    }
    let root_text = match effective_root(app, &state) {
        Some(root) => root,
        None => {
            state.warning =
                if state.connection.is_empty() && base_has_cvs && base_root.trim().is_empty() {
                    tr(
                        lang,
                        "This working copy has no CVS/Root. Enter a repository connection.",
                        "此工作副本没有 CVS/Root。请输入仓库连接信息。",
                    )
                    .into()
                } else {
                    state.connection.problem_for(lang).unwrap_or_else(|| {
                        tr(
                            lang,
                            "Enter a repository, or open a CVS working copy.",
                            "请输入仓库连接信息，或打开一个 CVS 工作副本。",
                        )
                        .to_string()
                    })
                };
            return Some(Dialog::Checkout(Box::new(state)));
        }
    };
    let (root, embedded) = connection::password_for(&root_text, &state.password);
    let password = if connection::is_pserver(&root) {
        embedded
    } else {
        None
    };
    let target = match checkout_target(&base, &state.module, &state.folder) {
        Ok(target) => target,
        Err(error) => {
            state.warning = error.message(lang).into();
            return Some(Dialog::Checkout(Box::new(state)));
        }
    };
    match destination_check(
        &target.dir,
        state.retry.as_ref(),
        state.confirmed.as_deref(),
        &root,
        &state.module,
    ) {
        DestinationCheck::RefuseFile => {
            state.warning = trf!(
                lang,
                "“{path}” is a file, not a folder. Choose another target.",
                "“{path}”是文件，不是文件夹。请选择其他目标。",
                path = target.dir.display()
            );
            return Some(Dialog::Checkout(Box::new(state)));
        }
        DestinationCheck::RefuseMetadata => {
            state.warning = trf!(
                lang,
                "“{path}” is, or contains, a CVS metadata entry. Choose another folder.",
                "“{path}”本身是 CVS 元数据条目或包含此类条目。请选择其他文件夹。",
                path = target.dir.display()
            );
            return Some(Dialog::Checkout(Box::new(state)));
        }
        DestinationCheck::RefuseWorkingCopy => {
            state.warning = trf!(
                lang,
                "“{path}” is already a CVS working copy. Choose another folder, or open it instead.",
                "“{path}”已经是 CVS 工作副本。请选择其他文件夹，或直接打开它。",
                path = target.dir.display()
            );
            return Some(Dialog::Checkout(Box::new(state)));
        }
        DestinationCheck::Confirm => {
            state.confirmed = Some(target.dir.clone());
            let nested = base_has_cvs && target.dir.starts_with(&base) && target.dir != base;
            state.warning = if nested {
                trf!(
                    lang,
                    "“{path}” is not empty and sits inside the working copy on screen. Click Checkout again to use it.",
                    "“{path}”非空，并且位于当前显示的工作副本内。再次点击“检出”以使用它。",
                    path = target.dir.display()
                )
            } else {
                trf!(
                    lang,
                    "“{path}” is not empty. Click Checkout again to write into it.",
                    "“{path}”非空。再次点击“检出”以写入其中。",
                    path = target.dir.display()
                )
            };
            return Some(Dialog::Checkout(Box::new(state)));
        }
        DestinationCheck::Ready => {}
    }
    let nested = base_has_cvs
        && target.dir.starts_with(&base)
        && target.dir != base
        && state.confirmed.as_deref() != Some(target.dir.as_path());
    if nested {
        state.confirmed = Some(target.dir.clone());
        state.warning = trf!(
            lang,
            "“{path}” is inside the working copy on screen. Click Checkout again to nest a new working copy here.",
            "“{path}”位于当前显示的工作副本内。再次点击“检出”以在此嵌套新的工作副本。",
            path = target.dir.display()
        );
        return Some(Dialog::Checkout(Box::new(state)));
    }
    if let Err(error) = std::fs::create_dir_all(&target.run_dir) {
        state.warning = trf!(
            lang,
            "Could not create “{path}”: {error}",
            "无法创建“{path}”：{error}",
            path = target.run_dir.display(),
            error = error
        );
        return Some(Dialog::Checkout(Box::new(state)));
    }
    state.connection.set_root(&root);
    state.password.clear();
    state.base = Some(base.clone());
    state.base_has_cvs = Some(base_has_cvs);
    state.base_root = Some(base_root);
    app.prefs.remember_root(&root);
    let pending = PendingCheckout {
        dialog: state,
        target,
        base,
    };
    match password {
        Some(password) => match begin_login(app, pending, password) {
            None => None,
            Some(pending) => {
                let mut dialog = pending.dialog;
                dialog.warning = tr(
                    lang,
                    "Could not start the login. See the Console.",
                    "无法启动登录。请查看控制台。",
                )
                .into();
                Some(Dialog::Checkout(Box::new(dialog)))
            }
        },
        None => match start_pending(app, pending) {
            None => None,
            Some(pending) => {
                let mut dialog = pending.dialog;
                dialog.warning = tr(
                    lang,
                    "Could not start the checkout. See the Console.",
                    "无法启动检出。请查看控制台。",
                )
                .into();
                Some(Dialog::Checkout(Box::new(dialog)))
            }
        },
    }
}

/// Start the actual checkout for a pending window.
pub(crate) fn start_pending(
    app: &mut App,
    mut pending: PendingCheckout,
) -> Option<PendingCheckout> {
    let req = request(
        &pending.dialog.tag,
        pending.dialog.readonly,
        &pending.dialog.module,
        &pending.target.name,
        &pending.dialog.connection.root(),
    );
    if app.start_in(pending.target.run_dir.clone(), req, OutputKind::Console) {
        app.checkout_waiting = Some(pending.target.dir.clone());
        pending.dialog.warning.clear();
        app.pending_checkout = Some(pending);
        app.notify_busy(Notice::tr("Checking out…", "正在检出…"));
        None
    } else {
        Some(pending)
    }
}

/// Log in first when the window carried a password, then run the checkout.
fn begin_login(
    app: &mut App,
    pending: PendingCheckout,
    password: String,
) -> Option<PendingCheckout> {
    let root = pending.dialog.connection.root();
    if start_login(app, root, password, LoginPurpose::Checkout) {
        app.pending_checkout = Some(pending);
        None
    } else {
        Some(pending)
    }
}

fn start_login(app: &mut App, root: String, password: String, purpose: LoginPurpose) -> bool {
    let mut req = CommandRequest::new(Cmd::Login);
    req.root = Some(root);
    req.password = Some(password);
    if app.start(req, OutputKind::Console) {
        app.login_purpose = Some(purpose);
        app.notify_busy(Notice::tr("Logging in…", "正在登录…"));
        true
    } else {
        false
    }
}

/// Open the Checkout window again after a failed login or checkout, with the same fields.
pub(crate) fn reopen(app: &mut App, pending: PendingCheckout, warning: String) {
    let mut dialog = pending.dialog;
    dialog.password.clear();
    dialog.warning = warning;
    dialog.base = Some(pending.base.clone());
    dialog.confirmed = Some(pending.target.dir.clone());
    dialog.retry = Some(RetryTarget {
        path: pending.target.dir.clone(),
        root: dialog.connection.root(),
        module: dialog.module.clone(),
    });
    app.dialog = Some(Dialog::Checkout(Box::new(dialog)));
}

/// Put a warning in the Checkout window when it is still open.
pub(crate) fn warn_dialog(app: &mut App, warning: impl Into<String>) {
    let warning = warning.into();
    let shown_in_dialog = matches!(app.dialog, Some(Dialog::Checkout(_)));
    if let Some(Dialog::Checkout(state)) = app.dialog.as_mut() {
        state.warning = warning.clone();
    }
    if !warning.is_empty() && !shown_in_dialog {
        app.notify_error(Notice::raw(warning));
    }
}

/// The List modules button: ask for the modules file and keep the window open.
pub(super) fn list_modules(app: &mut App) {
    let lang = app.lang;
    if app.runner.running {
        warn_dialog(
            app,
            tr(
                lang,
                "Stop the running cvs command first.",
                "请先停止正在运行的 cvs 命令。",
            ),
        );
        return;
    }
    let Some(Dialog::Checkout(state)) = app.dialog.as_ref() else {
        return;
    };
    let base_has_cvs = state.base_has_cvs.unwrap_or(app.has_cvs);
    let root_text = match effective_root(app, state) {
        Some(root) => root,
        None => {
            let warning = connection_problem(state, base_has_cvs, lang).unwrap_or_else(|| {
                tr(
                    lang,
                    "Enter a repository, or open a CVS working copy.",
                    "请输入仓库连接信息，或打开一个 CVS 工作副本。",
                )
                .to_string()
            });
            warn_dialog(app, warning);
            return;
        }
    };
    let (root, password) = connection::password_for(&root_text, &state.password);
    let password = if connection::is_pserver(&root) {
        password
    } else {
        None
    };
    if let Some(Dialog::Checkout(state)) = app.dialog.as_mut() {
        state.connection.set_root(&root);
        state.password.clear();
        state.warning.clear();
    }
    let started = match password {
        Some(password) => {
            let purpose_root = root.clone();
            start_login(
                app,
                root,
                password,
                LoginPurpose::Modules { root: purpose_root },
            )
        }
        None => start_module_list(app, root),
    };
    if !started {
        warn_dialog(
            app,
            tr(
                lang,
                "Could not start the module list. See the Console.",
                "无法启动模块列表读取。请查看控制台。",
            ),
        );
    }
}

/// The command behind List modules, also used after a login started by that button.
pub(crate) fn start_module_list(app: &mut App, root: String) -> bool {
    let req = modules_request(&root);
    if app.start(req, OutputKind::Console) {
        app.module_list_waiting = true;
        app.notify_busy(Notice::tr(
            "Reading the module list — see the Console",
            "正在读取模块列表——请查看控制台",
        ));
        true
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &str = ":pserver:ann@host:/repo";
    const MODULE: &str = "proj";

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cvsdesk-{}-{}-{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn window_texts(ctx: &egui::Context, mut draw: impl FnMut()) -> Vec<String> {
        fn collect(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(text) => out.push(text.galley.text().to_owned()),
                egui::Shape::Vec(shapes) => {
                    for shape in shapes {
                        collect(shape, out);
                    }
                }
                _ => {}
            }
        }

        let mut input = egui::RawInput::default();
        input.screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(900.0, 700.0),
        ));
        let mut texts = Vec::new();
        for _ in 0..2 {
            let output = crate::app::ui::test_run(ctx, input.clone(), |_ui| draw());
            texts.clear();
            for clipped in &output.shapes {
                collect(&clipped.shape, &mut texts);
            }
        }
        texts
    }

    #[test]
    fn the_checkout_window_says_what_the_connection_is_missing() {
        let ctx = egui::Context::default();
        crate::app::ui::fonts::install(&ctx);
        let mut state = CheckoutDialog::new("", false, String::new());
        state.module = MODULE.into();
        let base = PathBuf::from(r"C:\work");
        let texts = window_texts(&ctx, || {
            let _ = show(&ctx, &mut state, &base, false, false, Language::En);
        });

        assert!(
            texts
                .iter()
                .any(|text| text == "Enter a repository, or open a CVS working copy."),
            "the missing connection must be visible, not only in a hover tooltip: {texts:?}"
        );
    }

    #[test]
    fn checkout_runs_against_the_root_in_the_dialog() {
        let req = request("HEAD", false, "proj", "", ":pserver:ann@host:/repo");
        assert_eq!(req.root.as_deref(), Some(":pserver:ann@host:/repo"));
        assert_eq!(req.files, vec!["proj"]);
        assert!(
            req.tag.is_empty(),
            "HEAD is the default and is not sent as a sticky tag"
        );
    }

    #[test]
    fn a_password_in_the_opening_root_moves_to_the_password_field() {
        let state = CheckoutDialog::new("", false, ":pserver:ann:secret@host:/repo".into());
        assert_eq!(state.password, "secret");
        assert_eq!(state.connection.root(), ":pserver:ann@host:/repo");
    }

    #[test]
    fn a_structured_connection_names_the_checkout_root() {
        let base = temp_dir("checkout-fields");
        let mut state = CheckoutDialog::new("", false, String::new());
        state.module = MODULE.into();
        state.connection.host = "host".into();
        state.connection.user = "ann".into();
        state.connection.path = "/repo".into();
        let pending = pending_for_test(state, &base);
        assert_eq!(pending.dialog.connection.root(), ROOT);
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn an_incomplete_connection_stays_open_without_running_cvs() {
        let mut app = crate::app::tests::app_with_rows(Vec::new());
        app.has_cvs = false;
        app.root.clear();
        let mut state = CheckoutDialog::new("", false, String::new());
        state.module = MODULE.into();
        state.connection.host = "host".into();
        let returned = apply(&mut app, Dialog::Checkout(Box::new(state)));
        let Some(Dialog::Checkout(state)) = returned else {
            panic!("the window must stay open");
        };
        assert!(
            state.warning.contains("repository path"),
            "{}",
            state.warning
        );
        assert!(
            !app.runner.running,
            "nothing may start before the path is named"
        );
    }

    #[test]
    fn a_checkout_memory_never_keeps_a_password_from_the_root() {
        let mut state = CheckoutDialog::new("", false, ROOT.into());
        state.module = MODULE.into();
        state.connection.raw = ":pserver:ann:secret@host:/repo".into();
        state.connection.raw_mode = true;
        let memory = CheckoutMemory::from_dialog(&state);
        assert_eq!(memory.root, ROOT);
    }

    #[test]
    fn a_default_head_tag_sends_no_revision() {
        let req = request("HEAD", false, "proj", "", ":pserver:ann@host:/repo");
        let args = req.to_args(":pserver:ann@host:/repo", &[]);
        assert!(
            !args.iter().any(|arg| arg == "-r"),
            "HEAD is not sent as a revision: {args:?}"
        );
    }

    #[test]
    fn the_checkout_takes_only_the_named_folder() {
        let req = request("HEAD", false, "proj", "", ":pserver:ann@host:/repo");
        assert_eq!(
            req.to_args(":pserver:ann@host:/repo", &[]),
            vec!["-d", ":pserver:ann@host:/repo", "checkout", "-l", "proj"],
            "subfolders stay on the server until Update All fetches them"
        );
    }

    #[test]
    fn a_root_password_is_not_put_on_the_checkout_command() {
        let req = request("HEAD", false, "proj", "", ":pserver:ann:secret@host:/repo");
        assert_eq!(req.root.as_deref(), Some(":pserver:ann@host:/repo"));
    }

    #[test]
    fn the_module_list_is_a_read_only_checkout() {
        let req = modules_request(":pserver:ann@host:/repo");
        let root = req.root.clone().unwrap_or_default();
        assert_eq!(
            req.to_args(&root, &[]),
            vec!["-d", ":pserver:ann@host:/repo", "checkout", "-c"]
        );
    }

    #[test]
    fn a_named_tag_and_readonly_survive() {
        let req = request("Release_1_0", true, " proj ", "", ":pserver:ann@host:/repo");
        assert_eq!(req.tag, "Release_1_0");
        assert!(req.readonly);
        assert_eq!(req.files, vec!["proj"], "the module is trimmed");
    }

    #[test]
    fn the_folder_is_the_destination_checkout_is_given() {
        let req = request("HEAD", false, "proj", " work ", ":pserver:ann@host:/repo");
        assert_eq!(req.destination, "work");
        assert_eq!(
            req.to_args("", &[]),
            vec!["checkout", "-d", "work", "-l", "proj"]
        );
    }

    #[test]
    fn an_empty_folder_checks_out_the_module_under_this_folder() {
        let base = Path::new("C:\\work");
        let target = checkout_target(base, "proj", "").unwrap();
        assert_eq!(target.run_dir, base);
        assert_eq!(target.dir, base.join("proj"));
        assert_eq!(target.name, "proj");

        let target = checkout_target(base, "tools/proj", "  ").unwrap();
        assert_eq!(target.run_dir, base);
        assert_eq!(
            target.dir,
            base.join("proj"),
            "cvs names the folder after the module's last part"
        );
    }

    #[test]
    fn a_folder_name_under_this_folder_is_the_destination() {
        let base = Path::new("C:\\work");
        let target = checkout_target(base, "proj", "custom").unwrap();
        assert_eq!(target.run_dir, base);
        assert_eq!(target.dir, base.join("custom"));
        assert_eq!(target.name, "custom");

        let target = checkout_target(base, "proj", "sub/custom").unwrap();
        assert_eq!(target.run_dir, base.join("sub"));
        assert_eq!(target.dir, base.join("sub").join("custom"));
        assert_eq!(target.name, "custom");
    }

    #[cfg(windows)]
    #[test]
    fn an_absolute_folder_runs_in_its_parent() {
        let base = Path::new("C:\\work");
        let target = checkout_target(base, "proj", "D:\\out\\custom").unwrap();
        assert_eq!(target.run_dir, Path::new("D:\\out"));
        assert_eq!(target.dir, Path::new("D:\\out\\custom"));
        assert_eq!(target.name, "custom");
    }

    #[test]
    fn a_missing_module_is_named_as_such() {
        let base = Path::new("C:\\work");
        assert_eq!(
            checkout_target(base, "  ", "").unwrap_err(),
            CheckoutTargetError::NoModule
        );
    }

    #[test]
    fn the_folder_already_on_screen_is_refused() {
        let base = Path::new("C:\\work");
        assert_eq!(
            checkout_target(base, "proj", ".").unwrap_err(),
            CheckoutTargetError::CurrentFolder
        );
    }

    #[test]
    fn an_empty_folder_is_ready_without_asking() {
        let base = temp_dir("checkout-empty");
        let target = base.join("proj");
        assert_eq!(
            destination_check(&target, None, None, ROOT, MODULE),
            DestinationCheck::Ready
        );
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn a_folder_with_files_asks_once() {
        let base = temp_dir("checkout-files");
        let target = base.join("proj");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("a.txt"), b"x").unwrap();

        assert_eq!(
            destination_check(&target, None, None, ROOT, MODULE),
            DestinationCheck::Confirm
        );
        assert_eq!(
            destination_check(&target, None, Some(&target), ROOT, MODULE),
            DestinationCheck::Ready
        );
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn a_working_copy_is_refused_unless_it_is_the_failed_target() {
        let base = temp_dir("checkout-cvs");
        let target = base.join("proj");
        std::fs::create_dir_all(target.join("CVS")).unwrap();
        std::fs::write(target.join("a.txt"), b"x").unwrap();
        let retry = RetryTarget {
            path: target.clone(),
            root: ROOT.to_string(),
            module: MODULE.to_string(),
        };

        assert_eq!(
            destination_check(&target, None, None, ROOT, MODULE),
            DestinationCheck::RefuseWorkingCopy
        );
        assert_eq!(
            destination_check(&target, Some(&retry), Some(&target), ROOT, MODULE),
            DestinationCheck::Ready,
            "a retry may finish the folder the failed checkout already made"
        );
        assert_eq!(
            destination_check(
                &target,
                Some(&retry),
                Some(&target),
                ":pserver:ann@other:/repo",
                MODULE
            ),
            DestinationCheck::RefuseWorkingCopy,
            "another root must not write into the failed folder"
        );
        assert_eq!(
            destination_check(&target, Some(&retry), Some(&target), ROOT, "another"),
            DestinationCheck::RefuseWorkingCopy,
            "another module must not write into the failed folder"
        );
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn a_pinned_base_keeps_its_working_copy_context() {
        let base = temp_dir("checkout-pinned");
        let app_base = temp_dir("checkout-pinned-app");
        let mut app = crate::app::tests::app_with_rows(Vec::new());
        app.dir = app_base.clone();
        app.has_cvs = false;
        app.root.clear();

        let mut state = CheckoutDialog::new("", false, ROOT.into());
        state.module = MODULE.into();
        state.folder = "sub".into();
        state.base = Some(base.clone());
        state.base_has_cvs = Some(true);
        state.base_root = Some(ROOT.into());

        let returned = apply(&mut app, Dialog::Checkout(Box::new(state)));

        let Some(Dialog::Checkout(state)) = returned else {
            panic!("the window must stay open for the nested confirmation");
        };
        assert!(
            state.warning.contains("inside the working copy"),
            "{}",
            state.warning
        );
        assert!(
            !app.runner.running,
            "nothing may run before the user confirms"
        );

        std::fs::remove_dir_all(&base).ok();
        std::fs::remove_dir_all(&app_base).ok();
    }

    #[test]
    fn a_file_in_the_target_path_is_refused() {
        let base = temp_dir("checkout-file");
        let target = base.join("proj");
        std::fs::write(&target, b"x").unwrap();
        assert_eq!(
            destination_check(&target, None, None, ROOT, MODULE),
            DestinationCheck::RefuseFile
        );
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn a_cvs_metadata_folder_is_refused() {
        let base = temp_dir("checkout-metadata");
        let target = base.join("CVS");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("Root"), b"x").unwrap();
        assert_eq!(
            destination_check(&target, None, None, ROOT, MODULE),
            DestinationCheck::RefuseMetadata
        );
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn a_target_inside_a_cvs_folder_is_refused() {
        let base = temp_dir("checkout-metadata-inside");
        let target = base.join("CVS").join("proj");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(base.join("CVS").join("Root"), b"x").unwrap();
        assert_eq!(
            destination_check(&target, None, None, ROOT, MODULE),
            DestinationCheck::RefuseMetadata
        );
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn a_plain_folder_named_cvs_is_not_metadata() {
        let base = temp_dir("checkout-plain-cvs");
        let target = base.join("cvs").join("proj");
        std::fs::create_dir_all(&target).unwrap();
        assert_eq!(
            destination_check(&target, None, None, ROOT, MODULE),
            DestinationCheck::Ready,
            "a workspace folder named cvs is not a metadata folder"
        );
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn a_cvs_file_in_the_target_is_refused() {
        let base = temp_dir("checkout-metadata-file");
        let target = base.join("proj");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("CVS"), b"x").unwrap();
        assert_eq!(
            destination_check(&target, None, None, ROOT, MODULE),
            DestinationCheck::RefuseMetadata
        );
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn editing_the_request_forgets_a_confirmation_but_not_the_retry() {
        let mut state = CheckoutDialog::new("", false, ROOT.into());
        state.module = MODULE.into();
        state.confirmed = Some(PathBuf::from("C:\\work\\proj"));
        state.retry = Some(RetryTarget {
            path: PathBuf::from("C:\\work\\proj"),
            root: ROOT.into(),
            module: MODULE.into(),
        });

        let root = state.connection.root();
        state.forget_confirmation_if_request_changed(&root, MODULE);
        assert!(state.confirmed.is_some(), "an unchanged request keeps it");

        state.module = "another".into();
        state.forget_confirmation_if_request_changed(&root, MODULE);
        assert!(state.confirmed.is_none(), "another module asks again");
    }

    #[test]
    fn an_empty_root_uses_the_current_working_copy_root() {
        let mut app = crate::app::tests::app_with_rows(Vec::new());
        app.has_cvs = true;
        app.root = ROOT.into();
        let mut state = CheckoutDialog::new("", false, String::new());
        assert_eq!(effective_root(&app, &state).as_deref(), Some(ROOT));

        state.connection = ConnectionForm::from_root(":pserver:bob@host:/repo");
        assert_eq!(
            effective_root(&app, &state).as_deref(),
            Some(":pserver:bob@host:/repo")
        );
    }

    #[test]
    fn a_pinned_base_keeps_its_own_root() {
        let mut app = crate::app::tests::app_with_rows(Vec::new());
        app.has_cvs = false;
        app.root.clear();
        let mut state = CheckoutDialog::new("", false, String::new());
        state.base_root = Some(":pserver:base@host:/repo".into());
        assert_eq!(
            effective_root(&app, &state).as_deref(),
            Some(":pserver:base@host:/repo"),
            "a retry after navigation still uses the working copy it came from"
        );
    }

    #[test]
    fn a_successful_checkout_is_offered_again_for_the_same_root() {
        let mut state = CheckoutDialog::new("HEAD", false, ":pserver:ann@host:/repo".into());
        state.module = "proj".into();
        state.folder = "work".into();
        state.password = "secret".into();
        let memory = CheckoutMemory::from_dialog(&state);

        let mut next = CheckoutDialog::new("HEAD", false, ":pserver:ann@host:/repo".into());
        memory.restore(&mut next);
        assert_eq!(next.module, "proj");
        assert_eq!(next.folder, "work");
        assert!(next.password.is_empty(), "a password is never remembered");

        let mut other = CheckoutDialog::new("HEAD", false, ":pserver:ann@other:/repo".into());
        memory.restore(&mut other);
        assert!(other.module.is_empty(), "another root starts empty");
    }
}
