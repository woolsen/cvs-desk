//! The menu bar.

use cvsdesk::cvs::{Cmd, CommandRequest};

use crate::app::dialogs::{ConnectionForm, Dialog};
use crate::app::files::SortKey;
use crate::app::i18n::{tr, Language, Notice};
use crate::app::{App, OutputKind};

impl App {
    // -- ui -----------------------------------------------------------------

    pub(super) fn ui_menu(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame) {
        let lang = self.lang;
        // A folder without a `CVS/Root` has nothing for these commands to act on. They
        // stay visible but greyed, so the reason is on screen instead of in an error.
        let has_folder = self.has_folder;
        let in_project = has_folder && !self.root.is_empty();
        let open_folder_first = tr(lang, "Open a folder first", "请先打开文件夹");
        let history_ready = self.selected.len() == 1
            && self
                .selected
                .iter()
                .next()
                .and_then(|index| self.rows.get(*index))
                .is_some_and(|row| !row.is_dir && row.origin != cvsdesk::entries::Origin::Remote);
        egui::Panel::top("menu").show(ui, |ui| {
            egui::MenuBar::new().ui(ui, |ui| {
                ui.menu_button(tr(lang, "File", "文件"), |ui| {
                    if ui.button(tr(lang, "Open folder…", "打开文件夹…")).clicked() {
                        self.open_folder(frame);
                        ui.close();
                    }
                    ui.separator();
                    let stop_hint = tr(
                        lang,
                        "Stop the running cvs command first",
                        "请先停止正在运行的 cvs 命令",
                    );
                    let checkout = ui
                        .add_enabled(
                            !self.runner.running,
                            egui::Button::new(tr(lang, "Checkout…", "检出…")),
                        )
                        .on_disabled_hover_text(stop_hint);
                    if checkout.clicked() {
                        self.open_checkout_dialog();
                        ui.close();
                    }
                    let import_hint = if has_folder {
                        stop_hint
                    } else {
                        open_folder_first
                    };
                    let import = ui
                        .add_enabled(
                            !self.runner.running && has_folder,
                            egui::Button::new(tr(lang, "Import…", "导入…")),
                        )
                        .on_disabled_hover_text(import_hint);
                    if import.clicked() {
                        self.open_dialog(Dialog::Import {
                            vendor: String::new(),
                            release: String::new(),
                            message: String::new(),
                            module: String::new(),
                            connection: ConnectionForm::from_root(&self.default_connection()),
                        });
                        ui.close();
                    }
                    let init = ui
                        .add_enabled(
                            !self.runner.running && has_folder,
                            egui::Button::new(tr(lang, "Init", "初始化")),
                        )
                        .on_disabled_hover_text(import_hint);
                    if init.clicked() {
                        let mut req = CommandRequest::new(Cmd::Init);
                        req.files.clear();
                        self.start(req, OutputKind::Console);
                        ui.close();
                    }
                    ui.separator();
                    if ui.button(tr(lang, "Exit", "退出")).clicked() {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });

                ui.menu_button(tr(lang, "View", "视图"), |ui| {
                    if !has_folder {
                        ui.label(
                            egui::RichText::new(open_folder_first).small().weak(),
                        );
                        ui.separator();
                    }
                    ui.add_enabled_ui(has_folder, |ui| {
                    if ui
                        .add_enabled(
                            self.history.can_back(),
                            egui::Button::new(tr(lang, "Back", "后退")),
                        )
                        .clicked()
                    {
                        self.go_back();
                        ui.close();
                    }
                    if ui
                        .add_enabled(
                            self.history.can_forward(),
                            egui::Button::new(tr(lang, "Forward", "前进")),
                        )
                        .clicked()
                    {
                        self.go_forward();
                        ui.close();
                    }
                    if ui
                        .add_enabled(
                            self.can_go_up(),
                            egui::Button::new(tr(lang, "Up", "上一级")),
                        )
                        .clicked()
                    {
                        self.go_up();
                        ui.close();
                    }
                    ui.separator();
                    if ui.button(tr(lang, "Reload view", "重新加载视图")).clicked() {
                        self.reload();
                        self.output = OutputKind::Console;
                        ui.close();
                    }
                    if ui
                        .add_enabled(
                            in_project,
                            egui::Button::new(tr(lang, "Refresh server list", "刷新服务器列表")),
                        )
                        .on_hover_text(tr(
                            lang,
                            "Read this folder's files and direct subfolders again",
                            "重新读取此文件夹的文件和直接子文件夹",
                        ))
                        .clicked()
                    {
                        self.refresh_remote_listing();
                        ui.close();
                    }
                    if ui
                        .button(tr(lang, "Explore", "在资源管理器中打开"))
                        .clicked()
                    {
                        self.explore();
                        ui.close();
                    }
                    if ui
                        .button(tr(lang, "Search this folder", "搜索此文件夹"))
                        .clicked()
                    {
                        self.open_search();
                        ui.close();
                    }
                    if ui
                        .button(tr(lang, "Select all shown", "选择所有显示的项"))
                        .on_hover_text(tr(
                            lang,
                            "Select every row the current view shows (Ctrl+A).",
                            "选择当前视图中显示的所有行（Ctrl+A）。",
                        ))
                        .clicked()
                    {
                        self.select_all_shown();
                        ui.close();
                    }
                    ui.separator();
                    ui.menu_button(tr(lang, "Show", "显示"), |ui| {
                        let f = &mut self.filters;
                        let mut changed = false;
                        changed |= ui
                            .checkbox(
                                &mut f.unchanged,
                                tr(lang, "Up-to-date files", "已是最新的文件"),
                            )
                            .changed();
                        changed |= ui
                            .checkbox(&mut f.changed, tr(lang, "Locally modified", "本地已修改"))
                            .changed();
                        changed |= ui
                            .checkbox(&mut f.added, tr(lang, "Locally added", "本地已添加"))
                            .changed();
                        changed |= ui
                            .checkbox(&mut f.removed, tr(lang, "Locally removed", "本地已移除"))
                            .changed();
                        changed |= ui
                            .checkbox(&mut f.conflicts, tr(lang, "Conflicts", "冲突"))
                            .changed();
                        changed |= ui
                            .checkbox(&mut f.unknown, tr(lang, "Untracked", "未跟踪"))
                            .changed();
                        changed |= ui
                            .checkbox(
                                &mut f.hide_unknown,
                                tr(lang, "Hide untracked files", "隐藏未跟踪的文件"),
                            )
                            .changed();
                        changed |= ui
                            .checkbox(&mut f.missing, tr(lang, "Missing locally", "本地缺失"))
                            .changed();
                        changed |= ui
                            .checkbox(
                                &mut f.hide_missing,
                                tr(lang, "Hide missing files", "隐藏缺失的文件"),
                            )
                            .changed();
                        changed |= ui
                            .checkbox(&mut f.folders, tr(lang, "Sub-folders", "子文件夹"))
                            .changed();
                        if changed {
                            self.order_dirty = true;
                        }
                    });
                    ui.menu_button(tr(lang, "Sort by", "排序方式"), |ui| {
                        let active = self.effective_sort();
                        let mut keys = vec![SortKey::Name, SortKey::State, SortKey::Revision];
                        if self.has_row_tags() {
                            keys.push(SortKey::Tag);
                        }
                        keys.push(SortKey::Date);
                        for k in keys {
                            let label = if active == k {
                                format!(
                                    "{} {}",
                                    k.label(lang),
                                    if self.sort_asc { "↑" } else { "↓" }
                                )
                            } else {
                                k.label(lang).to_owned()
                            };
                            if ui.radio(active == k, label).clicked() {
                                self.flip_sort(k);
                            }
                        }
                    });
                    });
                });

                ui.menu_button(tr(lang, "Modify", "修改"), |ui| {
                    if !in_project {
                        project_hint(ui, lang, has_folder);
                    }
                    ui.add_enabled_ui(in_project, |ui| {
                        if ui.button(tr(lang, "Update", "更新")).clicked() {
                            self.cvs_command(Cmd::Update);
                            ui.close();
                        }
                        if ui
                            .button(tr(
                                lang,
                                "Update All (Including New Folders)",
                                "更新全部（含新文件夹）",
                            ))
                            .on_hover_text(tr(
                                lang,
                                "Update the selected items (including ones still on the server), or this folder and its subfolders when nothing is selected. New subfolders on the server are created too",
                                "更新选中的项目（包括仍在服务器上的项目）；未选中时更新此文件夹及其子文件夹。服务器上新增的子文件夹也会一并创建",
                            ))
                            .clicked()
                        {
                            self.update_whole_folder();
                            ui.close();
                        }
                        if ui.button(tr(lang, "Commit…", "提交…")).clicked() {
                            let template = self.prefs.log_template.clone();
                            self.open_commit_dialog(template);
                            ui.close();
                        }
                        ui.separator();
                        if ui.button(tr(lang, "Add", "添加")).clicked() {
                            self.cvs_command(Cmd::Add);
                            ui.close();
                        }
                        if ui.button(tr(lang, "Add Binary", "添加为二进制")).clicked() {
                            self.cvs_command(Cmd::AddBinary);
                            ui.close();
                        }
                        if ui
                            .button(tr(lang, "Add Unicode", "添加为 Unicode"))
                            .clicked()
                        {
                            self.cvs_command(Cmd::AddUnicode);
                            ui.close();
                        }
                        if ui.button(tr(lang, "Remove", "移除")).clicked() {
                            self.request_remove();
                            ui.close();
                        }
                        if ui.button(tr(lang, "Move To Trash", "移到回收站")).clicked() {
                            self.request_move_to_trash();
                            ui.close();
                        }
                        ui.separator();
                        if ui.button(tr(lang, "Edit", "编辑")).clicked() {
                            self.edit_selected();
                            ui.close();
                        }
                        if ui.button(tr(lang, "Reserved Edit", "保留编辑")).clicked() {
                            self.checked_out_edit();
                            ui.close();
                        }
                        if ui.button(tr(lang, "Unedit", "取消保留编辑")).clicked() {
                            self.request_unedit();
                            ui.close();
                        }
                        ui.separator();
                        if ui.button(tr(lang, "Watch On", "开启监视")).clicked() {
                            self.cvs_command(Cmd::WatchOn);
                            ui.close();
                        }
                        if ui.button(tr(lang, "Watch Off", "关闭监视")).clicked() {
                            self.cvs_command(Cmd::WatchOff);
                            ui.close();
                        }
                    });
                });

                ui.menu_button(tr(lang, "Query", "查询"), |ui| {
                    if !in_project {
                        project_hint(ui, lang, has_folder);
                    }
                    ui.add_enabled_ui(in_project, |ui| {
                        if ui.button(tr(lang, "Query Update", "查询更新")).clicked() {
                            self.cvs_command(Cmd::QueryUpdate);
                            ui.close();
                        }
                        if ui
                            .add_enabled(
                                history_ready,
                                egui::Button::new(tr(lang, "File History…", "文件历史…")),
                            )
                            .on_hover_text(tr(
                                lang,
                                "Select one local file to see its history",
                                "请选择一个本地文件以查看其历史记录",
                            ))
                            .clicked()
                        {
                            self.history_selected();
                            ui.close();
                        }
                        if cmd_item(ui, lang, &Cmd::Status) {
                            self.cvs_command(Cmd::Status);
                            ui.close();
                        }
                        if cmd_item(ui, lang, &Cmd::Annotate) {
                            self.cvs_command(Cmd::Annotate);
                            ui.close();
                        }
                        if ui.button(tr(lang, "Editors", "编辑者")).clicked() {
                            self.cvs_command(Cmd::Editors);
                            ui.close();
                        }
                        if ui.button(tr(lang, "Watchers", "监视者")).clicked() {
                            self.cvs_command(Cmd::Watchers);
                            ui.close();
                        }
                    });
                });

                ui.menu_button(tr(lang, "Tools", "工具"), |ui| {
                    if ui.button(tr(lang, "Command Line…", "命令行…")).clicked() {
                        self.open_dialog(Dialog::CommandLine {
                            text: "cvs ".to_string(),
                        });
                        ui.close();
                    }
                    if ui.button(tr(lang, "Preferences…", "偏好设置…")).clicked() {
                        self.open_dialog(Dialog::Preferences {
                            tab: 0,
                            draft: Box::new(self.prefs.clone()),
                            language: self.lang,
                        });
                        ui.close();
                    }
                });

                ui.menu_button(tr(lang, "Help", "帮助"), |ui| {
                    if ui
                        .button(tr(lang, "Open Log Folder", "打开日志文件夹"))
                        .clicked()
                    {
                        self.open_log_folder();
                        ui.close();
                    }
                    if ui
                        .button(tr(lang, "Copy Diagnostics", "复制诊断信息"))
                        .clicked()
                    {
                        ui.ctx().copy_text(cvsdesk::diag::diagnostics_tail(120));
                        self.notify_success(Notice::tr(
                            "Diagnostics copied to the clipboard",
                            "诊断信息已复制到剪贴板",
                        ));
                        ui.close();
                    }
                    if ui
                        .button(tr(lang, "Check for Updates…", "检查更新…"))
                        .clicked()
                    {
                        self.open_update();
                        ui.close();
                    }
                    ui.separator();
                    if ui.button(tr(lang, "About", "关于")).clicked() {
                        self.open_dialog(Dialog::About);
                        ui.close();
                    }
                });

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.runner.running {
                        ui.label(
                            egui::RichText::new(tr(lang, "cvs running", "cvs 正在运行"))
                                .color(egui::Color32::from_rgb(180, 80, 0)),
                        );
                    }
                });
            });
        });
    }
}

