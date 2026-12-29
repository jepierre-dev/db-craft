use dbcraft_core::substitute_parameters;
use egui::{vec2, FontId, Key, Modifiers, RichText, TextEdit};

use crate::app::DbCraftApp;
use crate::state::{ParameterEntry, ParameterKind};
use crate::theme::{self, exact_text, sql_highlight, Palette};

/// Asks for the values of the `:name` parameters and shows the SQL that will run.
pub fn render_parameter_dialog(app: &mut DbCraftApp, ctx: &egui::Context) {
    let p = app.palette();
    let mode = app.theme_mode;
    let engine = app.active_engine();
    let Some(prompt) = &mut app.parameter_prompt else {
        return;
    };
    let focus = std::mem::take(&mut prompt.focus);
    // On a button, such as "Cancelar", Enter presses that button.
    let focused = ctx.memory(|m| m.focused());
    let in_field = focused.is_none_or(|id| TextEdit::load_state(ctx, id).is_some());
    let enter = in_field && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
    let (mut run, mut cancel) = (enter, false);

    let modal = egui::Modal::new(egui::Id::unique("parameter_dialog"))
        .frame(theme::modal_frame(&p, mode))
        .show(ctx, |ui| {
            ui.set_width(520.0);
            cancel = theme::dialog_title(ui, &p, "Parámetros de la consulta");
            ui.add_space(6.0);
            egui::ScrollArea::vertical()
                .id_salt("parameter_fields_scroll")
                .max_height(260.0)
                .show(ui, |ui| {
                    egui::Grid::new("parameter_fields")
                        .num_columns(3)
                        .spacing([10.0, 8.0])
                        .show(ui, |ui| {
                            for (i, (name, entry)) in prompt.fields.iter_mut().enumerate() {
                                field(ui, &p, name, entry, focus && i == 0);
                                ui.end_row();
                            }
                        });
                });

            let values = prompt.values();
            if let Some(values) = &values {
                ui.add_space(10.0);
                ui.label(RichText::new("Se ejecutará:").color(p.text_secondary));
                let sql = prompt
                    .statements
                    .iter()
                    .map(|sql| format!("{};", substitute_parameters(sql, values, engine)))
                    .collect::<Vec<_>>()
                    .join("\n\n");
                preview(ui, &p, &sql);
            }

            ui.add_space(14.0);
            theme::button_row(ui, |ui| {
                let button = theme::primary_button(&p, "Ejecutar");
                run |= theme::clicked_once(&ui.add_enabled(values.is_some(), button));
                cancel |= ui.add(theme::secondary_button(&p, "Cancelar")).clicked();
            });
        });

    if cancel || theme::dismissed(&modal) {
        app.parameter_prompt = None;
        app.focus_active_editor();
    } else if run {
        // Does nothing while some number is not valid.
        app.accept_parameters();
    }
}

fn field(ui: &mut egui::Ui, p: &Palette, name: &str, entry: &mut ParameterEntry, focus: bool) {
    let label = ui.label(
        RichText::new(format!(":{name}"))
            .color(p.text_primary)
            .monospace(),
    );
    let null = entry.kind == ParameterKind::Null;
    let hint = if null { "NULL" } else { "" };
    ui.vertical(|ui| {
        let response = ui
            .add_enabled(
                !null,
                TextEdit::singleline(&mut entry.text)
                    .layouter(&mut exact_text::line())
                    .hint_text(theme::placeholder(hint, p))
                    // A grid cell offers no width on its first frame, so the field sets its own.
                    .margin(theme::FIELD_MARGIN)
                    .min_size(vec2(230.0, 0.0)),
            )
            .labelled_by(label.id);
        if focus {
            response.request_focus();
        }
        if entry.kind == ParameterKind::Number && entry.value().is_none() && !entry.text.is_empty()
        {
            let text = "Escribe un número, por ejemplo -4.50";
            ui.label(RichText::new(text).color(p.danger).small());
        }
    });
    ui.horizontal(|ui| {
        for (kind, text) in [
            (ParameterKind::Text, "Texto"),
            (ParameterKind::Number, "Número"),
            (ParameterKind::Null, "NULL"),
        ] {
            ui.selectable_value(&mut entry.kind, kind, text);
        }
    });
}

fn preview(ui: &mut egui::Ui, p: &Palette, sql: &str) {
    egui::ScrollArea::vertical()
        .id_salt("parameter_sql_scroll")
        .max_height(160.0)
        .show(ui, |ui| {
            let font = FontId::monospace(12.5);
            let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, wrap: f32| {
                let job = sql_highlight::highlight_sql(text.as_str(), font.clone(), p, wrap);
                exact_text::layout(ui, job)
            };
            let mut text = sql;
            ui.add(
                TextEdit::multiline(&mut text)
                    .margin(theme::TEXT_MARGIN)
                    .desired_width(ui.available_width())
                    .desired_rows(1)
                    .layouter(&mut layouter),
            );
        });
}
