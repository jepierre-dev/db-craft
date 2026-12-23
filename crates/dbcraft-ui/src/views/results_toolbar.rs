use dbcraft_core::{ExportFormat, ResultSet, TableQuery};
use egui::{FontId, Key, Margin, RichText, TextEdit};

use crate::runtime::CopyFormat;
use crate::state::QueryTab;
use crate::theme::{self, Palette};
use crate::views::count;

/// What the user asked for in the toolbar, to be done once the result is no longer borrowed.
pub enum ResultAction {
    Export(ExportFormat),
    CopyAll(CopyFormat),
    ReadMore { all: bool },
    StopReading,
    CloseRead,
    RunAgain,
    TableQuery(TableQuery),
}

pub fn render(
    ui: &mut egui::Ui,
    p: &Palette,
    rs: &ResultSet,
    tab: &mut QueryTab,
    editable: bool,
    origin: Option<String>,
) -> Option<ResultAction> {
    let mut action = None;
    egui::Frame::new()
        .inner_margin(Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                export_menu(ui, p, &mut action);
                copy_menu(ui, p, &mut action);
                if let Some(name) = origin {
                    let text = format!("Resultado de «{name}», no de la conexión actual");
                    theme::pill_badge(ui, text, p.warning, p.warning_bg, None);
                }
                reading(ui, p, rs, tab, &mut action);
                if editable {
                    draft(ui, p, tab);
                }
            });
        });
    action
}

fn export_menu(ui: &mut egui::Ui, p: &Palette, action: &mut Option<ResultAction>) {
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
                    "Impide que un texto que empieza por = + - @ se ejecute como fórmula al \
                     abrir el archivo",
                );
            }
            if item.clicked() {
                ui.close_menu();
                *action = Some(ResultAction::Export(format));
            }
        }
    });
}

fn copy_menu(ui: &mut egui::Ui, p: &Palette, action: &mut Option<ResultAction>) {
    theme::chevron_menu(ui, p, "Copiar", |ui| {
        for (label, format) in [
            (
                "Todo, separado por tabuladores",
                CopyFormat::Tsv { headers: true },
            ),
            ("Todo como JSON", CopyFormat::Json),
        ] {
            if ui.button(label).clicked() {
                *action = Some(ResultAction::CopyAll(format));
                ui.close_menu();
            }
        }
    });
}

/// How much was read, how to get the rest and what the open read is holding.
fn reading(
    ui: &mut egui::Ui,
    p: &Palette,
    rs: &ResultSet,
    tab: &QueryTab,
    action: &mut Option<ResultAction>,
) {
    if !rs.truncated {
        return;
    }
    let paging = &tab.view.paging;
    let read = count(rs.rows.len(), "fila");
    if paging.all || paging.request.is_some() {
        let text = format!("Leyendo más: {read} hasta ahora");
        ui.label(RichText::new(text).color(p.text_secondary).small());
        let stop = ui
            .add(theme::secondary_button(p, "Detener"))
            .on_hover_text("Conserva las filas leídas");
        if stop.clicked() {
            *action = Some(ResultAction::StopReading);
        }
        return;
    }
    if rs.more.is_none() {
        let reason = paging.stopped.as_deref().unwrap_or(
            "La consulta devuelve más, pero no se puede seguir leyendo. Sube el número de filas \
             de la consola o añade un filtro.",
        );
        badge(ui, p, format!("Solo las primeras {read}"), reason);
        if paging.stopped.is_some()
            && ui
                .add(theme::secondary_button(p, "Volver a ejecutar"))
                .clicked()
        {
            *action = Some(ResultAction::RunAgain);
        }
        return;
    }

    let text = format!("{read}, hay más");
    ui.label(RichText::new(text).color(p.text_secondary).small())
        .on_hover_text("Se leen más al desplazarse hacia el final");
    if ui.add(theme::secondary_button(p, "Leer más")).clicked() {
        *action = Some(ResultAction::ReadMore { all: false });
    }
    if ui
        .add(theme::secondary_button(p, "Leer todo"))
        .on_hover_text("Lee hasta la última fila. Puedes detenerlo en cualquier momento.")
        .clicked()
    {
        *action = Some(ResultAction::ReadMore { all: true });
    }
    if let Some(limit) = paging.holds_server() {
        let text = format!(
            "La consulta sigue abierta en el servidor para poder leer más. Mientras tanto, \
             otros no pueden modificar la estructura de sus tablas. Se cierra sola tras {} s \
             sin usarse, o al ejecutar otra cosa.",
            limit.as_secs()
        );
        badge(ui, p, "Lectura abierta".to_string(), &text);
        if ui
            .add(theme::secondary_button(p, "Cerrar lectura"))
            .clicked()
        {
            *action = Some(ResultAction::CloseRead);
        }
    }
}

fn badge(ui: &mut egui::Ui, p: &Palette, text: String, explanation: &str) {
    ui.scope(|ui| theme::pill_badge(ui, text, p.warning, p.warning_bg, None))
        .response
        .on_hover_text(explanation);
}

fn draft(ui: &mut egui::Ui, p: &Palette, tab: &mut QueryTab) {
    let pending = tab.pending_changes();
    if pending == 0 {
        ui.label(
            RichText::new("Haz clic en una celda para editarla")
                .color(p.text_muted)
                .small(),
        );
        return;
    }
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
        tab.view.inspected = None;
    }
}

/// Condition for the rows of a table, written in SQL and applied by the server.
pub fn render_filter(ui: &mut egui::Ui, p: &Palette, tab: &mut QueryTab) -> Option<ResultAction> {
    let mut wanted = None;
    let busy = tab.is_running();
    egui::Frame::new()
        .inner_margin(Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let label = ui.label(
                    RichText::new("WHERE")
                        .color(p.sql_keyword)
                        .font(FontId::monospace(12.5)),
                );
                let edit = TextEdit::singleline(&mut tab.view.filter_draft)
                    .font(FontId::monospace(13.0))
                    .hint_text(theme::placeholder("condición, y pulsa Enter", p))
                    .desired_width((ui.available_width() - 170.0).max(120.0));
                let field = ui.add(edit).labelled_by(label.id);
                let entered = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                let apply = ui.add_enabled(!busy, theme::secondary_button(p, "Filtrar"));
                if (entered || apply.clicked()) && !busy {
                    wanted = Some(tab.view.filter_draft.trim().to_string());
                }
                let is_filtered = !tab.view.query.filter.is_empty();
                if is_filtered
                    && ui
                        .add_enabled(!busy, theme::secondary_button(p, "Quitar"))
                        .clicked()
                {
                    wanted = Some(String::new());
                }
            });
        });
    wanted.map(|filter| {
        ResultAction::TableQuery(TableQuery {
            filter,
            ..tab.view.query.clone()
        })
    })
}