/// A short line at the top of a menu whose commands need a working copy.
fn project_hint(ui: &mut egui::Ui, lang: Language, has_folder: bool) {
    let text = if has_folder {
        tr(
            lang,
            "This folder is not a CVS working copy.",
            "此文件夹不是 CVS 工作副本。",
        )
    } else {
        tr(lang, "Open a folder first.", "请先打开文件夹。")
    };
    ui.label(egui::RichText::new(text).small().weak());
    ui.separator();
}

/// A menu row for one CVS command. The command prints its own English menu name for
/// generic callers; the window supplies the bilingual labels here.
fn cmd_item(ui: &mut egui::Ui, lang: Language, cmd: &Cmd) -> bool {
    ui.button(cmd_label(cmd, lang)).clicked()
}

fn cmd_label(cmd: &Cmd, lang: Language) -> &'static str {
    match cmd {
        Cmd::Update => tr(lang, "Update", "更新"),
        Cmd::QueryUpdate => tr(lang, "Query Update", "查询更新"),
        Cmd::Commit => tr(lang, "Commit…", "提交…"),
        Cmd::Add => tr(lang, "Add", "添加"),
        Cmd::AddBinary => tr(lang, "Add Binary", "添加为二进制"),
        Cmd::AddUnicode => tr(lang, "Add Unicode", "添加为 Unicode"),
        Cmd::Remove => tr(lang, "Remove", "移除"),
        Cmd::Log => tr(lang, "Log", "日志"),
        Cmd::Status => tr(lang, "Status", "状态"),
        Cmd::Annotate => tr(lang, "Annotate", "逐行标注"),
        Cmd::Tag => tr(lang, "Create Tag…", "创建标签…"),
        Cmd::Rtag => tr(lang, "Create Rtag…", "创建 Rtag…"),
        Cmd::Checkout => tr(lang, "Checkout…", "检出…"),
        Cmd::Import => tr(lang, "Import…", "导入…"),
        Cmd::Init => tr(lang, "Init", "初始化"),
        Cmd::Edit => tr(lang, "Edit", "编辑"),
        Cmd::Unedit => tr(lang, "Unedit", "取消保留编辑"),
        Cmd::Editors => tr(lang, "Editors", "编辑者"),
        Cmd::Watchers => tr(lang, "Watchers", "监视者"),
        Cmd::WatchOn => tr(lang, "Watch On", "开启监视"),
        Cmd::WatchOff => tr(lang, "Watch Off", "关闭监视"),
        Cmd::Login => tr(lang, "Login…", "登录…"),
        Cmd::Logout => tr(lang, "Logout", "注销"),
        Cmd::Rdiff => tr(lang, "Patch (rdiff)", "补丁 (rdiff)"),
        Cmd::Rlog => tr(lang, "Repository Log", "仓库日志"),
    }
}
