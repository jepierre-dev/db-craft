use dbcraft_core::domain::schema::{ObjectId, QualifiedName};
use dbcraft_core::EngineKind;
use dbcraft_design::{free_name, Edit, Status};
use egui::{Margin, RichText, TextEdit, Ui};

use super::field::{take_ending_key, Changes, TextField};
use super::table::problem_text;
use super::{disclosure, mark, muted, section};
use crate::state::{Draft, Editing, Field, LeftOut};
use crate::theme::{self, exact_text, Icon, Palette};

/// The design as a whole: what has been changed, what is wrong, and the types.
pub fn render(
    editing: &mut Editing,
    ui: &mut Ui,
    p: &Palette,
    left_out: &LeftOut,
    changes: &mut Changes,
    go_to: &mut Option<ObjectId>,
) {
    let title = RichText::new("Editar el diseño").size(15.0).strong();
    ui.label(title.color(p.text_primary));
    let hint = "Selecciona una tabla para cambiarla. Nada llega a la base de datos hasta que \
                revises el plan y lo apliques.";
    ui.label(muted(p, hint));
    let keys = "Con el teclado: flechas para elegir una tabla, Enter para editarla, Insert para \
                añadir, Supr para eliminar, Alt y flechas para moverla y Ctrl+Enter para revisar.";
    ui.label(muted(p, theme::keys(ui.ctx(), keys)));

    section(ui, p, "Tablas con cambios");
    let design = &editing.design;
    let gone = design.base().tables.iter();
    let gone = gone.filter(|t| design.status(&t.id) == Some(Status::Removed));
    let changed = design.current().tables.iter().chain(gone);
    let mut any = false;
    for table in changed {
        let status = design.status(&table.id);
        if status.is_none() {
            continue;
        }
        any = true;
        ui.horizontal(|ui| {
            mark(ui, p, status);
            let icon = (Icon::Table, p.accent_fg);
            let detail = match status {
                Some(Status::New) => "nueva",
                Some(Status::Removed) => "se elimina",
                _ => "cambia",
            };
            if theme::list_row(ui, p, icon, &table.name.name, Some(detail)).clicked() {
                *go_to = Some(table.id.clone());
            }
        });
    }
    if !any {
        ui.label(muted(p, "Todavía ninguna."));
    }

    if !editing.problems.is_empty() {
        section(ui, p, "Por corregir");
        for problem in &editing.problems {
            ui.label(problem_text(p, problem));
        }
    }

    if editing.design.current().engine == EngineKind::Postgres {
        enums(editing, ui, p, changes);
    }

    let opaque = left_out.lines.iter().filter(|l| !l.contains("enumerado"));
    let opaque: Vec<&String> = opaque.collect();
    if !opaque.is_empty() {
        section(ui, p, "Solo lectura");
        let text = "Se guardan como texto, y cambiarlos aquí podría perder opciones que el \
                    editor no entiende:";
        ui.label(muted(p, text));
        for line in opaque {
            ui.label(RichText::new(line).size(12.0).color(p.text_secondary));
        }
    }
}

fn enums(editing: &mut Editing, ui: &mut Ui, p: &Palette, changes: &mut Changes) {
    section(ui, p, "Tipos enumerados");
    let enums = editing.design.current().enums.clone();
    for enum_type in &enums {
        let is_open = editing.column.as_ref() == Some(&enum_type.id);
        ui.horizontal(|ui| {
            mark(ui, p, editing.design.status(&enum_type.id));
            ui.label(&enum_type.name.name);
            ui.label(muted(p, enum_type.values.len().to_string() + " valores"));
            if disclosure(ui, p, is_open, &enum_type.name.name) {
                editing.column = (!is_open).then(|| enum_type.id.clone());
            }
        });
        if !is_open {
            continue;
        }
        egui::Frame::new()
            .fill(p.bg_elevated)
            .corner_radius(6)
            .inner_margin(8)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    TextField {
                        field: Field::EnumName(enum_type.id.clone()),
                        current: &enum_type.name.name,
                        hint: "Nombre",
                        width: ui.available_width() - 80.0,
                        monospace: false,
                        enabled: true,
                    }
                    .show(ui, p, editing, changes);
                    if theme::clicked_once(&ui.add(theme::danger_button(p, "Eliminar", true))) {
                        changes.edits.push(Edit::DropEnum(enum_type.id.clone()));
                    }
                });
                ui.label(muted(p, "Valores, uno por línea y en su orden"));
                values(editing, ui, enum_type, changes);
            });
    }
    let plus = Some((Icon::Plus, p.success));
    if theme::ghost_button(ui, p, "Nuevo tipo enumerado", plus, true).clicked() {
        let model = editing.design.current();
        let schema = model.enums.first().map(|e| e.name.schema.clone());
        let schema = schema.unwrap_or_else(|| "public".to_string());
        let name = free_name("tipo_nuevo", |name| {
            let mut enums = model.enums.iter();
            enums.any(|e| e.name.schema == schema && e.name.name == name)
        });
        changes.edits.push(Edit::CreateEnum {
            name: QualifiedName::new(schema, name),
            values: vec!["valor_1".to_string()],
        });
    }
}

fn values(
    editing: &mut Editing,
    ui: &mut Ui,
    enum_type: &dbcraft_core::domain::schema::EnumType,
    changes: &mut Changes,
) {
    let field = Field::EnumValues(enum_type.id.clone());
    let current = enum_type.values.join("\n");
    let own = editing.draft.as_ref().filter(|d| d.field == field);
    let had_draft = own.is_some();
    let mut text = own.map_or_else(|| current.clone(), |d| d.text.clone());
    let response = ui.add(
        TextEdit::multiline(&mut text)
            .layouter(&mut exact_text::lines())
            .id(egui::Id::unique(("design_field", &field)))
            .margin(Margin::symmetric(5, 3))
            .desired_rows(enum_type.values.len().clamp(3, 10))
            .desired_width(f32::INFINITY),
    );
    changes.draft_seen |= had_draft;
    let cancelled = response.lost_focus() && take_ending_key(ui);
    if response.lost_focus() && had_draft {
        editing.draft = None;
        if !cancelled && text != current {
            changes.edits.push(Draft { field, text }.into_edit());
        }
    } else if response.changed() {
        changes.draft_seen = true;
        editing.draft = Some(Draft { field, text });
    }
}
