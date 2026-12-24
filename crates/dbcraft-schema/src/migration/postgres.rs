use std::collections::BTreeSet;

use dbcraft_core::domain::schema::{
    ConstraintKind, ObjectId, OpaqueKind, QualifiedName, Risk, Table, TableOption,
};
use dbcraft_core::EngineKind::Postgres;

use super::lookup::Object;
use super::planner::Planner;
use super::postgres_keys::drop_constraint;
use super::rename_order::rename_order;
use super::{postgres_columns, postgres_enums, postgres_keys, postgres_opaque};
use crate::ddl::table::{add_constraint, create_index, create_table, is_added_later};
use crate::ddl::{create_enum, creation_order, Node};
use crate::diff::{Action, Change, ColumnAspect};
use crate::sql_text::{quote, quote_qualified, string_literal};

/// Order of the steps. Until `RENAME` everything has its current name, and then the new one.
pub(crate) mod place {
    pub const ENUM_VALUES: u8 = 0;
    pub const DROP_DEPENDENTS: u8 = 1;
    pub const DROP_FOREIGN_KEYS: u8 = 2;
    pub const DROP_KEYS: u8 = 3;
    pub const DROP_TABLES: u8 = 4;
    pub const DROP_COLUMNS: u8 = 5;
    pub const RENAME: u8 = 6;
    pub const REBUILD_ENUMS: u8 = 7;
    pub const CREATE: u8 = 8;
    pub const ADD_COLUMNS: u8 = 9;
    pub const ALTER_COLUMNS: u8 = 10;
    /// The columns they use cannot change afterwards.
    pub const ADD_GENERATED: u8 = 11;
    pub const DROP_UNUSED: u8 = 12;
    pub const VIEWS: u8 = 13;
    pub const KEYS: u8 = 14;
    pub const CHECKS: u8 = 15;
    pub const FOREIGN_KEYS: u8 = 16;
    pub const REST: u8 = 17;
    pub const COMMENTS: u8 = 18;
}

pub(crate) fn plan(planner: &mut Planner) {
    planner.opening = opening(planner);
    let retyped = postgres_columns::tables_with_new_types(planner);
    let seeds: Vec<&QualifiedName> = retyped.iter().map(|t| &t.name).collect();
    postgres_opaque::plan(planner, &seeds);
    create(planner);
    renames(planner);
    postgres_columns::plan(planner);
    for change in planner.changes.clone() {
        table(planner, &change);
        postgres_keys::plan(planner, &change);
    }
    postgres_enums::plan(planner);
}

/// Everything the plan reads or changes gets locked against other writers, but not against
/// readers, before looking at the data.
fn opening(planner: &Planner) -> Vec<String> {
    let mut opening = vec![format!(
        "SET LOCAL lock_timeout = '{}ms'",
        planner.options.lock_timeout_ms
    )];
    let creates_functions = planner.changes.iter().any(|c| {
        matches!(
            c.action,
            Action::CreateOpaque(OpaqueKind::Function, _)
                | Action::AlterOpaque(OpaqueKind::Function, _)
        )
    });
    if creates_functions {
        opening.push("SET LOCAL check_function_bodies = false".to_string());
    }
    let mut tables = BTreeSet::new();
    for change in &planner.changes {
        let old = planner.old_id(&change.object);
        let old = old
            .or(Some(&change.object))
            .and_then(|id| planner.from.get(id));
        // Something new in an existing table has no old version of its own.
        let new = planner.to.table(&change.object);
        let owner = old
            .and_then(Object::table)
            .or_else(|| planner.old_table(new?));
        tables.extend(owner.map(|table| quote_qualified(&table.name)));
        if let Some(Object::Constraint(_, item)) = planner.to.get(&change.object) {
            if let ConstraintKind::ForeignKey(fk) = &item.kind {
                let target = planner.to.model.table(&fk.referenced_table);
                let target = target.and_then(|t| planner.old_table(t));
                tables.extend(target.map(|table| quote_qualified(&table.name)));
            }
        }
    }
    if !tables.is_empty() {
        let list: Vec<String> = tables.into_iter().collect();
        opening.push(format!(
            "LOCK TABLE {} IN SHARE ROW EXCLUSIVE MODE",
            list.join(", ")
        ));
    }
    opening
}

