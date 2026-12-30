use dbcraft_core::{build_diff_sql, ExecutionOutcome};
use egui::{FontId, Key, RichText, TextEdit};

use crate::app::DbCraftApp;
use crate::theme::{self, exact_text, sql_highlight};
use crate::views::question;

/// Shows the exact SQL of the draft before writing anything to the database.
pub fn render_diff_modal(app: &mut DbCraftApp, ctx: &egui::Context) {
    let p = app.palette();
    let quote = app.active_identifier_quote();
    let engine = app.active_engine();
    let target = app
        .active_connection
        .as_ref()
        .map(|c| c.config.name.clone())
        .unwrap_or_default();

    let Some(tab) = app.tabs.get(app.active_tab_idx) else {
        return;
    };
    if !tab.show_diff_modal {
        return;
    }
    let tab_id = tab.id;
    let is_running = tab.is_running();
    let statements = match (&tab.source_table, &tab.last_result) {
        (Some(table), Some(ExecutionOutcome::Rows(rs))) => {
            let original = |row| tab.changes.original(row).cloned();
            build_diff_sql(table, &rs.columns, original, &tab.changes, quote, engine)
        }
        _ => Ok(Vec::new()),
    };
    let has_key = matches!(
        &tab.last_result,
        Some(ExecutionOutcome::Rows(rs)) if rs.columns.iter().any(|c| c.is_primary_key)
    );

    let (mut close, mut apply, mut discard) = (false, false, false);
    let modal = egui::Id::unique("diff_modal");
    let moment = question::watch(ctx, modal, modal.with(tab_id));
    moment.start_at_nobody(ctx);
    let modal = egui::Modal::new(modal)
        .frame(theme::modal_frame(&p, app.theme_mode))
        .show(ctx, |ui| {
            ui.set_width(640.0);
            close = theme::dialog_title(ui, &p, "Revisar cambios");
            ui.add_space(6.0);
            let statements = match &statements {
                Ok(statements) if !statements.is_empty() => statements,
                Ok(_) => {
                    ui.label(RichText::new("No hay cambios por aplicar.").color(p.text_muted));
                    return;
                }
                Err(err) => {
                    let text = err.to_string();
                    theme::status_banner(ui, &text, p.danger, p.danger_bg, p.danger_border);
                    return;
                }
            };

            let count = statements.len();
            let text = format!(
                "En «{target}» se aplicarán todos estos cambios o ninguno ({}).",
                crate::views::count(count, "sentencia")
            );
            ui.label(RichText::new(text).color(p.text_secondary));
            if !has_key {
                ui.add_space(6.0);
                let text =
                    "La tabla no tiene clave primaria. Si hay filas idénticas, el cambio se \
                            cancelará en lugar de modificarlas todas.";
                theme::status_banner(ui, text, p.warning, p.warning_bg, p.warning);
            }
            ui.add_space(8.0);

            let sql = statements.join("\n");
            let font = FontId::monospace(12.5);
            egui::ScrollArea::vertical()
                .id_salt("diff_sql_scroll")
                .max_height((ctx.content_rect().height() - 260.0).clamp(120.0, 320.0))
                .show(ui, |ui| {
                    let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, wrap: f32| {
                        let job =
                            sql_highlight::highlight_sql(text.as_str(), font.clone(), &p, wrap);
                        exact_text::layout(ui, job)
                    };
                    ui.add(
                        TextEdit::multiline(&mut sql.as_str())
                            .margin(theme::TEXT_MARGIN)
                            .desired_width(ui.available_width())
                            .layouter(&mut layouter),
                    );
                });

            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui.add(theme::secondary_button(&p, "Copiar SQL")).clicked() {
                    ui.ctx().copy_text(sql.clone());
                }
                discard = moment.accepts_with_enter(&ui.add(theme::danger_button(
                    &p,
                    "Descartar cambios",
                    true,
                )));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let button = theme::primary_button(&p, "Aplicar cambios");
                    apply = moment.accepts_with_enter(&ui.add_enabled(!is_running, button));
                });
            });
        });

    close |= theme::dismissed(&modal) || ctx.input(|i| i.key_pressed(Key::Escape));
    if let Some(tab) = app.tabs.get_mut(app.active_tab_idx) {
        if discard {
            tab.changes.clear();
        }
        if close || discard || apply {
            tab.show_diff_modal = false;
        }
    }
    if let (true, Ok(statements)) = (apply, statements) {
        app.apply_row_edits(tab_id, statements);
    }
}
