use dbcraft_core::domain::schema::{Column, ObjectId, Table};
use dbcraft_design::{common_types, Edit, Status};
use dbcraft_schema::type_name;
use egui::{Align, Layout, RichText, Sense, Ui, Vec2};

use super::field::{Changes, TextField};
use super::table::problems;
use super::{disclosure, mark, muted, section};
use crate::state::{Editing, Field};
use crate::theme::{self, icons, Icon, Palette};

/// Everything in a row but the name and the type.
const FIXED: f32 = 108.0;

/// Room for the name and for the type. The type gets more of what is left over: names are cut
/// less often.
fn widths(available: f32) -> (f32, f32) {
    let both = (available - FIXED).max(200.0);
    let name = both.min(218.0) * 0.51 + (both - 218.0).max(0.0) * 0.4;
    (name, both - name)
}

/// Returns whether the user wants another column.
pub fn render(
    editing: &mut Editing,
    ui: &mut Ui,
    p: &Palette,
    table: &Table,
    changes: &mut Changes,
) -> bool {
    section(ui, p, "Columnas");
    let (name, kind) = widths(ui.available_width());
    ui.horizontal(|ui| {
        for (text, width) in [("", 10.0), ("PK", 22.0), ("Nombre", name), ("Tipo", kind)] {
            let size = Vec2::new(width, 14.0);
            ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
                ui.set_width(width);
                ui.label(muted(p, text));
            });
        }
        ui.label(muted(p, "NULL"));
    });
    for column in &table.columns {
        row(editing, ui, p, table, column, changes);
    }
    // The ones that go away stay in sight, like on the canvas.
    let gone = editing.design.base_table(&table.id).into_iter();
    let gone = gone
        .flat_map(|t| &t.columns)
        .filter(|c| editing.design.status(&c.id) == Some(Status::Removed));
    for column in gone {
        ui.horizontal(|ui| {
            mark(ui, p, Some(Status::Removed));
            ui.add_space(28.0);
            ui.label(
                RichText::new(&column.name)
                    .color(p.text_muted)
                    .strikethrough(),
            );
            ui.label(muted(p, "se elimina"));
        });
    }
    let plus = Some((Icon::Plus, p.success));
    theme::ghost_button(ui, p, "Añadir columna", plus, true).clicked()
}

fn row(
    editing: &mut Editing,
    ui: &mut Ui,
    p: &Palette,
    table: &Table,
    column: &Column,
    changes: &mut Changes,
) {
    let is_open = editing.column.as_ref() == Some(&column.id);
    let (name, kind) = widths(ui.available_width());
    ui.horizontal(|ui| {
        mark(ui, p, editing.design.status(&column.id));
        key_toggle(ui, p, table, column, changes);
        TextField {
            field: Field::ColumnName(column.id.clone()),
            current: &column.name,
            hint: "nombre",
            width: name,
            monospace: false,
            enabled: true,
        }
        .show(ui, p, editing, changes);
        TextField {
            field: Field::ColumnType(column.id.clone()),
            current: &column.column_type.native,
            hint: "sin tipo",
            width: kind,
            monospace: true,
            enabled: column.generated.is_none(),
        }
        .show(ui, p, editing, changes);
        null_box(editing, ui, p, table, column, changes);
        if disclosure(ui, p, is_open, &column.name) {
            editing.column = (!is_open).then(|| column.id.clone());
        }
    });
    problems(editing, ui, p, &column.id);
    if is_open {
        egui::Frame::new()
            .fill(p.bg_elevated)
            .corner_radius(6)
            .inner_margin(8)
            .show(ui, |ui| {
                ui.set_width(ui.available_width() - 2.0);
                details(editing, ui, p, column, changes);
            });
    }
}

