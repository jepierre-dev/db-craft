use dbcraft_core::{build_diff_sql, ExecutionOutcome};
use egui::{CornerRadius, FontId, Margin, RichText, Stroke, TextEdit};

use crate::app::DbCraftApp;
use crate::runtime::UiCommand;
use crate::theme::{self, sql_highlight};

pub fn render_diff_modal(app: &mut DbCraftApp, ctx: &egui::Context) {
    let p = app.palette();
    let quote = app.active_identifier_quote();

    let Some(tab) = app.tabs.get(app.active_tab_idx) else {
        return;
    };
    if !tab.show_diff_modal {
        return;
    }

    let tab_id = tab.id;
    let is_running = tab.is_running;
    let diff_result = match (&tab.source_table, &tab.last_result) {
        (Some(table), Some(ExecutionOutcome::Rows(rs))) => {
            build_diff_sql(table, &rs.columns, &rs.rows, &tab.changes, quote)
        }
        _ => Ok(Vec::new()),
    };

    let mut open = true;
    let mut should_apply: Option<Vec<String>> = None;
    let mut should_discard = false;

    egui::Window::new("Vista previa de cambios SQL")
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_width(640.0)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .frame(
            egui::Frame::window(&ctx.style())
                .fill(p.bg_panel)
                .stroke(Stroke::new(1.0_f32, p.border))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(16)),
        )
        .show(ctx, |ui| match &diff_result {
            Err(err) => {
                theme::status_banner(ui, &err.to_string(), p.danger, p.danger_bg, p.danger_border);
            }
            Ok(stmts) if stmts.is_empty() => {
                ui.label(
                    RichText::new("No hay cambios pendientes para aplicar.").color(p.text_muted),
                );
            }
            Ok(stmts) => {
                ui.label(
                    RichText::new(format!(
                        "Revisa las {} sentencia(s) que se ejecutarán sobre la base de datos:",
                        stmts.len()
                    ))
                    .color(p.text_secondary),
                );
                ui.add_space(8.0);

                let full_sql = stmts.join("\n");
                let font_id = FontId::monospace(12.5);

                egui::Frame::new()
                    .fill(p.bg_input)
                    .stroke(Stroke::new(1.0_f32, p.border))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::same(10))
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("diff_sql_preview_scroll")
                            .max_height(260.0)
                            .show(ui, |ui| {
                                let mut layouter =
                                    |ui: &egui::Ui, string: &str, wrap_width: f32| {
                                        let job = sql_highlight::highlight_sql(
                                            string,
                                            font_id.clone(),
                                            &p,
                                            wrap_width,
                                        );
                                        ui.fonts(|f| f.layout_job(job))
                                    };
                                let mut preview = full_sql.as_str();
                                ui.add(
                                    TextEdit::multiline(&mut preview)
                                        .frame(false)
                                        .font(font_id.clone())
                                        .desired_width(ui.available_width())
                                        .layouter(&mut layouter),
                                );
                            });
                    });

                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if ui.add(theme::secondary_button(&p, "Copiar SQL")).clicked() {
                        ui.ctx().copy_text(full_sql.clone());
                    }
                    if ui
                        .add(theme::danger_button(&p, "Descartar", true))
                        .clicked()
                    {
                        should_discard = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled(!is_running, theme::primary_button(&p, "Aplicar cambios"))
                            .clicked()
                        {
                            should_apply = Some(stmts.clone());
                        }
                    });
                });
            }
        });

    if let Some(tab) = app.tabs.get_mut(app.active_tab_idx) {
        if !open {
            tab.show_diff_modal = false;
        }
        if should_discard {
            tab.changes.clear();
            tab.show_diff_modal = false;
        }
        if let Some(stmts) = should_apply {
            tab.is_running = true;
            tab.show_diff_modal = false;
            app.worker.send(UiCommand::ApplySqlBatch {
                tab_id,
                statements: stmts,
            });
        }
    }
}
