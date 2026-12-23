use dbcraft_core::domain::schema::{
    Constraint, ConstraintKind, ForeignKey, ObjectId, ReferentialAction, SchemaModel, Table,
};
use dbcraft_core::EngineKind;

use super::keys::refuse_native;
use super::{find, Outcome};
use crate::design::Applied;
use crate::edit::EditError;
use crate::names::constraint_name;

pub fn add(
    model: &mut SchemaModel,
    table: &ObjectId,
    columns: &[ObjectId],
    target: &ObjectId,
    referenced: &[ObjectId],
) -> Outcome {
    let place = find::table(model, table)?;
    let table = &model.tables[place];
    let key = foreign_key(model, table, target, (columns, referenced))?;
    let is_same = |other: &ForeignKey| {
        other.columns == key.columns
            && other.referenced_table == key.referenced_table
            && other.referenced_columns == key.referenced_columns
    };
    if table.foreign_keys().any(|(_, other)| is_same(other)) {
        return Err(EditError::refused("Esa clave foránea ya existe."));
    }
    let wanted = format!("{}_{}_fkey", table.name.name, key.columns.join("_"));
    let constraint = Constraint {
        id: ObjectId::generate(),
        name: constraint_name(model, table, &wanted),
        kind: ConstraintKind::ForeignKey(key),
        native: None,
    };
    let created = constraint.id.clone();
    model.tables[place].constraints.push(constraint);
    Ok(Applied::created(created))
}

pub fn set(
    model: &mut SchemaModel,
    id: &ObjectId,
    target: &ObjectId,
    ends: (&[ObjectId], &[ObjectId]),
    (on_delete, on_update): (ReferentialAction, ReferentialAction),
) -> Outcome {
    let (table, place) = find::constraint(model, id)?;
    let key = foreign_key(model, &model.tables[table], target, ends)?;
    let kind = ConstraintKind::ForeignKey(ForeignKey {
        on_delete,
        on_update,
        ..key
    });
    let constraint = &mut model.tables[table].constraints[place];
    if constraint.kind != kind {
        if !matches!(constraint.kind, ConstraintKind::ForeignKey(_)) {
            return Err(EditError::NotFound);
        }
        refuse_native(constraint)?;
        constraint.kind = kind;
    }
    Ok(Applied::default())
}

fn foreign_key(
    model: &SchemaModel,
    table: &Table,
    target: &ObjectId,
    (columns, referenced): (&[ObjectId], &[ObjectId]),
) -> Result<ForeignKey, EditError> {
    let target = &model.tables[find::table(model, target)?];
    let columns = find::column_names(table, columns)?;
    let referenced_columns = find::column_names(target, referenced)?;
    if columns.len() != referenced_columns.len() {
        return Err(EditError::refused(
            "Cada columna de la clave necesita su pareja en la otra tabla.",
        ));
    }
    let same_columns = columns == referenced_columns && table.id == target.id;
    if same_columns {
        return Err(EditError::refused(
            "Una columna no puede apuntar a sí misma.",
        ));
    }
    let is_sqlite = model.engine == EngineKind::Sqlite;
    if is_sqlite && table.name.schema != target.name.schema {
        return Err(EditError::refused(
            "En SQLite una clave foránea no puede salir de su propio archivo.",
        ));
    }
    Ok(ForeignKey {
        columns,
        referenced_table: target.name.clone(),
        referenced_columns,
        on_delete: ReferentialAction::NoAction,
        on_update: ReferentialAction::NoAction,
    })
}
