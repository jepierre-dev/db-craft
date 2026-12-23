use dbcraft_core::domain::schema::{
    Constraint, ConstraintKind, ForeignKey, IndexKey, ObjectId, ReferentialAction, Table,
};
use dbcraft_design::{Edit, Status};
use egui::{ComboBox, FontId, RichText, Ui};

use super::field::{Changes, TextField};
use super::table::problems;
use super::{disclosure, mark, muted, section};
use crate::state::{Editing, Field};
use crate::theme::{self, Icon, Palette};

/// Foreign keys, unique keys and indexes.
pub fn render(
    editing: &mut Editing,
    ui: &mut Ui,
    p: &Palette,
    table: &Table,
    changes: &mut Changes,
) {
    section(ui, p, "Claves foráneas");
    let foreign = |c: &&Constraint| matches!(c.kind, ConstraintKind::ForeignKey(_));
    for constraint in table.constraints.iter().filter(foreign) {
        let ConstraintKind::ForeignKey(key) = &constraint.kind else {
            continue;
        };
        let target = &key.referenced_table.name;
        let ends = (key.columns.join(", "), key.referenced_columns.join(", "));
        let label = format!("{} → {target}.{}", ends.0, ends.1);
        if entry(editing, ui, p, &constraint.id, &label) {
            details(ui, p, |ui| {
                rules(editing, ui, table, (constraint, key), changes);
                constraint_name(editing, ui, p, constraint, changes);
            });
        }
    }
    gone(editing, ui, p, table, foreign);
    new_foreign_key(editing, ui, p, table, changes);

    section(ui, p, "Únicas e índices");
    let unique = |c: &&Constraint| matches!(c.kind, ConstraintKind::Unique { .. });
    for constraint in table.constraints.iter().filter(unique) {
        let ConstraintKind::Unique { columns } = &constraint.kind else {
            continue;
        };
        let label = format!("Única ({})", columns.join(", "));
        if entry(editing, ui, p, &constraint.id, &label) {
            details(ui, p, |ui| {
                constraint_name(editing, ui, p, constraint, changes);
            });
        }
    }
    gone(editing, ui, p, table, unique);
    indexes(editing, ui, p, table, changes);
    ui.horizontal(|ui| {
        for (label, unique) in [("Añadir única", true), ("Añadir índice", false)] {
            theme::chevron_menu(ui, p, label, |ui| {
                ui.label(muted(p, "Columna"));
                for column in &table.columns {
                    if ui.button(&column.name).clicked() {
                        let (table, columns) = (table.id.clone(), vec![column.id.clone()]);
                        changes.edits.push(match unique {
                            true => Edit::AddUnique { table, columns },
                            false => Edit::AddIndex {
                                table,
                                columns,
                                unique,
                            },
                        });
                        ui.close_menu();
                    }
                }
            });
        }
    });
}

/// A row that opens. Returns whether it is open.
fn entry(editing: &mut Editing, ui: &mut Ui, p: &Palette, id: &ObjectId, label: &str) -> bool {
    let is_open = editing.column.as_ref() == Some(id);
    ui.horizontal(|ui| {
        mark(ui, p, editing.design.status(id));
        let font = FontId::proportional(12.5);
        // The rest is for the button that opens it.
        let width = ui.available_width() - 28.0;
        ui.allocate_ui(egui::vec2(width, 22.0), |ui| {
            ui.set_width(width);
            theme::elided_label(ui, label, font, p.text_primary, width);
        });
        if disclosure(ui, p, is_open, label) {
            editing.column = (!is_open).then(|| id.clone());
        }
    });
    problems(editing, ui, p, id);
    is_open
}

fn details(ui: &mut Ui, p: &Palette, content: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .fill(p.bg_elevated)
        .corner_radius(6)
        .inner_margin(8)
        .show(ui, |ui| {
            ui.set_width(ui.available_width() - 2.0);
            content(ui);
        });
}

fn constraint_name(
    editing: &mut Editing,
    ui: &mut Ui,
    p: &Palette,
    constraint: &Constraint,
    changes: &mut Changes,
) {
    ui.horizontal(|ui| {
        TextField {
            field: Field::ConstraintName(constraint.id.clone()),
            current: constraint.name.as_deref().unwrap_or_default(),
            hint: "sin nombre",
            width: ui.available_width() - 80.0,
            monospace: false,
            enabled: true,
        }
        .show(ui, p, editing, changes);
        if theme::clicked_once(&ui.add(theme::danger_button(p, "Eliminar", true))) {
            changes
                .edits
                .push(Edit::DropConstraint(constraint.id.clone()));
        }
    });
}

