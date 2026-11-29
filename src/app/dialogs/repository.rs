//! The connection fields a checkout, import or login runs against: method, host, user,
//! password and repository path, with the raw CVSROOT kept under Advanced.

use cvsdesk::entries::ConnKind;

use super::connection::ConnectionForm;
use crate::app::ui::typography::small_monospace;
use crate::app::ui::wrap;

/// Draw the connection form. `password` is drawn only when the method takes one and the
/// window has a field to keep it in; Import passes `None`.
pub(super) fn show(
    ui: &mut egui::Ui,
    form: &mut ConnectionForm,
    mut password: Option<&mut String>,
) {
    egui::Grid::new("cvsdesk-connection-fields")
        .num_columns(2)
        .spacing([10.0, 6.0])
        .show(ui, |ui| {
            ui.label("Authentication:");
            ui.add_enabled_ui(!form.raw_mode, |ui| {
                egui::ComboBox::from_id_salt("cvsdesk-connection-kind")
                    .selected_text(form.kind.label())
                    .show_ui(ui, |ui| {
                        for kind in ConnKind::SUPPORTED {
                            ui.selectable_value(&mut form.kind, kind, kind.label());
                        }
                    });
            });
            ui.end_row();

            let host_width = if form.kind == ConnKind::Ext {
                260.0
            } else {
                200.0
            };
            ui.label("Host:");
            ui.horizontal(|ui| {
                ui.add_enabled(
                    !form.raw_mode,
                    egui::TextEdit::singleline(&mut form.host).desired_width(host_width),
                );
                if form.kind != ConnKind::Ext {
                    ui.label("Port:");
                    ui.add_enabled(
                        !form.raw_mode,
                        egui::TextEdit::singleline(&mut form.port)
                            .hint_text("2401")
                            .desired_width(70.0),
                    );
                }
            });
            ui.end_row();

            ui.label("User name:");
            ui.add_enabled(
                !form.raw_mode,
                egui::TextEdit::singleline(&mut form.user).desired_width(260.0),
            );
            ui.end_row();

            if form.uses_password() {
                if let Some(field) = password.as_mut() {
                    ui.label("Password:");
                    ui.add(
                        egui::TextEdit::singleline(*field)
                            .password(true)
                            .desired_width(260.0),
                    );
                    ui.end_row();
                }
            }

            ui.label("Repository path:");
            ui.add_enabled(
                !form.raw_mode,
                egui::TextEdit::singleline(&mut form.path).desired_width(360.0),
            );
            ui.end_row();
        });

    advanced(ui, form, password);
}

/// The raw CVSROOT stays out of the way until it is needed. Editing it makes it the source
/// of truth; leaving the mode reads it back into the fields.
fn advanced(ui: &mut egui::Ui, form: &mut ConnectionForm, mut password: Option<&mut String>) {
    egui::CollapsingHeader::new("Advanced (CVSROOT)")
        .default_open(form.raw_mode)
        .show(ui, |ui| {
            let mut edit_raw = form.raw_mode;
            if ui
                .checkbox(&mut edit_raw, "Edit CVSROOT directly")
                .changed()
            {
                if edit_raw {
                    form.use_raw();
                } else {
                    let embedded = form.use_fields();
                    if let (Some(field), Some(embedded)) = (password.as_mut(), embedded) {
                        **field = embedded;
                    }
                }
            }
            if form.raw_mode {
                ui.add(
                    egui::TextEdit::singleline(&mut form.raw)
                        .font(egui::TextStyle::Monospace)
                        .desired_width(f32::INFINITY)
                        .hint_text(":pserver:user@host:/path"),
                );
            } else {
                let root = form.root();
                if root.is_empty() {
                    ui.label(
                        egui::RichText::new("The fields above build the CVSROOT.")
                            .small()
                            .weak(),
                    );
                } else {
                    wrap::label_in(ui, &root, small_monospace(), false);
                }
            }
        });
}
