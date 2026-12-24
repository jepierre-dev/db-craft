mod order;
pub(crate) mod table;

use std::collections::HashSet;

use dbcraft_core::domain::schema::{EnumType, OpaqueKind, OpaqueObject, SchemaModel, Table};
use dbcraft_core::EngineKind;

use crate::convert::convert;
use crate::sql_text::{default_schema, quote, quote_qualified, string_literal};
pub(crate) use order::creation_order;
use table::{add_constraint, create_index, create_table, is_added_later};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DdlScript {
    /// One statement each, without the final semicolon, in the order they have to run.
    pub statements: Vec<String>,
    /// What the script does not recreate, in Spanish and ready to be shown.
    pub warnings: Vec<String>,
}

impl DdlScript {
    pub fn to_sql(&self) -> String {
        self.statements
            .iter()
            .map(|statement| format!("{statement};\n"))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Something that must exist before anything that mentions it.
#[derive(Clone, Copy)]
pub(crate) enum Node<'a> {
    Enum(&'a EnumType),
    Table(&'a Table),
    Opaque(&'a OpaqueObject),
}

/// Script that recreates `model` in an empty database of the `target` engine.
pub fn generate_ddl(model: &SchemaModel, target: EngineKind) -> DdlScript {
    let conversion = convert(model, target);
    let model = &conversion.model;
    let mut script = DdlScript {
        statements: Vec::new(),
        warnings: conversion.warnings,
    };
    let has_functions = model.opaque.iter().any(|o| o.kind == OpaqueKind::Function);
    if has_functions {
        // A function may use tables that come later. Its body is still checked when it runs.
        script.push("SET check_function_bodies = false".to_string());
    }
    create_schemas(model, &mut script);
    for node in creation_order(model, &[]) {
        match node {
            Node::Enum(e) => {
                script.push(create_enum(e));
            }
            Node::Table(table) => script.push(create_table(table, target)),
            Node::Opaque(object) => script.push_opaque(object),
        }
    }

    for table in &model.tables {
        for index in &table.indexes {
            script.push(create_index(table, index, target));
        }
    }
    script.push_kinds(model, |kind| {
        *kind > OpaqueKind::MaterializedView && *kind < OpaqueKind::ForeignKey
    });
    // Once every table and unique index exists, circular foreign keys are like any other.
    for table in &model.tables {
        for constraint in &table.constraints {
            if is_added_later(constraint, target) {
                script.push(add_constraint(table, constraint));
            }
        }
    }
    script.push_kinds(model, |kind| {
        *kind >= OpaqueKind::ForeignKey && *kind < OpaqueKind::Comment
    });
    if target == EngineKind::Postgres {
        create_comments(model, &mut script);
    }
    script.push_kinds(model, |kind| *kind == OpaqueKind::Comment);
    if has_functions {
        script.push("RESET check_function_bodies".to_string());
    }
    script
}

pub(crate) fn create_enum(enum_type: &EnumType) -> String {
    let values = enum_type.values.iter();
    let values: Vec<String> = values
        .map(|v| string_literal(v, EngineKind::Postgres))
        .collect();
    format!(
        "CREATE TYPE {} AS ENUM ({})",
        quote_qualified(&enum_type.name),
        values.join(", ")
    )
}

impl DdlScript {
    fn push(&mut self, statement: String) {
        self.statements.push(statement);
    }

    fn push_opaque(&mut self, object: &OpaqueObject) {
        match &object.definition {
            Some(sql) => self.push(sql.trim_end().trim_end_matches(';').to_string()),
            None => self.warnings.push(format!(
                "«{}» no se puede recrear: el motor no da su definición",
                object.name
            )),
        }
    }

    fn push_kinds(&mut self, model: &SchemaModel, wanted: impl Fn(&OpaqueKind) -> bool) {
        let mut objects: Vec<_> = model.opaque.iter().filter(|o| wanted(&o.kind)).collect();
        objects.sort_by(|a, b| a.kind.cmp(&b.kind));
        for object in objects {
            self.push_opaque(object);
        }
    }
}

/// Schemas used by the model that nobody has declared, as happens with a new design.
fn create_schemas(model: &SchemaModel, script: &mut DdlScript) {
    if model.engine != EngineKind::Postgres {
        return;
    }
    let mut known: HashSet<&str> = model
        .opaque
        .iter()
        .filter(|o| o.kind == OpaqueKind::Schema)
        .map(|o| o.name.name.as_str())
        .collect();
    known.extend(["", default_schema(model.engine)]);
    let tables = model.tables.iter().map(|t| &t.name);
    for name in tables.chain(model.enums.iter().map(|e| &e.name)) {
        if known.insert(&name.schema) {
            script.push(format!(
                "CREATE SCHEMA IF NOT EXISTS {}",
                quote(&name.schema)
            ));
        }
    }
}

fn create_comments(model: &SchemaModel, script: &mut DdlScript) {
    let literal = |text: &str| string_literal(text, EngineKind::Postgres);
    for table in &model.tables {
        let name = quote_qualified(&table.name);
        if let Some(text) = &table.comment {
            script.push(format!("COMMENT ON TABLE {name} IS {}", literal(text)));
        }
        for column in &table.columns {
            if let Some(text) = &column.comment {
                let column = quote(&column.name);
                script.push(format!(
                    "COMMENT ON COLUMN {name}.{column} IS {}",
                    literal(text)
                ));
            }
        }
    }
    for enum_type in &model.enums {
        if let Some(text) = &enum_type.comment {
            let name = quote_qualified(&enum_type.name);
            script.push(format!("COMMENT ON TYPE {name} IS {}", literal(text)));
        }
    }
}