/// New schemas, types, functions and tables, each one after those it uses.
fn create(planner: &mut Planner) {
    let is_new = |id: &ObjectId, changes: &[Change]| {
        changes.iter().any(|c| {
            &c.object == id
                && matches!(
                    c.action,
                    Action::CreateTable(_)
                        | Action::CreateEnum(_)
                        | Action::CreateOpaque(..)
                        | Action::AlterOpaque(..)
                )
        })
    };
    let model = planner.to.model;
    let mut schemas: BTreeSet<&str> = BTreeSet::from(["", "public"]);
    schemas.extend(
        planner
            .from
            .model
            .tables
            .iter()
            .map(|t| t.name.schema.as_str()),
    );
    let declared = [planner.from.model, model].into_iter();
    let declared = declared.flat_map(|m| &m.opaque);
    let declared = declared.filter(|o| o.kind == OpaqueKind::Schema);
    schemas.extend(declared.map(|o| o.name.name.as_str()));
    let names = model.tables.iter().map(|t| &t.name);
    for name in names.chain(model.enums.iter().map(|e| &e.name)) {
        if schemas.insert(&name.schema) {
            let explanation = format!("Crear el esquema «{}»", name.schema);
            let sql = format!("CREATE SCHEMA IF NOT EXISTS {}", quote(&name.schema));
            planner.step(place::DROP_DEPENDENTS, Risk::Safe, explanation, sql);
        }
    }

    for node in creation_order(model, &planner.options.search_path.clone()) {
        match node {
            Node::Enum(e) if is_new(&e.id, &planner.changes) => {
                let explanation = Action::CreateEnum(e.name.clone()).to_string();
                planner.step(place::CREATE, Risk::Safe, explanation, create_enum(e));
            }
            Node::Table(t) if is_new(&t.id, &planner.changes) => new_table(planner, t),
            Node::Opaque(o) if o.kind < OpaqueKind::View && is_new(&o.id, &planner.changes) => {
                let Some(sql) = o.definition.clone() else {
                    continue;
                };
                let explanation =
                    format!("Crear {} «{}»", crate::diff::opaque_label(&o.kind), o.name);
                // A schema has to exist before anything is moved to it.
                let place = if o.kind == OpaqueKind::Schema {
                    place::DROP_DEPENDENTS
                } else {
                    place::CREATE
                };
                planner.step(place, Risk::Safe, explanation, sql);
            }
            _ => {}
        }
    }
}

fn new_table(planner: &mut Planner, table: &Table) {
    let explanation = Action::CreateTable(table.name.clone()).to_string();
    let sql = create_table(table, Postgres);
    planner.step(place::CREATE, Risk::Safe, explanation, sql);
    for index in &table.indexes {
        let explanation = format!("Crear el índice «{}»", index.name);
        let sql = create_index(table, index, Postgres);
        planner.step(place::KEYS, Risk::Safe, explanation, sql);
    }
    for item in &table.constraints {
        if is_added_later(item, Postgres) {
            let explanation = format!("Enlazar «{}» con las tablas que usa", table.name);
            let sql = add_constraint(table, item);
            planner.step(place::FOREIGN_KEYS, Risk::Safe, explanation, sql);
        }
    }
    let name = quote_qualified(&table.name);
    if let Some(text) = &table.comment {
        let sql = comment("TABLE", &name, Some(text));
        let explanation = format!("Comentar «{}»", table.name);
        planner.step(place::COMMENTS, Risk::Safe, explanation, sql);
    }
    for column in &table.columns {
        if let Some(text) = &column.comment {
            let target = format!("{name}.{}", quote(&column.name));
            let explanation = format!("Comentar «{}.{}»", table.name, column.name);
            let sql = comment("COLUMN", &target, Some(text));
            planner.step(place::COMMENTS, Risk::Safe, explanation, sql);
        }
    }
}

