use dbcraft_core::domain::schema::{
    Constraint, ConstraintKind, ForeignKey, IdentityKind, ObjectId, SchemaModel, Table,
};
use dbcraft_core::EngineKind;

use super::{find, Outcome};
use crate::design::Applied;
use crate::edit::EditError;
use crate::names::constraint_name;

pub fn set_primary(model: &mut SchemaModel, table: &ObjectId, columns: &[ObjectId]) -> Outcome {
    let place = find::table(model, table)?;
    let table = &model.tables[place];
    let is_primary = |c: &Constraint| matches!(c.kind, ConstraintKind::PrimaryKey { .. });
    let current = table.constraints.iter().position(is_primary);
    let names = match columns {
        [] => Vec::new(),
        ids => find::column_names(table, ids)?,
    };
    if table.primary_key().unwrap_or_default() == names {
        return Ok(Applied::default());
    }
    if let Some(key) = current.map(|i| &table.constraints[i]) {
        refuse_native(key)?;
    }
    let name = constraint_name(model, table, &format!("{}_pkey", table.name.name));
    let is_postgres = model.engine == EngineKind::Postgres;
    let table = &mut model.tables[place];
    let kind = ConstraintKind::PrimaryKey {
        columns: names.clone(),
    };
    match current {
        Some(i) if names.is_empty() => {
            table.constraints.remove(i);
        }
        Some(i) => table.constraints[i].kind = kind,
        None => table.constraints.push(Constraint {
            id: ObjectId::generate(),
            name,
            kind,
            native: None,
        }),
    }
    for column in &mut table.columns {
        // AUTOINCREMENT only exists as part of the key.
        let is_auto =
            |i: &dbcraft_core::domain::schema::Identity| i.kind == IdentityKind::AutoIncrement;
        if names != [column.name.clone()] && column.identity.as_ref().is_some_and(is_auto) {
            column.identity = None;
        }
        // It does so by itself, and it would come back as one more change after applying it.
        if is_postgres && names.contains(&column.name) {
            column.nullable = false;
        }
    }
    Ok(Applied::default())
}

pub fn add_unique(model: &mut SchemaModel, table: &ObjectId, columns: &[ObjectId]) -> Outcome {
    let place = find::table(model, table)?;
    let table = &model.tables[place];
    let columns = find::column_names(table, columns)?;
    refuse_repeated(table, None, &columns)?;
    let wanted = format!("{}_{}_key", table.name.name, columns.join("_"));
    let constraint = Constraint {
        id: ObjectId::generate(),
        name: constraint_name(model, table, &wanted),
        kind: ConstraintKind::Unique { columns },
        native: None,
    };
    let created = constraint.id.clone();
    model.tables[place].constraints.push(constraint);
    Ok(Applied::created(created))
}

pub fn set_unique(model: &mut SchemaModel, id: &ObjectId, columns: &[ObjectId]) -> Outcome {
    let (table, place) = find::constraint(model, id)?;
    let table = &mut model.tables[table];
    let names = find::column_names(table, columns)?;
    refuse_repeated(table, Some(id), &names)?;
    let constraint = &mut table.constraints[place];
    match &constraint.kind {
        ConstraintKind::Unique { columns } if *columns == names => return Ok(Applied::default()),
        ConstraintKind::Unique { .. } => refuse_native(constraint)?,
        _ => return Err(EditError::NotFound),
    }
    constraint.kind = ConstraintKind::Unique { columns: names };
    Ok(Applied::default())
}

fn refuse_repeated(
    table: &Table,
    except: Option<&ObjectId>,
    wanted: &[String],
) -> Result<(), EditError> {
    let mut others = table.constraints.iter().filter(|c| Some(&c.id) != except);
    let is_same = |c: &Constraint| match &c.kind {
        ConstraintKind::Unique { columns } | ConstraintKind::PrimaryKey { columns } => {
            columns == wanted
        }
        _ => false,
    };
    match others.any(is_same) {
        true => Err(EditError::refused(format!(
            "Ya hay una clave con ({}).",
            wanted.join(", ")
        ))),
        false => Ok(()),
    }
}

pub fn rename(model: &mut SchemaModel, id: &ObjectId, name: &str) -> Outcome {
    let (table, place) = find::constraint(model, id)?;
    model.tables[table].constraints[place].name = Some(find::name(name)?);
    Ok(Applied::default())
}

pub fn drop(model: &mut SchemaModel, id: &ObjectId) -> Outcome {
    let (table, place) = find::constraint(model, id)?;
    let table = &mut model.tables[table];
    if let ConstraintKind::PrimaryKey { .. } = table.constraints[place].kind {
        let table = table.id.clone();
        return set_primary(model, &table, &[]);
    }
    table.constraints.remove(place);
    Ok(Applied::default())
}

/// What `native` says would be lost by writing the constraint again from its columns.
pub fn refuse_native(constraint: &Constraint) -> Result<(), EditError> {
    match &constraint.native {
        Some(native) => Err(EditError::refused(format!(
            "Esta restricción tiene opciones que el editor no entiende: {native}. Se puede \
             renombrar o eliminar, y crear otra."
        ))),
        None => Ok(()),
    }
}

/// What a table loses when the other end of one of its foreign keys goes away.
pub fn describe_lost_key(owner: &str, constraint: &Constraint, key: &ForeignKey) -> String {
    let name = constraint.name.as_deref();
    let name = name.map(|n| format!(" «{n}»")).unwrap_or_default();
    format!(
        "«{owner}» pierde su clave foránea{name} ({} → {}.{})",
        key.columns.join(", "),
        key.referenced_table.name,
        key.referenced_columns.join(", ")
    )
}

pub fn describe(constraint: &Constraint) -> String {
    let columns = |names: &[String]| names.join(", ");
    match &constraint.kind {
        ConstraintKind::PrimaryKey { .. } => "la clave primaria".to_string(),
        ConstraintKind::Unique { columns: names } => {
            format!("la clave única ({})", columns(names))
        }
        ConstraintKind::ForeignKey(key) => {
            let target = &key.referenced_table.name;
            format!("la clave foránea a «{target}»")
        }
        ConstraintKind::Check { expression } => {
            let name = constraint.name.as_deref();
            format!("la comprobación «{}»", name.unwrap_or(expression))
        }
    }
}
