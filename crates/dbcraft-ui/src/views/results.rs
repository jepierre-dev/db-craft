use dbcraft_core::{
    export_csv, export_csv_for_spreadsheet, export_json, export_sql_inserts, EngineKind,
    ExecutionOutcome, ExportFormat, ResultSet,
};
use egui::{Margin, RichText};

use crate::app::DbCraftApp;
use crate::runtime::{BackendWorker, UiCommand};
use crate::state::QueryTab;
use crate::theme::{self, Palette};
use crate::views::{cell_inspector, results_grid, welcome};

/// Everything the grid toolbar needs besides the rows.
struct ExportContext<'a> {
    worker: &'a BackendWorker,
    engine: EngineKind,
    quote: char,
    table: String,
}

pub fn render_results_panel(app: &mut DbCraftApp, ui: &mut egui::Ui, p: &Palette) {
    render_connection_failure(app, ui, p);

    let keyboard = !app.dialog_open();
    let read_only = app
        .active_connection
        .as_ref()
        .is_none_or(|c| c.config.read_only);
    let active_id = app.active_connection.as_ref().map(|c| c.config.id);
    let quote = app.active_identifier_quote();
    let active_engine = app.active_engine();
    let Some(tab) = app.tabs.get_mut(app.active_tab_idx) else {
        return;
    };
    let padded = egui::Frame::new().inner_margin(Margin::same(10));

    if let Some(run) = &tab.run {
        let elapsed = run.started.elapsed();
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(100));
        // Short queries would only make the message blink.
        if elapsed.as_millis() > 250 {
            let step = match run.step {
                (_, 1) => String::new(),
                (n, total) => format!(" · sentencia {n} de {total}"),
            };
            padded.show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    let text = format!("Ejecutando {:.1} s{step}", elapsed.as_secs_f32());
                    ui.label(RichText::new(text).color(p.text_secondary));
                });
            });
            return;
        }
    }

    if let Some(err) = &tab.last_error {
        padded.show(ui, |ui| {
            theme::status_banner(ui, err, p.danger, p.danger_bg, p.danger_border);
        });
        return;
    }

    let Some(outcome) = tab.last_result.take() else {
        welcome::render_welcome(app, ui, p);
        return;
    };
    match &outcome {
        ExecutionOutcome::Rows(rs) => {
            let origin = tab
                .result_origin
                .as_ref()
                .filter(|o| Some(o.id) != active_id)
                .map(|o| o.name.clone());
            let export = ExportContext {
                worker: &app.worker,
                engine: tab
                    .result_origin
                    .as_ref()
                    .map_or(active_engine, |o| o.engine),
                quote,
                table: tab
                    .source_table
                    .as_ref()
                    .map_or("resultado".to_string(), |t| t.name().to_string()),
            };
            let editable = tab.source_table.is_some() && !read_only && !tab.is_running();
            toolbar(ui, p, rs, tab, editable, origin, &export);
            theme::hairline(ui, p.border_subtle);

            let reserve = cell_inspector::reserved_height(tab.selected_cell.is_some(), editable);
            let height = (ui.available_height() - reserve).max(96.0);
            results_grid::render_result_grid(ui, p, rs, tab, editable, keyboard, height);
            cell_inspector::render_cell_inspector(ui, p, rs, tab, editable);
        }
        ExecutionOutcome::Affected {
            rows_affected,
            elapsed_ms,
        } => {
            let text =
                format!("Sentencia ejecutada. Filas afectadas: {rows_affected} ({elapsed_ms} ms).");
            padded.show(ui, |ui| {
                theme::status_banner(ui, &text, p.success, p.success_bg, p.success);
            });
        }
    }
    tab.last_result = Some(outcome);
}