/// Says the same as the drawing: a key that never has NULL shows it, and it is not a choice.
fn null_box(
    editing: &Editing,
    ui: &mut Ui,
    p: &Palette,
    table: &Table,
    column: &Column,
    changes: &mut Changes,
) {
    let engine = editing.design.current().engine;
    let by_key = table.key_refuses_null(engine, &column.name);
    let mut nullable = table.accepts_null(engine, column);
    let label = format!("«{}» admite NULL", column.name);
    let check = ui.add_enabled_ui(!by_key, |ui| theme::checkbox(ui, p, &mut nullable, ""));
    let check = check.inner;
    check.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, !by_key, nullable, &label)
    });
    if check.changed() {
        changes.edits.push(Edit::SetNullable {
            column: column.id.clone(),
            nullable,
        });
    }
    let why = format!("«{}» es clave primaria y nunca es NULL", column.name);
    check.on_hover_text(label).on_disabled_hover_text(why);
}

fn key_toggle(ui: &mut Ui, p: &Palette, table: &Table, column: &Column, changes: &mut Changes) {
    let key = table.primary_key().unwrap_or_default();
    let is_key = key.contains(&column.name);
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, 4.0, p.bg_hover);
    }
    let color = match is_key {
        true => p.warning,
        false => p.text_muted.gamma_multiply(0.45),
    };
    let icon = egui::Rect::from_center_size(rect.center(), Vec2::splat(13.0));
    icons::paint_icon(ui.painter(), icon, Icon::Key, color);
    let tip = match is_key {
        true => format!("Quitar «{}» de la clave primaria", column.name),
        false => format!("Añadir «{}» a la clave primaria", column.name),
    };
    theme::as_button(ui, p, &response, true, &tip);
    if response.on_hover_text(tip).clicked() {
        // In the order of the key, and a new one at the end.
        let ids = |name: &String| table.column(name).map(|c| c.id.clone());
        let mut columns: Vec<ObjectId> = key.iter().filter_map(ids).collect();
        if is_key {
            columns.retain(|id| id != &column.id);
        } else {
            columns.push(column.id.clone());
        }
        changes.edits.push(Edit::SetPrimaryKey {
            table: table.id.clone(),
            columns,
        });
    }
}

fn details(
    editing: &mut Editing,
    ui: &mut Ui,
    p: &Palette,
    column: &Column,
    changes: &mut Changes,
) {
    ui.horizontal(|ui| {
        ui.label(RichText::new("Por defecto").size(12.0));
        TextField {
            field: Field::ColumnDefault(column.id.clone()),
            current: column.default.as_deref().unwrap_or_default(),
            hint: match (&column.identity, &column.generated) {
                (Some(_), _) => "se numera sola",
                (_, Some(_)) => "se calcula",
                _ => "expresión SQL, p. ej. 0 o now()",
            },
            width: ui.available_width(),
            monospace: true,
            enabled: column.identity.is_none() && column.generated.is_none(),
        }
        .show(ui, p, editing, changes);
    });
    let base = editing.design.base_column(&column.id);
    if let Some(base) = base.filter(|b| *b != column) {
        let design = editing.design.base();
        let mut tables = design.tables.iter();
        let table = tables.find(|t| t.columns.iter().any(|c| c.id == base.id));
        let null = if table.is_some_and(|t| t.accepts_null(design.engine, base)) {
            "admite NULL"
        } else {
            "NOT NULL"
        };
        let default = base.default.as_ref();
        let default = default
            .map(|d| format!(", por defecto {d}"))
            .unwrap_or_default();
        let text = format!(
            "En la base: {} {}, {null}{default}",
            base.name, base.column_type.native
        );
        ui.label(muted(p, text));
    }
    ui.horizontal(|ui| {
        theme::chevron_menu(ui, p, "Tipos habituales", |ui| {
            let model = editing.design.current();
            let enums = model.enums.iter().map(|e| type_name(&e.name));
            let types = common_types(model.engine).iter().map(|t| t.to_string());
            for native in enums.chain(types) {
                if ui.button(RichText::new(&native).monospace()).clicked() {
                    changes.edits.push(Edit::SetType {
                        column: column.id.clone(),
                        native,
                    });
                    ui.close_menu();
                }
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let button = ui.add(theme::danger_button(p, "Eliminar columna", true));
            if button.clicked() {
                changes.edits.push(Edit::DropColumn(column.id.clone()));
            }
        });
    });
}
