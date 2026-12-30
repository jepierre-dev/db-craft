use dbcraft_core::{EngineKind, WriteError, WriteReport, ELSEWHERE_ROWS, NEVER_UNDONE, UNDOING};
use egui::{RichText, ScrollArea, Ui};

use super::place::in_group;
use super::text::{can_draw, wrapped};
use super::{paragraph, safe_button, title, Choice};
use crate::state::write_review::{ChangeSummary, WriteEnd};
use crate::state::write_shown::{shown_group, shown_line, shown_message, UNCHECKED};
use crate::theme::{self, Palette};
use crate::views::count;
use crate::views::question::Moment;

pub fn running(
    change: &ChangeSummary,
    stopping: bool,
    ui: &mut Ui,
    p: &Palette,
    moment: Moment,
) -> Option<Choice> {
    title(ui, p.text_primary, "Ejecutando los cambios aprobados");
    connection(ui, p, change);
    ui.horizontal(|ui| {
        ui.spinner();
        let text = match stopping {
            true => "Deteniendo y deshaciendo...",
            false => "Nada queda guardado hasta que terminen todas las sentencias.",
        };
        ui.label(RichText::new(text).color(p.text_secondary));
    });
    ui.add_space(16.0);
    let stop = theme::button_row(ui, |ui| {
        ui.add_enabled_ui(!stopping, |ui| safe_button(ui, p, "Detener", moment))
            .inner
    });
    stop.then_some(Choice::Stop)
}

pub fn ended(
    change: &ChangeSummary,
    end: &WriteEnd,
    ui: &mut Ui,
    p: &Palette,
    moment: Moment,
) -> Option<Choice> {
    match end {
        WriteEnd::Ran(Ok(report)) => {
            title(ui, p.success, "Cambios guardados");
            connection(ui, p, change);
            rows(ui, p, change, report);
            ui.add_space(6.0);
            if report.elsewhere.iter().any(|rows| *rows > 0) {
                paragraph(ui, p.text_secondary, ELSEWHERE_ROWS);
            }
            if change.unchecked {
                paragraph(ui, p.warning, UNCHECKED);
            }
        }
        WriteEnd::Ran(Err(WriteError::Unknown(why))) => {
            title(
                ui,
                p.warning,
                "No se sabe si los cambios quedaron guardados",
            );
            connection(ui, p, change);
            message(ui, p, why);
            let text = "La base de datos no contestó al guardar. No se ha repetido nada: mira los \
                        datos antes de volver a intentarlo.";
            paragraph(ui, p.text_secondary, text);
        }
        WriteEnd::Ran(Err(error)) => {
            title(ui, p.danger, "No se cambió nada");
            connection(ui, p, change);
            failed(ui, p, change, error);
        }
        WriteEnd::NotRun(why) => {
            title(ui, p.danger, "No se cambió nada");
            connection(ui, p, change);
            message(ui, p, why);
            paragraph(ui, p.text_secondary, "No se llegó a ejecutar.");
        }
    }
    ui.add_space(16.0);
    let close = theme::button_row(ui, |ui| safe_button(ui, p, "Cerrar", moment));
    close.then_some(Choice::Close)
}

fn connection(ui: &mut Ui, p: &Palette, change: &ChangeSummary) {
    let (name, group) = ui.fonts_mut(|f| {
        let name = shown_line(&change.connection, |c| can_draw(f, c));
        let group = change.group.as_deref();
        (name, group.map(|g| shown_group(g, |c| can_draw(f, c))))
    });
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Conexión").color(p.text_secondary));
        wrapped(ui, p, &name);
        if let Some(group) = &group {
            in_group(ui, p, group);
        }
    });
    ui.add_space(6.0);
}

fn rows(ui: &mut Ui, p: &Palette, change: &ChangeSummary, report: &WriteReport) {
    let height = ui.ctx().content_rect().height() * 0.45;
    ScrollArea::vertical()
        .id_salt("affected")
        .max_height(height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (i, verb) in change.statements.iter().enumerate() {
                let rows = rows_of(report, i);
                let text = format!("Sentencia {} · {verb}: {rows}", i + 1);
                ui.label(RichText::new(text).color(p.text_primary));
            }
        });
}

fn rows_of(report: &WriteReport, statement: usize) -> String {
    let Some(rows) = report.affected.get(statement).copied().flatten() else {
        return "hecho (el motor no da un número de filas)".to_string();
    };
    let rows = count(usize::try_from(rows).unwrap_or(usize::MAX), "fila");
    match report.elsewhere.get(statement) {
        None | Some(0) => rows,
        Some(n) => format!("{rows}, y de ellas {n} no son las que dice la sentencia"),
    }
}

fn failed(ui: &mut Ui, p: &Palette, change: &ChangeSummary, error: &WriteError) {
    let (error, what_became) = match error {
        WriteError::Unconfirmed(inside) => (&**inside, UNDOING),
        error => (error, "Se deshizo todo."),
    };
    match error {
        WriteError::Undone { statement, error } => {
            let verb = statement.and_then(|i| Some((i + 1, change.statements.get(i)?)));
            let text = match verb {
                Some((number, verb)) => format!("Falló la sentencia {number} ({verb}):"),
                None => "Falló al terminar:".to_string(),
            };
            paragraph(ui, p.text_primary, &text);
            message(ui, p, &error.to_string());
        }
        WriteError::TooManyRows { affected, max } => {
            let text = format!(
                "Iba a cambiar {affected} filas, y lo máximo que aprobaste es {max}.",
                affected = affected
            );
            paragraph(ui, p.text_primary, &text);
        }
        WriteError::Withdrawn(why) => message(ui, p, why),
        // It has its own words, and never these.
        WriteError::Unknown(_) | WriteError::Unconfirmed(_) => {}
    }
    paragraph(ui, p.text_secondary, what_became);
    if change.engine == EngineKind::Postgres {
        paragraph(ui, p.text_secondary, NEVER_UNDONE);
    }
}

/// What the engine says. It may repeat names and values written by the agent.
fn message(ui: &mut Ui, p: &Palette, text: &str) {
    let shown = ui.fonts_mut(|f| shown_message(text, |c| can_draw(f, c)));
    egui::Frame::new()
        .fill(p.bg_input)
        .corner_radius(egui::CornerRadius::same(6))
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ScrollArea::vertical()
                .id_salt("message")
                .max_height(200.0)
                .show(ui, |ui| wrapped(ui, p, &shown));
        });
    ui.add_space(6.0);
}
