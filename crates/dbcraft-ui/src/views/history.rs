use egui::{CornerRadius, Margin, RichText, Stroke, TextEdit};

use crate::app::DbCraftApp;
use crate::theme;

pub fn render_history_panel(app: &mut DbCraftApp, ui: &mut egui::Ui) {
    let p = app.palette();
    let mut filter_changed = false;
    let mut clear_clicked = false;

    ui.horizontal(|ui| {
        let resp = ui.add(
            TextEdit::singleline(&mut app.history_filter)
                .hint_text("Buscar en historial SQL...")
                .desired_width(280.0),
        );
        if resp.changed() {
            filter_changed = true;
        }
        if ui
            .add(theme::secondary_button(&p, "Limpiar historial"))
            .clicked()
        {
            clear_clicked = true;
        }
    });

    if filter_changed {
        app.reload_history();
    }
    if clear_clicked {
        if let Some(store) = &app.store {
            let _ = store.clear_history();
        }
        app.history.clear();
    }

    ui.add_space(6.0);
    let mut load_sql: Option<String> = None;

    egui::ScrollArea::vertical()
        .id_salt("history_scroll")
        .show(ui, |ui| {
            if app.history.is_empty() {
                ui.add_space(8.0);
                ui.label(RichText::new("Sin consultas en el historial.").color(p.text_muted));
                return;
            }
            for entry in &app.history {
                egui::Frame::new()
                    .fill(p.bg_panel)
                    .stroke(Stroke::new(1.0_f32, p.border_subtle))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            if entry.success {
                                theme::compact_tag(ui, "OK", p.success, p.success_bg);
                            } else {
                                theme::compact_tag(ui, "ERR", p.danger, p.danger_bg);
                            }
                            ui.label(
                                RichText::new(format!(
                                    "{} · {} · {} ms",
                                    entry.connection_name,
                                    entry.executed_at.format("%H:%M:%S"),
                                    entry.elapsed_ms
                                ))
                                .color(p.text_secondary)
                                .size(12.5),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.add(theme::secondary_button(&p, "Cargar")).clicked() {
                                        load_sql = Some(entry.sql.clone());
                                    }
                                },
                            );
                        });
                        ui.add_space(5.0);
                        let preview = entry.sql.replace('\n', " ");
                        ui.label(
                            RichText::new(preview)
                                .color(p.text_primary)
                                .monospace()
                                .size(13.0),
                        );
                    });
                ui.add_space(4.0);
            }
        });

    if let Some(sql) = load_sql {
        if let Some(tab) = app.tabs.get_mut(app.active_tab_idx) {
            tab.sql = sql;
        }
    }
}