pub(crate) fn comment(word: &str, target: &str, text: Option<&String>) -> String {
    let text = text.map_or("NULL".to_string(), |t| string_literal(t, Postgres));
    format!("COMMENT ON {word} {target} IS {text}")
}

fn renames(planner: &mut Planner) {
    let mut by_schema: std::collections::BTreeMap<String, Vec<(String, String)>> =
        std::collections::BTreeMap::new();
    for change in planner.changes.clone() {
        let (word, from, to) = match &change.action {
            Action::RenameTable { from, to, .. } => ("TABLE", from, to),
            Action::RenameEnum { from, to } => ("TYPE", from, to),
            _ => continue,
        };
        if from.schema != to.schema {
            let sql = format!(
                "ALTER {word} {} SET SCHEMA {}",
                quote_qualified(from),
                quote(&to.schema)
            );
            planner.step(place::RENAME, Risk::Caution, change.action.to_string(), sql);
        }
        if from.name != to.name {
            let key = format!("{word} {}", quote(&to.schema));
            let names = (from.name.clone(), to.name.clone());
            by_schema.entry(key).or_default().push(names);
        }
    }
    for (key, names) in by_schema {
        for (from, to) in rename_order(&names) {
            let sql = format!("ALTER {key}.{} RENAME TO {}", quote(&from), quote(&to));
            let explanation = format!("Renombrar «{from}» a «{to}»");
            planner.step(place::RENAME, Risk::Caution, explanation, sql);
        }
    }
    for (old, new) in planner.table_pairs() {
        let renamed = new.columns.iter().filter_map(|c| {
            let from = &planner.old_column(c)?.name;
            (from != &c.name).then(|| (from.clone(), c.name.clone()))
        });
        let table = quote_qualified(&new.name);
        for (from, to) in rename_order(&renamed.collect::<Vec<_>>()) {
            let sql = format!(
                "ALTER TABLE {table} RENAME COLUMN {} TO {}",
                quote(&from),
                quote(&to)
            );
            let explanation = format!("Renombrar «{from}» a «{to}» en «{}»", old.name);
            planner.step(place::RENAME, Risk::Caution, explanation, sql);
        }
    }
}

fn table(planner: &mut Planner, change: &Change) {
    let explanation = change.action.to_string();
    match &change.action {
        Action::DropTable(name) => {
            // Two tables that refer to each other cannot be dropped one by one.
            let dropped = planner.from.table(&change.object);
            for (item, fk) in dropped.iter().flat_map(|t| t.foreign_keys()) {
                if fk.referenced_table != *name {
                    let sql = drop_constraint(name, item.name.as_deref().unwrap_or_default());
                    let explanation = format!("Desligar «{name}» de «{}»", fk.referenced_table);
                    planner.step(place::DROP_FOREIGN_KEYS, Risk::Caution, explanation, sql);
                }
            }
            let sql = format!("DROP TABLE {}", quote_qualified(name));
            planner.step(place::DROP_TABLES, change.risk, explanation, sql);
        }
        Action::AlterTableOptions(name) => {
            let table = planner.to.table(&change.object);
            let unlogged = table.is_some_and(|t| t.options.contains(&TableOption::Unlogged));
            let mode = if unlogged { "UNLOGGED" } else { "LOGGED" };
            let sql = format!("ALTER TABLE {} SET {mode}", quote_qualified(name));
            planner.step(place::KEYS, change.risk, explanation, sql);
        }
        Action::CommentTable(name) => {
            let table = planner.to.table(&change.object);
            let text = table.and_then(|t| t.comment.as_ref());
            let sql = comment("TABLE", &quote_qualified(name), text);
            planner.step(place::COMMENTS, change.risk, explanation, sql);
        }
        Action::AlterColumn {
            table,
            column,
            aspect: ColumnAspect::Comment,
        } => {
            let text = planner.to.column(&change.object);
            let text = text.and_then(|(_, c)| c.comment.as_ref());
            let target = format!("{}.{}", quote_qualified(table), quote(column));
            let sql = comment("COLUMN", &target, text);
            planner.step(place::COMMENTS, change.risk, explanation, sql);
        }
        _ => {}
    }
}