/// Keeps a failed connection on screen together with the two ways to fix it.
fn render_connection_failure(app: &mut DbCraftApp, ui: &mut egui::Ui, p: &Palette) {
    let Some((config, error)) = &app.failed_connection else {
        return;
    };
    let config = config.clone();
    let (mut retry, mut edit, mut dismiss) = (false, false, false);
    egui::Frame::new()
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            let text = format!("No se pudo conectar a «{}».\n{error}", config.name);
            theme::status_banner(ui, &text, p.danger, p.danger_bg, p.danger_border);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                retry = ui.add(theme::primary_button(p, "Reintentar")).clicked();
                edit = ui
                    .add(theme::secondary_button(p, "Editar conexión"))
                    .clicked();
                dismiss = ui.add(theme::secondary_button(p, "Descartar")).clicked();
            });
        });
    if retry {
        app.connect_to_saved(config);
    } else if edit {
        app.conn_form.open_edit(&config);
        app.failed_connection = None;
    } else if dismiss {
        app.failed_connection = None;
    }
}

fn toolbar(
    ui: &mut egui::Ui,
    p: &Palette,
    rs: &ResultSet,
    tab: &mut QueryTab,
    editable: bool,
    origin: Option<String>,
    export: &ExportContext<'_>,
) {
    egui::Frame::new()
        .inner_margin(Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                theme::chevron_menu(ui, p, "Exportar", |ui| {
                    for (label, format) in [
                        ("CSV...", ExportFormat::Csv),
                        ("CSV para Excel...", ExportFormat::CsvSpreadsheet),
                        ("JSON...", ExportFormat::Json),
                        ("SQL INSERT...", ExportFormat::SqlInsert),
                    ] {
                        let mut item = ui.button(label);
                        if format == ExportFormat::CsvSpreadsheet {
                            item = item.on_hover_text(
                                "Impide que un texto que empieza por = + - @ se ejecute como \
                                 fórmula al abrir el archivo",
                            );
                        }
                        if item.clicked() {
                            ui.close_menu();
                            export_to_file(rs, format, export);
                        }
                    }
                });
                theme::chevron_menu(ui, p, "Copiar", |ui| {
                    if ui.button("Todo como CSV").clicked() {
                        ui.ctx().copy_text(export_csv(rs));
                        ui.close_menu();
                    }
                    if ui.button("Todo como JSON").clicked() {
                        ui.ctx().copy_text(export_json(rs));
                        ui.close_menu();
                    }
                });

                if let Some(name) = origin {
                    let text = format!("Resultado de «{name}», no de la conexión actual");
                    theme::pill_badge(ui, text, p.warning, p.warning_bg, None);
                }
                if rs.truncated {
                    let text = format!("Solo las primeras {} filas", rs.rows.len());
                    ui.scope(|ui| theme::pill_badge(ui, text, p.warning, p.warning_bg, None))
                        .response
                        .on_hover_text(
                            "La consulta devuelve más. Sube el límite de filas de la consola \
                             o añade un filtro.",
                        );
                }

                if editable {
                    let pending = tab.pending_changes();
                    if pending > 0 {
                        let label = format!("Revisar cambios ({pending})");
                        if ui.add(theme::primary_button(p, &label)).clicked() {
                            tab.show_diff_modal = true;
                        }
                        if ui
                            .add(theme::danger_button(p, "Descartar", true))
                            .on_hover_text("Descartar los cambios sin aplicar")
                            .clicked()
                        {
                            tab.changes.clear();
                        }
                    } else {
                        ui.label(
                            RichText::new("Haz clic en una celda para editarla")
                                .color(p.text_muted)
                                .small(),
                        );
                    }
                }
            });
        });
}

fn export_to_file(rs: &ResultSet, format: ExportFormat, ctx: &ExportContext<'_>) {
    let ext = format.extension();
    let Some(path) = rfd::FileDialog::new()
        .set_file_name(format!("{}.{ext}", ctx.table))
        .add_filter(ext.to_uppercase(), &[ext])
        .save_file()
    else {
        return;
    };
    let content = match format {
        ExportFormat::Csv => export_csv(rs),
        ExportFormat::CsvSpreadsheet => export_csv_for_spreadsheet(rs),
        ExportFormat::Json => export_json(rs),
        ExportFormat::SqlInsert => export_sql_inserts(rs, &ctx.table, ctx.quote, ctx.engine),
    };
    let note = rs.truncated.then(|| {
        format!(
            "Solo contiene las {} filas cargadas: la consulta devuelve más.",
            rs.rows.len()
        )
    });
    ctx.worker.send(UiCommand::SaveTextFile {
        path,
        content,
        note,
    });
}