fn rules(
    editing: &Editing,
    ui: &mut Ui,
    table: &Table,
    (constraint, key): (&Constraint, &ForeignKey),
    changes: &mut Changes,
) {
    let model = editing.design.current();
    let target = model.table(&key.referenced_table);
    let mut chosen = (key.on_delete, key.on_update);
    for (label, action) in [
        ("Al eliminar", &mut chosen.0),
        ("Al actualizar", &mut chosen.1),
    ] {
        ui.horizontal(|ui| {
            ui.allocate_ui(egui::vec2(78.0, 22.0), |ui| {
                ui.set_width(78.0);
                ui.label(RichText::new(label).size(12.0));
            });
            ComboBox::from_id_salt((label, &constraint.id))
                .selected_text(action_label(*action))
                .width(ui.available_width() - 8.0)
                .show_ui(ui, |ui| {
                    for option in ACTIONS {
                        ui.selectable_value(action, option, action_label(option));
                    }
                });
        });
    }
    if chosen == (key.on_delete, key.on_update) {
        return;
    }
    let Some(target) = target else {
        return;
    };
    let ids = |table: &Table, names: &[String]| -> Vec<ObjectId> {
        let found = names.iter().filter_map(|n| table.column(n));
        found.map(|c| c.id.clone()).collect()
    };
    changes.edits.push(Edit::SetForeignKey {
        constraint: constraint.id.clone(),
        columns: ids(table, &key.columns),
        target: target.id.clone(),
        referenced: ids(target, &key.referenced_columns),
        on_delete: chosen.0,
        on_update: chosen.1,
    });
}

const ACTIONS: [ReferentialAction; 5] = [
    ReferentialAction::NoAction,
    ReferentialAction::Restrict,
    ReferentialAction::Cascade,
    ReferentialAction::SetNull,
    ReferentialAction::SetDefault,
];

fn action_label(action: ReferentialAction) -> &'static str {
    match action {
        ReferentialAction::NoAction => "No permitirlo (NO ACTION)",
        ReferentialAction::Restrict => "Impedirlo al momento (RESTRICT)",
        ReferentialAction::Cascade => "Hacer lo mismo aquí (CASCADE)",
        ReferentialAction::SetNull => "Dejarlo en NULL (SET NULL)",
        ReferentialAction::SetDefault => "Poner el valor por defecto",
    }
}

/// The same as dragging from column to column, for the keyboard.
fn new_foreign_key(
    editing: &mut Editing,
    ui: &mut Ui,
    p: &Palette,
    table: &Table,
    changes: &mut Changes,
) {
    let mut draft = editing.new_key.take().filter(|k| k.table == table.id);
    let plus = Some((Icon::Plus, p.success));
    let Some(key) = &mut draft else {
        let button = theme::ghost_button(ui, p, "Añadir clave foránea", plus, true)
            .on_hover_text("O arrastra en el diagrama desde el borde de una columna hasta otra");
        if button.clicked() {
            editing.new_key = Some(crate::state::NewKey {
                table: table.id.clone(),
                column: None,
                target: None,
            });
        }
        return;
    };
    let mut done = false;
    details(ui, p, |ui| {
        let width = ui.available_width() - 8.0;
        let own = key.column.as_ref();
        let own = own.and_then(|id| table.columns.iter().find(|c| &c.id == id));
        ComboBox::from_id_salt("new_key_column")
            .selected_text(own.map_or("Columna de esta tabla", |c| &c.name))
            .width(width)
            .show_ui(ui, |ui| {
                for column in &table.columns {
                    let is_chosen = key.column.as_ref() == Some(&column.id);
                    if ui.selectable_label(is_chosen, &column.name).clicked() {
                        key.column = Some(column.id.clone());
                    }
                }
            });
        let label = key.target.as_ref().map(|t| t.label.clone());
        ComboBox::from_id_salt("new_key_target")
            .selected_text(label.unwrap_or_else(|| "Apunta a...".to_string()))
            .width(width)
            .show_ui(ui, |ui| {
                for target in crate::state::key_targets(editing.design.current()) {
                    let is_chosen = key.target.as_ref() == Some(&target);
                    if ui.selectable_label(is_chosen, &target.label).clicked() {
                        key.target = Some(target);
                    }
                }
            });
        ui.horizontal(|ui| {
            let ready = key.column.is_some() && key.target.is_some();
            let create = ui.add_enabled(ready, theme::primary_button(p, "Crear clave foránea"));
            if let (true, Some(column), Some(target)) =
                (create.clicked(), key.column.clone(), key.target.clone())
            {
                changes.edits.push(Edit::AddForeignKey {
                    table: table.id.clone(),
                    columns: vec![column],
                    target: target.table,
                    referenced: vec![target.column],
                });
                done = true;
            }
            done |= ui.add(theme::secondary_button(p, "Cancelar")).clicked();
        });
    });
    editing.new_key = draft.filter(|_| !done);
}

