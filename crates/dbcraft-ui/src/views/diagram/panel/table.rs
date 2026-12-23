use dbcraft_core::domain::schema::Table;
use dbcraft_design::{Edit, Status};
use egui::{RichText, Ui};

use super::field::{Changes, TextField};
use super::muted;
use crate::state::{Editing, Field};
use crate::theme::{self, Palette};

pub fn header(
    editing: &mut Editing,
    ui: &mut Ui,
    p: &Palette,
    table: &Table,
    changes: &mut Changes,
) {
    let status = editing.design.status(&table.id);
    ui.horizontal(|ui| {
        ui.label(muted(p, format!("Tabla de «{}»", table.name.schema)));
        if let Some(status) = status {
            let (text, fg, bg) = match status {
                Status::New => ("Nueva", p.success, p.success_bg),
                Status::Changed => ("Con cambios", p.warning, p.warning_bg),
                Status::Removed => ("Se elimina", p.danger, p.danger_bg),
            };
            theme::pill_badge(ui, text, fg, bg, None);
        }
    });
    ui.horizontal(|ui| {
        let delete = 74.0;
        TextField {
            field: Field::TableName(table.id.clone()),
            current: &table.name.name,
            hint: "Nombre",
            width: ui.available_width() - delete - 6.0,
            monospace: false,
            enabled: true,
        }
        .show(ui, p, editing, changes);
        let button = ui
            .add(theme::danger_button(p, "Eliminar", true))
            .on_hover_text("Marca la tabla para eliminarla. Nada se borra hasta aplicar.");
        if theme::clicked_once(&button) {
            changes.edits.push(Edit::DropTable(table.id.clone()));
        }
    });
    let before = editing.design.base_table(&table.id);
    if let Some(before) = before.filter(|b| b.name != table.name) {
        ui.label(muted(
            p,
            format!("En la base se llama «{}»", before.name.name),
        ));
    }
    problems(editing, ui, p, &table.id);
}

pub fn problems(
    editing: &Editing,
    ui: &mut Ui,
    p: &Palette,
    object: &dbcraft_core::domain::schema::ObjectId,
) {
    for problem in editing.problems_of(object) {
        ui.label(problem_text(p, problem));
    }
}

pub fn problem_text(p: &Palette, problem: &dbcraft_schema::Problem) -> RichText {
    let (label, color) = match problem.severity {
        dbcraft_schema::Severity::Error => ("Error", p.danger),
        dbcraft_schema::Severity::Warning => ("Aviso", p.warning),
    };
    RichText::new(format!("{label}: {}", problem.message))
        .color(color)
        .size(12.0)
}

/// A table that goes away can only be looked at.
pub fn removed(ui: &mut Ui, p: &Palette, table: &Table) {
    ui.label(
        RichText::new(&table.name.name)
            .color(p.text_primary)
            .size(15.0)
            .strikethrough(),
    );
    let text = "Esta tabla se eliminará, con sus filas, al aplicar los cambios. Deshaz ese paso \
                para conservarla.";
    theme::status_banner(ui, text, p.danger, p.danger_bg, p.danger_border);
    for column in &table.columns {
        ui.label(muted(
            p,
            format!("{}  {}", column.name, column.column_type.native),
        ));
    }
}
