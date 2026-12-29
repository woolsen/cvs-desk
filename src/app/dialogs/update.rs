//! Software Update: the window that checks, downloads and installs a release.

use crate::app::i18n::{tr, trf, Language};
use crate::app::update::{Job, State, CURRENT};

use super::DialogAction;

const ERROR: egui::Color32 = egui::Color32::from_rgb(180, 60, 60);

pub(super) fn show(ctx: &egui::Context, job: &Job, lang: Language) -> Option<DialogAction> {
    let mut open = true;
    let mut action = None;
    // Replacing the two programs must finish: while it runs the window cannot be closed.
    let closable = !matches!(job.state, State::Installing);
    let mut window = egui::Window::new(tr(lang, "Software Update", "软件更新"))
        .drag_area(egui::WindowDrag::Anywhere)
        .collapsible(false)
        .resizable(false)
        .default_width(470.0);
    if closable {
        window = window.open(&mut open);
    }
    window.show(ctx, |ui| {
        match &job.state {
            State::Checking => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(tr(
                        lang,
                        "Checking github.com for a newer release…",
                        "正在检查 github.com 上是否有新版本…",
                    ));
                });
            }
            State::Current => {
                ui.label(trf!(
                    lang,
                    "CVS Desk {version} is the latest version.",
                    "CVS Desk {version} 已是最新版本。",
                    version = CURRENT
                ));
            }
            State::Available { release } => {
                ui.label(trf!(
                    lang,
                    "Version {version} is available. You have {current}.",
                    "有可用版本 {version}。当前版本为 {current}。",
                    version = release.version,
                    current = CURRENT
                ));
                if job.portable() {
                    ui.label(tr(
                        lang,
                        "The release package is downloaded from GitHub, checked against its SHA-256, and the two programs in this folder are replaced. Restart to use the new version.",
                        "发行包将从 GitHub 下载并校验 SHA-256，然后替换此文件夹中的两个程序。重启后即可使用新版本。",
                    ));
                } else {
                    ui.label(tr(
                        lang,
                        "The installer is downloaded from GitHub and checked against its SHA-256. CVS Desk closes while it runs.",
                        "安装程序将从 GitHub 下载并校验 SHA-256。安装运行期间 CVS Desk 会关闭。",
                    ));
                }
            }
            State::Downloading {
                release,
                done,
                total,
            } => {
                ui.label(trf!(
                    lang,
                    "Downloading {version}…",
                    "正在下载 {version}…",
                    version = release.version
                ));
                match total {
                    Some(total) if *total > 0 => {
                        ui.add(
                            egui::ProgressBar::new(*done as f32 / *total as f32).show_percentage(),
                        );
                        ui.label(trf!(
                            lang,
                            "{done} of {total}",
                            "{done} / {total}",
                            done = size(*done),
                            total = size(*total)
                        ));
                    }
                    _ => {
                        ui.add(egui::ProgressBar::new(0.0).animate(true));
                        ui.label(trf!(
                            lang,
                            "{done} downloaded",
                            "已下载 {done}",
                            done = size(*done)
                        ));
                    }
                }
            }
            State::Installing => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(tr(lang, "Installing…", "正在安装…"));
                });
            }
            State::Installed { version } => {
                ui.label(trf!(
                    lang,
                    "Updated to {version}.",
                    "已更新到 {version}。",
                    version = version
                ));
                if job.portable() {
                    ui.label(tr(
                        lang,
                        "Restart to use the new version.",
                        "重启后即可使用新版本。",
                    ));
                } else {
                    ui.label(tr(
                        lang,
                        "The installer is ready. CVS Desk closes while it runs.",
                        "安装程序已就绪。安装运行期间 CVS Desk 会关闭。",
                    ));
                }
            }
            State::Failed { reason } => {
                ui.colored_label(ERROR, reason.text(lang));
            }
        }
        ui.separator();
        ui.horizontal(|ui| {
            match &job.state {
                State::Available { .. } => {
                    if ui
                        .button(tr(lang, "Download and Install", "下载并安装"))
                        .clicked()
                    {
                        action = Some(DialogAction::UpdateDownload);
                    }
                    if ui.button(tr(lang, "Close", "关闭")).clicked() {
                        action = Some(DialogAction::Close);
                    }
                }
                State::Downloading { .. } => {
                    if ui.button(tr(lang, "Cancel", "取消")).clicked() {
                        action = Some(DialogAction::UpdateCancel);
                    }
                }
                State::Installed { .. } => {
                    let label = if job.portable() {
                        tr(lang, "Restart Now", "立即重启")
                    } else {
                        tr(lang, "Install and Close", "安装并关闭")
                    };
                    if ui.button(label).clicked() {
                        action = Some(DialogAction::UpdateRestart);
                    }
                    if ui.button(tr(lang, "Later", "稍后")).clicked() {
                        action = Some(DialogAction::Close);
                    }
                }
                State::Failed { .. } => {
                    if ui.button(tr(lang, "Try Again", "重试")).clicked() {
                        action = Some(DialogAction::UpdateRetry);
                    }
                    if ui.button(tr(lang, "Close", "关闭")).clicked() {
                        action = Some(DialogAction::Close);
                    }
                }
                State::Checking => {
                    if ui.button(tr(lang, "Close", "关闭")).clicked() {
                        action = Some(DialogAction::Close);
                    }
                }
                State::Current => {
                    if ui.button(tr(lang, "Close", "关闭")).clicked() {
                        action = Some(DialogAction::Close);
                    }
                }
                State::Installing => {}
            }
            ui.hyperlink_to(tr(lang, "Release Page", "发布页面"), &job.page);
        });
    });
    if !open {
        action = Some(DialogAction::Close);
    }
    action
}

/// A download size a reader can judge at a glance.
fn size(bytes: u64) -> String {
    let mib = bytes as f64 / (1024.0 * 1024.0);
    if mib >= 1.0 {
        format!("{mib:.1} MB")
    } else {
        format!("{} KB", bytes / 1024)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_size_reads_in_megabytes_once_it_is_one() {
        assert_eq!(size(512 * 1024), "512 KB");
        assert_eq!(size(3 * 1024 * 1024), "3.0 MB");
        assert_eq!(size(30 * 1024 * 1024 + 512 * 1024), "30.5 MB");
    }
}