fn indexes(editing: &mut Editing, ui: &mut Ui, p: &Palette, table: &Table, changes: &mut Changes) {
    for index in &table.indexes {
        let parts = index.parts.iter().map(|part| match &part.key {
            IndexKey::Column(name) => name.as_str(),
            IndexKey::Expression(sql) => sql.as_str(),
        });
        let parts: Vec<&str> = parts.collect();
        let kind = if index.unique {
            "Índice único"
        } else {
            "Índice"
        };
        let label = format!("{kind} ({})", parts.join(", "));
        if !entry(editing, ui, p, &index.id, &label) {
            continue;
        }
        details(ui, p, |ui| {
            // Only what the editor can write again without losing anything.
            let columns: Option<Vec<(ObjectId, bool)>> = index
                .parts
                .iter()
                .map(|part| match &part.key {
                    IndexKey::Column(name) => {
                        Some((table.column(name)?.id.clone(), part.descending))
                    }
                    IndexKey::Expression(_) => None,
                })
                .collect();
            if let (Some(columns), None) = (columns, &index.native) {
                let mut wanted = columns.clone();
                let mut unique = index.unique;
                theme::checkbox(ui, p, &mut unique, "No permite valores repetidos");
                ui.horizontal_wrapped(|ui| {
                    for column in &table.columns {
                        let mut used = wanted.iter().any(|(id, _)| id == &column.id);
                        if theme::checkbox(ui, p, &mut used, &column.name).changed() {
                            match used {
                                true => wanted.push((column.id.clone(), false)),
                                false => wanted.retain(|(id, _)| id != &column.id),
                            }
                        }
                    }
                });
                if wanted != columns || unique != index.unique {
                    changes.edits.push(Edit::SetIndex {
                        index: index.id.clone(),
                        columns: wanted,
                        unique,
                    });
                }
            } else {
                let text = "Usa expresiones u opciones que el editor no entiende. Solo se puede \
                            renombrar o eliminar.";
                ui.label(muted(p, text));
            }
            ui.horizontal(|ui| {
                TextField {
                    field: Field::IndexName(index.id.clone()),
                    current: &index.name,
                    hint: "Nombre",
                    width: ui.available_width() - 80.0,
                    monospace: false,
                    enabled: index.native.is_none(),
                }
                .show(ui, p, editing, changes);
                if theme::clicked_once(&ui.add(theme::danger_button(p, "Eliminar", true))) {
                    changes.edits.push(Edit::DropIndex(index.id.clone()));
                }
            });
        });
    }
    let base = editing.design.base_table(&table.id);
    let gone = base.into_iter().flat_map(|t| &t.indexes);
    for index in gone.filter(|i| editing.design.status(&i.id) == Some(Status::Removed)) {
        removed_row(ui, p, &format!("Índice «{}»", index.name));
    }
}

fn gone(
    editing: &Editing,
    ui: &mut Ui,
    p: &Palette,
    table: &Table,
    wanted: impl Fn(&&Constraint) -> bool,
) {
    let base = editing.design.base_table(&table.id);
    let constraints = base.into_iter().flat_map(|t| &t.constraints);
    let is_gone = |c: &&Constraint| editing.design.status(&c.id) == Some(Status::Removed);
    for constraint in constraints.filter(is_gone).filter(wanted) {
        let name = match (&constraint.name, &constraint.kind) {
            (_, ConstraintKind::ForeignKey(key)) => {
                format!("{} → {}", key.columns.join(", "), key.referenced_table.name)
            }
            (Some(name), _) => name.clone(),
            _ => "sin nombre".to_string(),
        };
        removed_row(ui, p, &name);
    }
}

fn removed_row(ui: &mut Ui, p: &Palette, name: &str) {
    ui.horizontal(|ui| {
        mark(ui, p, Some(Status::Removed));
        ui.label(RichText::new(name).color(p.text_muted).strikethrough());
        ui.label(muted(p, "se elimina"));
    });
}
