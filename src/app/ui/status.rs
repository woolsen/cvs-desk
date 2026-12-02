//! The status bar: the counts and the working copy's root.

use egui_remixicon::icons;

use crate::app::dialogs::credentials;
use crate::app::{App, RemoteState};

use super::{fonts, state_color};

/// The status bar's root label shows the CVSROOT; its tooltip also names the repository
/// folder inside it, which no other part of the window shows.
fn root_hover(root: &str, repository: &str) -> String {
    if repository.trim().is_empty() {
        format!("CVSROOT: {root}")
    } else {
        format!("CVSROOT: {root}\nRepository: {repository}")
    }
}

impl App {
    pub(super) fn ui_status_bar(&mut self, ui: &mut egui::Ui) {
        // The status bar is drawn before the central panel, so it must make the view
        // order current itself; otherwise the first frame after a read shows the old
        // count.
        self.ensure_order();
        self.refresh_credentials();
        let mut stop_remote = false;
        let mut open_credentials = false;
        egui::Panel::bottom("status").show(ui, |ui| {
            ui.horizontal(|ui| {
                if self.loading.is_some() {
                    ui.label(egui::RichText::new("Reading folder…").weak());
                } else {
                    ui.label(
                        egui::RichText::new(format!(
                            "Showing {} of {}",
                            self.order.len(),
                            self.rows.len()
                        ))
                        .weak(),
                    );
                    ui.separator();
                    ui.label(
                        egui::RichText::new(self.remote_status_label()).weak(),
                    )
                    .on_hover_text(
                        "Repository names are read with rlog -R -l and kept for reuse; a folder whose child names are not known yet is walked once with rlog -R, and Refresh server list walks it again.",
                    );
                    if self.remote_state == RemoteState::Loading
                        && ui
                            .small_button("Stop")
                            .on_hover_text("Stop reading the server folder list")
                            .clicked()
                    {
                        stop_remote = true;
                    }
                    ui.separator();
                    let counts = &self.counts;
                    if counts.is_empty() {
                        ui.label(egui::RichText::new("No local changes").weak());
                    } else {
                        for (s, n) in counts {
                            ui.label(
                                egui::RichText::new(format!("{}: {}", s.label(), n))
                                    .color(state_color(*s)),
                            );
                        }
                    }
                }
                let hidden = self.filters.filtering();
                if !hidden.is_empty() {
                    ui.separator();
                    ui.label(
                        egui::RichText::new(format!("hidden: {}", hidden.join(", "))).weak(),
                    )
                    .on_hover_text("Hidden by the current view, the Show menu or the scope bar.");
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if !self.root.is_empty() {
                        let hover = root_hover(&self.root, &self.repository);
                        ui.add(egui::Label::new(egui::RichText::new(&self.root).weak()).truncate())
                            .on_hover_text(hover);
                        if self.root_is_pserver() {
                            let key = ui
                                .add(
                                    egui::Button::new(
                                        egui::RichText::new(icons::KEY_LINE)
                                            .font(fonts::icon_font(15.0)),
                                    )
                                    .frame(false)
                                    .min_size(egui::vec2(22.0, 20.0)),
                                )
                                .on_hover_text("Credentials for this working copy");
                            if !self.credentials_saved {
                                ui.painter().circle_filled(
                                    key.rect.right_top() + egui::vec2(-5.0, 5.0),
                                    2.5,
                                    egui::Color32::from_rgb(196, 122, 10),
                                );
                            }
                            if key.clicked() {
                                open_credentials = true;
                            }
                        }
                    } else if self.loading.is_none() {
                        ui.label(egui::RichText::new("Not a CVS working copy").weak());
                    }
                });
            });
        });
        if stop_remote {
            self.stop_remote_listing();
        }
        if open_credentials {
            credentials::open_current(self);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::root_hover;

    #[test]
    fn the_root_tooltip_names_the_repository_when_there_is_one() {
        assert_eq!(
            root_hover(":pserver:ann@host:/repo", ""),
            "CVSROOT: :pserver:ann@host:/repo"
        );
        assert_eq!(
            root_hover(":pserver:ann@host:/repo", "sampleproj/scripts"),
            "CVSROOT: :pserver:ann@host:/repo\nRepository: sampleproj/scripts"
        );
    }
}
