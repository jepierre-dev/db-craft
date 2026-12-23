use dbcraft_core::domain::schema::{
    Column, Constraint, ConstraintKind, Identity, IdentityKind, ObjectId, OpaqueKind,
    QualifiedName, SchemaModel, Table,
};
use dbcraft_core::EngineKind;
use dbcraft_schema::rename_table;

use super::keys::describe_lost_key;
use super::sequences::drop_owned;
use super::{find, Outcome};
use crate::design::Applied;
use crate::names::constraint_name;
use crate::types::column_type;

pub fn create(model: &mut SchemaModel, name: &QualifiedName) -> Outcome {
    let name = QualifiedName::new(name.schema.clone(), find::name(&name.name)?);
    let (native, identity) = match model.engine {
        EngineKind::Postgres => ("bigint", Some(IdentityKind::ByDefault)),
        // SQLite numbers these on its own.
        EngineKind::Sqlite => ("INTEGER", None),
    };
    let id = Column {
        nullable: false,
        identity: identity.map(|kind| Identity {
            kind,
            options: None,
        }),
        ..new_column("id".to_string(), column_type(model, native)?)
    };
    let mut table = Table {
        id: ObjectId::generate(),
        name,
        columns: vec![id],
        constraints: Vec::new(),
        indexes: Vec::new(),
        options: Vec::new(),
        comment: None,
    };
    let key = format!("{}_pkey", table.name.name);
    table.constraints.push(Constraint {
        id: ObjectId::generate(),
        name: constraint_name(model, &table, &key),
        kind: ConstraintKind::PrimaryKey {
            columns: vec!["id".to_string()],
        },
        native: None,
    });
    let created = table.id.clone();
    model.tables.push(table);
    Ok(Applied::created(created))
}

pub fn new_column(name: String, column_type: dbcraft_core::domain::schema::ColumnType) -> Column {
    Column {
        id: ObjectId::generate(),
        name,
        column_type,
        nullable: true,
        default: None,
        identity: None,
        generated: None,
        collation: None,
        extra: None,
        comment: None,
    }
}

pub fn rename(model: &mut SchemaModel, table: &ObjectId, name: &str) -> Outcome {
    let place = find::table(model, table)?;
    let name = find::name(name)?;
    if model.tables[place].name.name != name {
        rename_table(model, table, &name);
    }
    Ok(Applied::default())
}

pub fn drop(model: &mut SchemaModel, table: &ObjectId) -> Outcome {
    let place = find::table(model, table)?;
    let gone = model.tables.remove(place);
    let mut effects = Vec::new();
    for other in &mut model.tables {
        let own = other.name.name.clone();
        other.constraints.retain(|c| {
            let ConstraintKind::ForeignKey(key) = &c.kind else {
                return true;
            };
            let points_here = key.referenced_table == gone.name;
            if points_here {
                effects.push(describe_lost_key(&own, c, key));
            }
            !points_here
        });
    }
    drop_owned(model, &gone.name, None);
    // Triggers, policies and settings go away with their table.
    model.opaque.retain(|object| {
        let is_own = object.parent.as_ref() == Some(&gone.name);
        if is_own && object.kind == OpaqueKind::Trigger {
            effects.push(format!("Se elimina el trigger «{}»", object.name.name));
        }
        !is_own
    });
    Ok(Applied::with(effects))
}
