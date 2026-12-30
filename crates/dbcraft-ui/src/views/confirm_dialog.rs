use egui::text::LayoutJob;
use egui::{FontId, Key, RichText, TextEdit};

use crate::app::DbCraftApp;
use crate::state::ScriptCopy;
use crate::theme::{self, exact_text, sql_highlight};
use crate::views::question;

/// Asks before something that cannot be undone. Escape always means "no".
pub fn render_confirm_dialog(app: &mut DbCraftApp, ctx: &egui::Context) {
    let Some(confirmation) = &app.confirmation else {
        return;
    };
    let p = app.palette();
    let (mut accepted, mut cancelled) = (false, false);
    let mut save_script = false;
    let offers_script = app.offers_script(&confirmation.action);
    let script = app.diagram.as_ref().map(|d| d.script.clone());
    let script = script.filter(|_| offers_script).unwrap_or_default();
    let is_saving = script == ScriptCopy::Saving;

    // Each question is another dialog, or it would inherit the keyboard of the one it replaces.
    let content = (
        &confirmation.title,
        &confirmation.reasons,
        &confirmation.sql,
    );
    let id = egui::Id::unique("confirm_dialog").with((app.answered, content));
    let modal = egui::Id::unique("confirm_dialog");
    let moment = question::watch(ctx, modal, id);
    let modal = egui::Modal::new(modal)
        .frame(theme::modal_frame(&p, app.theme_mode))
        .show(ctx, |ui| {
            ui.push_id(id, |ui| {
                ui.set_width(460.0);
                ui.label(
                    RichText::new(&confirmation.title)
                        .color(p.text_primary)
                        .size(15.0)
                        .strong(),
                );
                ui.add_space(8.0);
                for reason in &confirmation.reasons {
                    ui.label(RichText::new(reason).color(p.text_secondary));
                }

                if let Some(sql) = &confirmation.sql {
                    ui.add_space(8.0);
                    egui::ScrollArea::vertical()
                        .id_salt("confirm_sql_scroll")
                        .max_height(180.0)
                        .show(ui, |ui| {
                            let font = FontId::monospace(12.5);
                            let is_sql = confirmation.action.shows_sql();
                            let mut layouter =
                                |ui: &egui::Ui, text: &dyn egui::TextBuffer, wrap: f32| {
                                    let (font, text_color) = (font.clone(), p.text_primary);
                                    let job = if is_sql {
                                        sql_highlight::highlight_sql(text.as_str(), font, &p, wrap)
                                    } else {
                                        LayoutJob::simple(
                                            text.as_str().to_owned(),
                                            font,
                                            text_color,
                                            wrap,
                                        )
                                    };
                                    exact_text::layout(ui, job)
                                };
                            ui.add(
                                TextEdit::multiline(&mut sql.as_str())
                                    .margin(theme::TEXT_MARGIN)
                                    .desired_width(ui.available_width())
                                    .desired_rows(1)
                                    .layouter(&mut layouter),
                            );
                        });
                }

                if let ScriptCopy::Failed(error) = &script {
                    ui.label(RichText::new(error).color(p.danger));
                }
                ui.add_space(16.0);
                theme::button_row(ui, |ui| {
                    let accept = if confirmation.action.is_harmless() {
                        theme::primary_button(&p, confirmation.accept_label)
                    } else {
                        theme::danger_button(&p, confirmation.accept_label, !is_saving)
                    };
                    accepted = moment.accepts_with_enter(&ui.add_enabled(!is_saving, accept));
                    if offers_script {
                        let label = if is_saving {
                            "Guardando..."
                        } else {
                            "Guardar script"
                        };
                        let save = theme::secondary_button(&p, label);
                        let tip = "Guarda los cambios del diagrama como SQL y después continúa";
                        let save = ui.add_enabled(!is_saving, save).on_hover_text(tip);
                        save_script = moment.accepts_with_enter(&save);
                    }
                    let cancel = ui.add(theme::secondary_button(
                        &p,
                        confirmation.action.cancel_label(),
                    ));
                    moment.start_at(&cancel);
                    cancelled = theme::clicked_once(&cancel);
                });
            });
        });

    if cancelled || theme::dismissed(&modal) || ctx.input(|i| i.key_pressed(Key::Escape)) {
        app.cancel_confirmation();
    } else if save_script {
        crate::views::diagram::save_design_script(app);
    } else if accepted || script == ScriptCopy::Saved {
        app.forget_script();
        if let Some(confirmation) = app.take_confirmation() {
            app.run_confirmed(confirmation.action, ctx);
        }
    }
}
