use dbcraft_core::{ExecutionOutcome, ExportFormat, InsertTarget, ResultSet};
use egui::{Margin, RichText};

use crate::app::ssh::failure_text;
use crate::app::DbCraftApp;
use crate::runtime::UiCommand;
use crate::state::{Level, QueryTab};
use crate::theme::{self, Palette};
use crate::views::results_grid::{render_result_grid, GridOptions, GridRequests};
use crate::views::results_toolbar::{self, ResultAction};
use crate::views::{cell_inspector, welcome};

pub fn render_results_panel(app: &mut DbCraftApp, ui: &mut egui::Ui, p: &Palette) {
    render_connection_failure(app, ui, p);

    let keyboard = !app.dialog_open();
    let read_only = app
        .active_connection
        .as_ref()
        .is_none_or(|c| c.config.read_only);
    let active_id = app.active_connection.as_ref().map(|c| c.config.id);
    let completion = (!app.dialog_open()).then_some(&mut app.completion);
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
        let err = err.clone();
        // A wrong filter must be fixable right where it was written.
        let action = tab
            .view
            .from_table
            .then(|| results_toolbar::render_filter(ui, p, tab, completion))
            .flatten();
        padded.show(ui, |ui| {
            theme::status_banner(ui, &err, p.danger, p.danger_bg, p.danger_border);
        });
        perform(app, action);
        return;
    }

    let Some(mut outcome) = tab.last_result.take() else {
        welcome::render_welcome(app, ui, p);
        return;
    };
    let mut action = None;
    let mut requests = GridRequests::default();
    match &mut outcome {
        ExecutionOutcome::Rows(rs) => {
            expire_read(ui, rs, tab);
            let origin = tab
                .result_origin
                .as_ref()
                .filter(|o| Some(o.id) != active_id)
                .map(|o| o.name.clone());
            let connected = origin.is_none() && active_id.is_some();
            let editable = tab.source_table.is_some() && !read_only && !tab.is_running();
            let sortable = tab.view.from_table && connected;
            action = results_toolbar::render(ui, p, rs, tab, editable, origin);
            theme::hairline(ui, p.border_subtle);
            if sortable {
                action = results_toolbar::render_filter(ui, p, tab, completion).or(action);
                theme::hairline(ui, p.border_subtle);
            }

            let reserve = cell_inspector::reserved_height(tab.selected_cell.is_some(), editable);
            let options = GridOptions {
                editable,
                keyboard,
                sortable,
                height: (ui.available_height() - reserve).max(96.0),
            };
            requests = render_result_grid(ui, p, rs, tab, options);
            cell_inspector::render_cell_inspector(ui, p, rs, tab, editable);
            if let Some((col, add)) = requests.sort {
                let mut query = tab.view.query.clone();
                query.cycle_sort(&rs.columns[col].name, add);
                action = Some(ResultAction::TableQuery(query));
            }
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

    for rows in requests.load {
        app.worker.send(UiCommand::LoadRows(rows));
    }
    if requests.more {
        app.read_more(false);
    }
    if let Some(reason) = requests.copy_failed {
        let text = format!("No se copió nada: {reason}.");
        app.messages.notify(Level::Error, text);
    }
    if let Some(format) = requests.copy {
        app.copy_selection(format);
    }
    app.update_summary();
    perform(app, action);
}

/// The driver ended the read by itself: from now on the screen has to say so.
fn expire_read(ui: &egui::Ui, rs: &mut ResultSet, tab: &mut QueryTab) {
    let Some(left) = tab.view.paging.time_left().filter(|_| rs.more.is_some()) else {
        return;
    };
    if left.is_zero() {
        rs.more = None;
        tab.view.paging.stop(format!(
            "La lectura se cerró por llevar un tiempo sin usarse. Se conservan las {} filas \
             leídas; para ver el resto, vuelve a ejecutar la consulta.",
            rs.rows.len()
        ));
    } else {
        ui.ctx().request_repaint_after(left);
    }
}

fn perform(app: &mut DbCraftApp, action: Option<ResultAction>) {
    match action {
        Some(ResultAction::Export(format)) => export(app, format),
        Some(ResultAction::CopyAll(format)) => app.copy_all(format),
        Some(ResultAction::ReadMore { all }) => app.read_more(all),
        Some(ResultAction::StopReading) => app.stop_reading(),
        Some(ResultAction::CloseRead) => app.close_read(),
        Some(ResultAction::RunAgain) => app.run_result_again(),
        Some(ResultAction::TableQuery(query)) => app.request_table_query(query),
        None => {}
    }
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
            let error = failure_text(&config, error);
            let text = format!("No se pudo conectar a «{}».\n{error}", config.name);
            theme::status_banner(ui, &text, p.danger, p.danger_bg, p.danger_border);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                retry = theme::clicked_once(&ui.add(theme::primary_button(p, "Reintentar")));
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

/// Saves the rows read so far, without holding the window while it writes.
fn export(app: &DbCraftApp, format: ExportFormat) {
    let Some(tab) = app.active_tab() else {
        return;
    };
    let Some(ExecutionOutcome::Rows(rs)) = &tab.last_result else {
        return;
    };
    let origin = tab.result_origin.as_ref();
    let target = InsertTarget {
        table: tab
            .source_table
            .as_ref()
            .map_or("resultado".to_string(), |t| t.name().to_string()),
        quote: app.active_identifier_quote(),
        engine: origin.map_or(app.active_engine(), |o| o.engine),
    };
    let ext = format.extension();
    let Some(path) = rfd::FileDialog::new()
        .set_file_name(format!("{}.{ext}", target.table))
        .add_filter(ext.to_uppercase(), &[ext])
        .save_file()
    else {
        return;
    };
    app.worker.send(UiCommand::ExportResult {
        result: rs.clone(),
        format,
        target,
        path,
    });
}
