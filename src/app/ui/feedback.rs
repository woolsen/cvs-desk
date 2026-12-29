//! The message bar above the status bar: one action result at a time.

use egui::Color32;
use egui_remixicon::icons;

use crate::app::feedback::{NoticeAction, NoticeTone};
use crate::app::i18n::tr;
use crate::app::ui::fonts;
use crate::app::{App, OutputKind};

impl App {
    pub(super) fn ui_operation_notice(&mut self, ui: &mut egui::Ui) {
        let lang = self.lang;
        let Some(notice) = self.notice.as_ref() else {
            return;
        };
        let tone = notice.tone;
        let action = notice.action;
        let text = notice.text(lang);
        let (background, foreground) = tone_colors(tone);
        let mut dismiss = false;
        let mut open_console = false;

        egui::Panel::bottom("operation-notice")
            .frame(
                egui::Frame::new()
                    .fill(background)
                    .inner_margin(egui::Margin::symmetric(10, 5)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if tone == NoticeTone::Busy {
                        ui.spinner();
                    } else {
                        ui.label(
                            egui::RichText::new(tone_icon(tone))
                                .font(fonts::icon_font(15.0))
                                .color(foreground),
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let close = ui
                            .add(
                                egui::Button::new(
                                    egui::RichText::new(icons::CLOSE_LINE)
                                        .font(fonts::icon_font(13.0))
                                        .color(foreground),
                                )
                                .frame(false)
                                .min_size(egui::vec2(22.0, 20.0)),
                            )
                            .on_hover_text(tr(lang, "Dismiss", "关闭提示"));
                        if close.clicked() {
                            dismiss = true;
                        }
                        if action == Some(NoticeAction::OpenConsole)
                            && ui.button(tr(lang, "View console", "查看控制台")).clicked()
                        {
                            open_console = true;
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add(
                                egui::Label::new(egui::RichText::new(text).color(foreground))
                                    .wrap(),
                            );
                        });
                    });
                });
            });

        if dismiss {
            self.dismiss_notice();
        }
        if open_console {
            self.output = OutputKind::Console;
        }
    }
}

fn tone_colors(tone: NoticeTone) -> (Color32, Color32) {
    match tone {
        NoticeTone::Success => (
            Color32::from_rgb(235, 247, 239),
            Color32::from_rgb(24, 105, 60),
        ),
        NoticeTone::Info | NoticeTone::Busy => (
            Color32::from_rgb(237, 243, 251),
            Color32::from_rgb(38, 88, 148),
        ),
        NoticeTone::Warning => (
            Color32::from_rgb(255, 246, 230),
            Color32::from_rgb(145, 84, 0),
        ),
        NoticeTone::Error => (
            Color32::from_rgb(253, 237, 235),
            Color32::from_rgb(165, 35, 35),
        ),
    }
}

fn tone_icon(tone: NoticeTone) -> &'static str {
    match tone {
        NoticeTone::Success => icons::CHECK_LINE,
        NoticeTone::Info | NoticeTone::Busy => icons::INFORMATION_LINE,
        NoticeTone::Warning => icons::ALERT_LINE,
        NoticeTone::Error => icons::ERROR_WARNING_LINE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::i18n::Notice;
    use crate::app::tests::app_with_rows;
    use crate::app::ui::{fonts, test_run};
    use crate::app::OutputKind;
    use egui_remixicon::icons;

    fn input(events: Vec<egui::Event>) -> egui::RawInput {
        let mut input = egui::RawInput::default();
        input.screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1020.0, 680.0),
        ));
        input.events = events;
        input
    }

    fn run(ctx: &egui::Context, app: &mut App, events: Vec<egui::Event>) -> egui::FullOutput {
        test_run(ctx, input(events), |ui| {
            app.ui_status_bar(ui);
            app.ui_operation_notice(ui);
            app.ui_output(ui);
            egui::CentralPanel::default().show(ui, |_| {});
        })
    }

    fn collect_text_shapes(shape: &egui::Shape, out: &mut Vec<(String, egui::Pos2)>) {
        match shape {
            egui::Shape::Text(text) => out.push((text.galley.text().to_owned(), text.pos)),
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect_text_shapes(shape, out);
                }
            }
            _ => {}
        }
    }

    fn output_texts(output: &egui::FullOutput) -> Vec<(String, egui::Pos2)> {
        let mut found = Vec::new();
        for clipped in &output.shapes {
            collect_text_shapes(&clipped.shape, &mut found);
        }
        found
    }

    fn text_pos(output: &egui::FullOutput, needle: &str) -> Option<egui::Pos2> {
        output_texts(output)
            .into_iter()
            .rev()
            .find(|(text, _)| text == needle)
            .map(|(_, pos)| pos)
    }

    fn primary(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        }
    }

    fn click(ctx: &egui::Context, app: &mut App, at: egui::Pos2) -> egui::FullOutput {
        run(ctx, app, vec![egui::Event::PointerMoved(at)]);
        run(
            ctx,
            app,
            vec![egui::Event::PointerMoved(at), primary(at, true)],
        );
        run(
            ctx,
            app,
            vec![egui::Event::PointerMoved(at), primary(at, false)],
        )
    }

    #[test]
    fn the_notice_is_drawn_above_the_status_bar() {
        let ctx = egui::Context::default();
        fonts::install(&ctx);
        let mut app = app_with_rows(Vec::new());
        app.notify_info(Notice::tr("Diagnostics copied", "诊断信息已复制"));

        let _ = run(&ctx, &mut app, Vec::new());
        let frame = run(&ctx, &mut app, Vec::new());

        let notice = text_pos(&frame, "Diagnostics copied").expect("the notice text is painted");
        let status =
            text_pos(&frame, "Not a CVS working copy").expect("the status bar is still painted");
        assert!(
            notice.y < status.y,
            "the notice bar must sit above the status bar: notice={}, status={}",
            notice.y,
            status.y
        );
    }

    #[test]
    fn the_close_button_dismisses_the_notice() {
        let ctx = egui::Context::default();
        fonts::install(&ctx);
        let mut app = app_with_rows(Vec::new());
        app.notify_warning(Notice::tr("Select a file", "请选择文件"));

        let _ = run(&ctx, &mut app, Vec::new());
        let frame = run(&ctx, &mut app, Vec::new());
        let close = text_pos(&frame, icons::CLOSE_LINE).expect("the close button is painted");
        let _ = click(&ctx, &mut app, close + egui::vec2(4.0, 4.0));

        assert!(app.notice.is_none(), "clicking close dismisses the notice");
    }

    #[test]
    fn the_console_button_switches_the_output_pane() {
        let ctx = egui::Context::default();
        fonts::install(&ctx);
        let mut app = app_with_rows(Vec::new());
        app.output = OutputKind::Status;
        app.notify_error_console(Notice::tr("Could not fetch the file", "无法获取该文件"));

        let _ = run(&ctx, &mut app, Vec::new());
        let frame = run(&ctx, &mut app, Vec::new());
        let button = text_pos(&frame, "View console").expect("the console button is painted");
        let _ = click(&ctx, &mut app, button + egui::vec2(5.0, 5.0));

        assert!(app.output == OutputKind::Console);
    }
}
