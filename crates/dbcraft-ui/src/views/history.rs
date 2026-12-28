use chrono::{DateTime, Local, Utc};
use egui::{CornerRadius, FontId, Pos2, RichText, Sense, TextEdit, Vec2};

use crate::app::DbCraftApp;
use crate::theme::{self, exact_text};

const ROW_HEIGHT: f32 = 44.0;

pub fn render_history_panel(app: &mut DbCraftApp, ui: &mut egui::Ui) {
    let p = app.palette();
    ui.horizontal(|ui| {
        let mut exact = exact_text::line();
        let search = TextEdit::singleline(&mut app.history_filter)
            .layouter(&mut exact)
            .hint_text(theme::placeholder("Buscar en el historial...", &p))
            .margin(theme::FIELD_MARGIN)
            .desired_width(288.0);
        if ui.add(search).changed() {
            app.reload_history();
        }
        let can_clear = !app.history.is_empty();
        if ui
            .add_enabled(can_clear, theme::secondary_button(&p, "Borrar historial"))
            .clicked()
        {
            app.request_clear_history();
        }
    });
    ui.add_space(6.0);

    if app.history.is_empty() {
        let text = if app.history_filter.trim().is_empty() {
            "Aquí quedarán las consultas que ejecutes, para volver a abrirlas."
        } else {
            "Ninguna consulta coincide con la búsqueda."
        };
        ui.label(RichText::new(text).color(p.text_muted));
        return;
    }

    let mut open_sql = None;
    let now = Local::now();
    egui::ScrollArea::vertical()
        .id_salt("history_scroll")
        .auto_shrink([false, false])
        .show_rows(ui, ROW_HEIGHT, app.history.len(), |ui, range| {
            for entry in &app.history[range] {
                let size = Vec2::new(ui.available_width(), ROW_HEIGHT);
                let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
                if resp.hovered() || resp.context_menu_opened() {
                    ui.painter()
                        .rect_filled(rect, CornerRadius::same(4), p.bg_hover);
                }
                let (status, color) = if entry.success {
                    ("Correcta", p.success)
                } else {
                    ("Error", p.danger)
                };
                let center = Pos2::new(rect.left() + 12.0, rect.top() + 13.0);
                ui.painter().circle_filled(center, 3.4, color);

                let width = rect.width() - 32.0;
                let summary = format!(
                    "{status} · {} · {} · {} ms",
                    entry.connection_name,
                    local_time(entry.executed_at, now),
                    entry.elapsed_ms
                );
                let font = FontId::proportional(11.5);
                let galley = theme::elided(ui, &summary, font, p.text_secondary, width);
                let pos = Pos2::new(rect.left() + 24.0, rect.top() + 5.0);
                ui.painter().galley(pos, galley, p.text_secondary);

                let sql = entry.sql.split_whitespace().collect::<Vec<_>>().join(" ");
                let font = FontId::monospace(12.5);
                let galley = theme::elided(ui, &sql, font, p.text_primary, width);
                let pos = Pos2::new(rect.left() + 24.0, rect.top() + 22.0);
                ui.painter().galley(pos, galley, p.text_primary);

                theme::as_button(ui, &p, &resp, true, &sql);
                if resp.clicked() {
                    open_sql = Some(entry.sql.clone());
                }
                resp.context_menu(|ui| {
                    if ui.button("Abrir en una consola").clicked() {
                        open_sql = Some(entry.sql.clone());
                        ui.close();
                    }
                    if ui.button("Copiar SQL").clicked() {
                        ui.ctx().copy_text(entry.sql.clone());
                        ui.close();
                    }
                });
                resp.on_hover_ui(|ui| {
                    ui.set_max_width(520.0);
                    let preview: String = entry.sql.chars().take(600).collect();
                    ui.label(RichText::new(preview).monospace().size(12.0));
                    if let Some(error) = &entry.error_message {
                        ui.label(RichText::new(error).color(p.danger).size(12.0));
                    }
                    ui.label(RichText::new("Clic para abrir en una consola").color(p.text_muted));
                });
            }
        });

    if let Some(sql) = open_sql {
        app.open_sql(None, &sql);
    }
}

/// Time in the user's zone, with the date when it was not today.
pub(super) fn local_time(at: DateTime<Utc>, now: DateTime<Local>) -> String {
    let at = at.with_timezone(&Local);
    let format = if at.date_naive() == now.date_naive() {
        "%H:%M:%S"
    } else {
        "%d/%m/%Y %H:%M"
    };
    at.format(format).to_string()
}
