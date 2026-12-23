use dbcraft_core::domain::schema::{
    Column, Constraint, ConstraintKind, Index, IndexKey, LogicalType, ObjectId, SchemaModel, Table,
};
use dbcraft_core::EngineKind;
use dbcraft_schema::rename_column;

use super::keys::{describe, describe_lost_key};
use super::sequences::drop_owned;
use super::tables::new_column;
use super::{find, Outcome};
use crate::design::Applied;
use crate::edit::EditError;
use crate::problems::mentions;
use crate::types::{check_fragment, column_type};

pub fn add(model: &mut SchemaModel, table: &ObjectId, name: &str, native: &str) -> Outcome {
    let place = find::table(model, table)?;
    let column = new_column(find::name(name)?, column_type(model, native)?);
    let created = column.id.clone();
    model.tables[place].columns.push(column);
    Ok(Applied::created(created))
}

pub fn rename(model: &mut SchemaModel, column: &ObjectId, name: &str) -> Outcome {
    let (table, place) = find::column(model, column)?;
    let name = find::name(name)?;
    let table = &model.tables[table];
    if table.columns[place].name != name {
        let table = table.id.clone();
        rename_column(model, &table, column, &name);
    }
    Ok(Applied::default())
}

pub fn set_type(model: &mut SchemaModel, column: &ObjectId, native: &str) -> Outcome {
    let (table, place) = find::column(model, column)?;
    let new_type = column_type(model, native)?;
    let column = &mut model.tables[table].columns[place];
    if column.column_type.native == new_type.native {
        return Ok(Applied::default());
    }
    refuse_generated(column)?;
    let is_integer = matches!(
        new_type.logical,
        LogicalType::SmallInt | LogicalType::Integer | LogicalType::BigInt
    );
    if column.identity.is_some() && !is_integer {
        return Err(EditError::refused(format!(
            "«{}» se numera sola: su tipo tiene que ser entero.",
            column.name
        )));
    }
    column.column_type = new_type;
    Ok(Applied::default())
}

pub fn set_nullable(model: &mut SchemaModel, column: &ObjectId, nullable: bool) -> Outcome {
    let (table, place) = find::column(model, column)?;
    let is_postgres = model.engine == EngineKind::Postgres;
    let table = &mut model.tables[table];
    let in_key = table
        .primary_key()
        .is_some_and(|key| key.contains(&table.columns[place].name));
    let column = &mut table.columns[place];
    if column.nullable == nullable {
        return Ok(Applied::default());
    }
    let refuse = |reason: &str| Err(EditError::refused(format!("«{}» {reason}", column.name)));
    if nullable && is_postgres && in_key {
        return refuse("es parte de la clave primaria y no puede admitir NULL.");
    }
    if nullable && is_postgres && column.identity.is_some() {
        return refuse("se numera sola y no puede admitir NULL.");
    }
    if column.extra.is_some() {
        return refuse("tiene una cláusula propia de SQLite que el editor no sabe cambiar.");
    }
    column.nullable = nullable;
    Ok(Applied::default())
}

pub fn set_default(model: &mut SchemaModel, column: &ObjectId, default: Option<&str>) -> Outcome {
    let (table, place) = find::column(model, column)?;
    let column = &mut model.tables[table].columns[place];
    let default = default.map(str::trim).filter(|text| !text.is_empty());
    if column.default.as_deref() == default {
        return Ok(Applied::default());
    }
    refuse_generated(column)?;
    if let Some(text) = default {
        check_fragment(text, "El valor por defecto")?;
        if column.identity.is_some() {
            return Err(EditError::refused(format!(
                "«{}» se numera sola: no puede tener otro valor por defecto.",
                column.name
            )));
        }
    }
    column.default = default.map(str::to_string);
    Ok(Applied::default())
}

fn refuse_generated(column: &Column) -> Result<(), EditError> {
    match column.generated {
        Some(_) => Err(EditError::refused(format!(
            "«{}» se calcula a partir de otras columnas: solo se puede renombrar o eliminar.",
            column.name
        ))),
        None => Ok(()),
    }
}

/// Whatever uses the column goes with it, as in the engine: a key cannot lose one of its columns
/// and still mean the same.
pub fn drop(model: &mut SchemaModel, column: &ObjectId) -> Outcome {
    let (place, position) = find::column(model, column)?;
    let table = &mut model.tables[place];
    let name = table.columns[position].name.clone();
    let uses = |other: &Column| {
        let generated = other.generated.as_ref();
        generated.is_some_and(|g| {
            crate::problems::names_in(&g.expression).contains(&name.to_ascii_lowercase())
        })
    };
    if let Some(other) = table.columns.iter().find(|c| uses(c)) {
        return Err(EditError::refused(format!(
            "«{}» se calcula con «{name}»: elimina antes esa columna.",
            other.name
        )));
    }
    table.columns.remove(position);
    let mut effects = Vec::new();
    drop_own(table, &name, &mut effects);

    let owner = table.name.clone();
    drop_owned(model, &owner, Some(&name));
    for other in &mut model.tables {
        let other_name = other.name.name.clone();
        other.constraints.retain(|c| {
            let ConstraintKind::ForeignKey(key) = &c.kind else {
                return true;
            };
            let points_here =
                key.referenced_table == owner && key.referenced_columns.contains(&name);
            if points_here {
                effects.push(describe_lost_key(&other_name, c, key));
            }
            !points_here
        });
    }
    Ok(Applied::with(effects))
}

pub(crate) fn constraint_uses(constraint: &Constraint, column: &String) -> bool {
    match &constraint.kind {
        ConstraintKind::PrimaryKey { columns } | ConstraintKind::Unique { columns } => {
            columns.contains(column)
        }
        ConstraintKind::ForeignKey(key) => key.columns.contains(column),
        check => mentions(check, column),
    }
}

pub(crate) fn index_uses(index: &Index, column: &String) -> bool {
    let in_text = |sql: &str| {
        let names = crate::problems::names_in(sql);
        names.contains(&column.to_ascii_lowercase())
    };
    let mut parts = index.parts.iter();
    let in_parts = parts.any(|part| match &part.key {
        IndexKey::Column(name) => name == column,
        IndexKey::Expression(sql) => in_text(sql),
    });
    in_parts || index.predicate.as_deref().is_some_and(in_text)
}

fn drop_own(table: &mut Table, column: &String, effects: &mut Vec<String>) {
    table.constraints.retain(|c| {
        let uses = constraint_uses(c, column);
        if uses {
            effects.push(format!("Se elimina {}", describe(c)));
        }
        !uses
    });
    table.indexes.retain(|index| {
        let uses = index_uses(index, column);
        if uses {
            effects.push(format!("Se elimina el índice «{}»", index.name));
        }
        !uses
    });
}
