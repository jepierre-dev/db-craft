//! Short ways to write models by hand.
#![allow(dead_code)] // Each test file uses a part of it.
use dbcraft_core::domain::schema::*;
use dbcraft_core::EngineKind;

pub fn name(schema: &str, name: &str) -> QualifiedName {
    QualifiedName::new(schema, name)
}

pub fn column(engine: EngineKind, text: &str) -> Column {
    let (name, native) = text.split_once(' ').unwrap();
    let nullable = !native.ends_with(" NOT NULL");
    let native = native.trim_end_matches(" NOT NULL");
    Column {
        id: ObjectId::generate(),
        name: name.to_string(),
        column_type: ColumnType {
            logical: LogicalType::from_native(engine, native),
            native: native.to_string(),
        },
        nullable,
        default: None,
        identity: None,
        generated: None,
        collation: None,
        extra: None,
        comment: None,
    }
}

/// Columns are written like in SQL: `id integer NOT NULL`. The first one is the primary key.
pub fn table(engine: EngineKind, table: QualifiedName, columns: &[&str]) -> Table {
    let columns: Vec<Column> = columns.iter().map(|c| column(engine, c)).collect();
    let key = vec![columns[0].name.clone()];
    Table {
        id: ObjectId::generate(),
        constraints: vec![constraint(ConstraintKind::PrimaryKey { columns: key })],
        name: table,
        columns,
        indexes: Vec::new(),
        options: Vec::new(),
        comment: None,
    }
}

pub fn constraint(kind: ConstraintKind) -> Constraint {
    Constraint {
        id: ObjectId::generate(),
        name: None,
        kind,
        native: None,
    }
}

pub fn foreign_key(columns: &[&str], target: QualifiedName, referenced: &[&str]) -> Constraint {
    let owned = |names: &[&str]| names.iter().map(|n| n.to_string()).collect();
    constraint(ConstraintKind::ForeignKey(ForeignKey {
        columns: owned(columns),
        referenced_table: target,
        referenced_columns: owned(referenced),
        on_delete: ReferentialAction::NoAction,
        on_update: ReferentialAction::NoAction,
    }))
}

pub fn check(expression: &str) -> Constraint {
    constraint(ConstraintKind::Check {
        expression: expression.to_string(),
    })
}

pub fn opaque(kind: OpaqueKind, object: QualifiedName, definition: &str) -> OpaqueObject {
    OpaqueObject {
        id: ObjectId::generate(),
        kind,
        name: object,
        parent: None,
        definition: Some(definition.to_string()),
    }
}

pub fn model(engine: EngineKind, tables: Vec<Table>) -> SchemaModel {
    SchemaModel {
        tables,
        ..SchemaModel::empty(engine)
    }
}
