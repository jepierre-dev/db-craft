use chrono::Local;
use egui::text::TextWrapping;
use egui::{FontId, Key, Label, RichText, ScrollArea, TextEdit};

use super::activity::{detail, has_group, outcome_color, title, GROUP_NOW};
use super::wrapped;
use crate::app::DbCraftApp;
use crate::theme::{self, exact_text, sql_highlight};
use crate::views::count;

/// One call of an agent with its whole statement, to read it and copy it.
pub fn render_call_dialog(app: &mut DbCraftApp, ctx: &egui::Context) {
    let Some(entry) = &app.agents.detail else {
        return;
    };
    let p = app.palette();
    let mut close = false;
    let modal = egui::Modal::new(egui::Id::unique("agent_call_dialog"))
        .frame(theme::modal_frame(&p, app.theme_mode))
        .show(ctx, |ui| {
            ui.set_width(560.0);
            close = theme::dialog_title(ui, &p, &title(entry));
            let at = entry.started_at.with_timezone(&Local);
            let mut facts = vec![at.format("%d/%m/%Y %H:%M:%S").to_string()];
            facts.extend(entry.row_count.map(|rows| count(rows as usize, "fila")));
            facts.extend(entry.elapsed_ms.map(|ms| format!("{ms} ms")));
            ui.horizontal(|ui| {
                theme::status_dot(ui, outcome_color(entry.outcome, &p), true);
                ui.label(RichText::new(facts.join(" · ")).color(p.text_secondary));
            });
            let mut text = detail(&app.agents, entry, None, 12.5, &p);
            // However long the names are, the buttons stay in the window. The label has the rest.
            text.wrap = TextWrapping {
                max_width: ui.available_width(),
                max_rows: 4,
                ..TextWrapping::default()
            };
            let text = ui.fonts_mut(|f| f.layout_job(text));
            ui.add(Label::new(text));
            if has_group(&app.agents, entry) {
                wrapped(ui, GROUP_NOW, p.text_muted);
            }

            if let Some(sql) = &entry.sql {
                ui.add_space(8.0);
                ScrollArea::vertical()
                    .id_salt("agent_call_sql")
                    .max_height(320.0)
                    .show(ui, |ui| {
                        let mut layouter = |ui: &egui::Ui,
                                            text: &dyn egui::TextBuffer,
                                            wrap: f32| {
                            let font = FontId::monospace(12.5);
                            let job = sql_highlight::highlight_sql(text.as_str(), font, &p, wrap);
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
                ui.add_space(6.0);
                if entry.sql_is_cut() {
                    let text = "Es demasiado larga: solo se guardó el principio.";
                    wrapped(ui, text, p.warning);
                }
                let text = "Las contraseñas reconocidas aparecen como ***.";
                wrapped(ui, text, p.text_muted);
            }

            ui.add_space(12.0);
            theme::button_row(ui, |ui| {
                let button = ui.add(theme::secondary_button(&p, "Cerrar"));
                if ui.memory(|m| m.focused().is_none()) {
                    button.request_focus();
                }
                close |= button.clicked();
                if let Some(sql) = &entry.sql {
                    if ui.add(theme::secondary_button(&p, "Copiar SQL")).clicked() {
                        ui.ctx().copy_text(sql.clone());
                    }
                }
            });
        });
    if close || theme::dismissed(&modal) || ctx.input(|i| i.key_pressed(Key::Escape)) {
        app.agents.detail = None;
    }
}
