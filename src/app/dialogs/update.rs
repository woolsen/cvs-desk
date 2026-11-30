//! Software Update: the window that checks, downloads and installs a release.

use crate::app::update::{Job, State, CURRENT};

use super::DialogAction;

const ERROR: egui::Color32 = egui::Color32::from_rgb(180, 60, 60);

pub(super) fn show(ctx: &egui::Context, job: &Job) -> Option<DialogAction> {
    let mut open = true;
    let mut action = None;
    // Replacing the two programs must finish: while it runs the window cannot be closed.
    let closable = !matches!(job.state, State::Installing);
    let mut window = egui::Window::new("Software Update")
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
                    ui.label("Checking github.com for a newer release…");
                });
            }
            State::Current => {
                ui.label(format!("CVS Desk {CURRENT} is the latest version."));
            }
            State::Available { release } => {
                ui.label(format!(
                    "Version {} is available. You have {CURRENT}.",
                    release.version
                ));
                if job.portable() {
                    ui.label(
                        "The release package is downloaded from GitHub, checked against its \
                         SHA-256, and the two programs in this folder are replaced. Restart to \
                         use the new version.",
                    );
                } else {
                    ui.label(
                        "The installer is downloaded from GitHub and checked against its \
                         SHA-256. CVS Desk closes while it runs, and Windows may ask for \
                         administrator permission.",
                    );
                }
            }
            State::Downloading {
                release,
                done,
                total,
            } => {
                ui.label(format!("Downloading {}…", release.version));
                match total {
                    Some(total) if *total > 0 => {
                        ui.add(
                            egui::ProgressBar::new(*done as f32 / *total as f32).show_percentage(),
                        );
                        ui.label(format!("{} of {}", size(*done), size(*total)));
                    }
                    _ => {
                        ui.add(egui::ProgressBar::new(0.0).animate(true));
                        ui.label(format!("{} downloaded", size(*done)));
                    }
                }
            }
            State::Installing => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Installing…");
                });
            }
            State::Installed { version } => {
                ui.label(format!("Updated to {version}."));
                if job.portable() {
                    ui.label("Restart to use the new version.");
                } else {
                    ui.label("The installer is ready. CVS Desk closes while it runs.");
                }
            }
            State::Failed { reason } => {
                ui.colored_label(ERROR, reason);
            }
        }
        ui.separator();
        ui.horizontal(|ui| {
            match &job.state {
                State::Available { .. } => {
                    if ui.button("Download and Install").clicked() {
                        action = Some(DialogAction::UpdateDownload);
                    }
                    if ui.button("Close").clicked() {
                        action = Some(DialogAction::Close);
                    }
                }
                State::Downloading { .. } => {
                    if ui.button("Cancel").clicked() {
                        action = Some(DialogAction::UpdateCancel);
                    }
                }
                State::Installed { .. } => {
                    let label = if job.portable() {
                        "Restart Now"
                    } else {
                        "Install and Close"
                    };
                    if ui.button(label).clicked() {
                        action = Some(DialogAction::UpdateRestart);
                    }
                    if ui.button("Later").clicked() {
                        action = Some(DialogAction::Close);
                    }
                }
                State::Failed { .. } => {
                    if ui.button("Try Again").clicked() {
                        action = Some(DialogAction::UpdateRetry);
                    }
                    if ui.button("Close").clicked() {
                        action = Some(DialogAction::Close);
                    }
                }
                State::Checking => {
                    if ui.button("Close").clicked() {
                        action = Some(DialogAction::Close);
                    }
                }
                State::Current => {
                    if ui.button("Close").clicked() {
                        action = Some(DialogAction::Close);
                    }
                }
                State::Installing => {}
            }
            ui.hyperlink_to("Release Page", &job.page);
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
