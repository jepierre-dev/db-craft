use std::collections::{BTreeMap, HashSet};

use dbcraft_core::domain::schema::{Column, ObjectId, QualifiedName, Risk, Table};
use dbcraft_core::services::sql_lexer::{tokenize_for, TokenKind};
use dbcraft_core::EngineKind;
use dbcraft_core::EngineKind::Sqlite;

use super::lookup::Object;
use super::planner::Planner;
use super::rename_order::rename_order;
use super::sqlite_opaque;
use super::sqlite_rebuild::rebuild;
use crate::ddl::table::{column as column_definition, create_index, create_table};
use crate::ddl::{creation_order, Node};
use crate::diff::{Action, Change, ColumnAspect};
use crate::sql_text::{identifiers, quote, quote_qualified};

pub(crate) mod place {
    pub const DROP_DEPENDENTS: u8 = 0;
    pub const DROP_TABLES: u8 = 1;
    pub const DROP_INDEXES: u8 = 2;
    pub const RENAME_TABLES: u8 = 3;
    pub const RENAME_COLUMNS: u8 = 4;
    pub const TABLES: u8 = 5;
    pub const CREATE_TABLES: u8 = 6;
    pub const INDEXES: u8 = 7;
    pub const VIEWS: u8 = 8;
    pub const TRIGGERS: u8 = 9;
    pub const VERIFY: u8 = 10;
}

pub(crate) fn plan(planner: &mut Planner) {
    let changes = planner.changes.clone();
    for change in &changes {
        refuse_impossible(planner, change);
    }
    let mut rebuilt: HashSet<ObjectId> = HashSet::new();
    for change in &changes {
        if needs_rebuild(planner, change) {
            let table = planner.to.table(&change.object);
            let table = table.or_else(|| new_version(planner, &change.object));
            rebuilt.extend(table.map(|t| t.id.clone()));
        }
    }

    // SQLite refuses to rename a table while a view or trigger mentions one that is missing,
    // which is what happens for a moment when a table is replaced.
    let mut seeds: Vec<&QualifiedName> = Vec::new();
    for (old, new) in planner.table_pairs() {
        if rebuilt.contains(&new.id) {
            seeds.push(&old.name);
        }
    }
    for change in &changes {
        if let Action::DropTable(_) = change.action {
            seeds.extend(planner.from.table(&change.object).map(|t| &t.name));
        }
    }
    sqlite_opaque::plan(planner, &seeds);
    renames(planner, &rebuilt);
    create_tables(planner);
    for (old, new) in planner.table_pairs() {
        if rebuilt.contains(&new.id) {
            let risk = changes
                .iter()
                .filter(|c| belongs_to(planner, c, new))
                .map(|c| c.risk)
                .max();
            rebuild(planner, old, new, risk.unwrap_or(Risk::Caution));
        }
    }
    for change in &changes {
        table(planner, change, &rebuilt);
        index(planner, change, &rebuilt);
    }
}

fn belongs_to(planner: &Planner, change: &Change, table: &Table) -> bool {
    let owner = planner.to.table(&change.object);
    let owner = owner.or_else(|| new_version(planner, &change.object));
    owner.is_some_and(|t| t.id == table.id)
}

/// Table of the design that had the dropped object.
fn new_version<'a>(planner: &Planner<'a>, dropped: &ObjectId) -> Option<&'a Table> {
    let old = planner.from.table(dropped)?;
    let mut tables = planner.to.model.tables.iter();
    tables.find(|new| planner.old_id(&new.id) == Some(&old.id))
}

fn refuse_impossible(planner: &mut Planner, change: &Change) {
    let reason = match &change.action {
        Action::CommentTable(_)
        | Action::CommentEnum(_)
        | Action::AlterColumn {
            aspect: ColumnAspect::Comment,
            ..
        } => "SQLite no guarda comentarios",
        Action::RenameTable { from, to, .. } if from.schema != to.schema => {
            "SQLite no puede mover una tabla a otra base"
        }
        Action::CreateEnum(_) => "SQLite no tiene tipos enumerados",
        Action::AlterOpaque(kind, _) if kind.holds_data() => {
            "la tabla se guarda como texto y no se puede cambiar sin perder sus filas"
        }
        _ => return,
    };
    planner.refuse(&change.action, reason);
}

/// `ALTER TABLE` only renames, and adds or drops the simplest columns.
fn needs_rebuild(planner: &Planner, change: &Change) -> bool {
    match &change.action {
        Action::AlterColumn { aspect, .. } => !matches!(aspect, ColumnAspect::Comment),
        Action::AlterTableOptions(_)
        | Action::AddConstraint { .. }
        | Action::DropConstraint { .. }
        | Action::AlterConstraint { .. }
        | Action::RenameConstraint { .. } => true,
        Action::AddColumn { .. } => {
            let column = planner.to.column(&change.object);
            column.is_some_and(|(_, column)| !can_be_added(column))
        }
        Action::DropColumn { .. } => {
            let (Some((_, column)), Some(new)) = (
                planner.from.column(&change.object),
                new_version(planner, &change.object),
            ) else {
                return false;
            };
            // Generated columns are not worth another rule: whatever still mentions the name
            // makes SQLite refuse, and the rebuild explains it better.
            let mut generated = new.columns.iter().filter_map(|c| c.generated.as_ref());
            column.generated.is_some()
                || generated.any(|g| {
                    identifiers(&g.expression).any(|n| n.eq_ignore_ascii_case(&column.name))
                })
        }
        _ => false,
    }
}

fn can_be_added(column: &Column) -> bool {
    let has_constant = column.default.as_deref().is_none_or(is_constant);
    let has_value = column.nullable
        || column
            .default
            .as_deref()
            .is_some_and(|d| !d.eq_ignore_ascii_case("null"));
    let is_stored = column.generated.as_ref().is_some_and(|g| g.stored);
    column.identity.is_none() && column.extra.is_none() && !is_stored && has_constant && has_value
}

fn is_constant(default: &str) -> bool {
    let tokens = tokenize_for(default, EngineKind::Sqlite);
    let mut tokens = tokens.iter().peekable();
    tokens.next_if(|t| t.is_symbol(default, "-") || t.is_symbol(default, "+"));
    let is_literal = |text: &str| {
        text.starts_with(|c: char| c.is_ascii_digit())
            || ["null", "true", "false"].contains(&text.to_ascii_lowercase().as_str())
    };
    let first = tokens.next();
    let is_literal = first.is_some_and(|t| match t.kind {
        TokenKind::StringLiteral => true,
        TokenKind::Word => is_literal(t.text(default)),
        _ => false,
    });
    is_literal && tokens.next().is_none()
}

/// Once the dependents are gone, SQLite updates by itself whatever else mentions the old names.
fn renames(planner: &mut Planner, rebuilt: &HashSet<ObjectId>) {
    let is_new_name = |renames: &[(String, String)], name: &str| {
        renames.iter().any(|(_, to)| to.eq_ignore_ascii_case(name))
    };
    let mut tables: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    for (old, new) in planner.table_pairs() {
        if old.name.name != new.name.name && old.name.schema == new.name.schema {
            let names = (old.name.name.clone(), new.name.name.clone());
            tables
                .entry(new.name.schema.clone())
                .or_default()
                .push(names);
        }
        let columns = new.columns.iter().filter_map(|c| {
            let from = &planner.old_column(c)?.name;
            (from != &c.name).then(|| (from.clone(), c.name.clone()))
        });
        let mut columns: Vec<_> = columns.collect();
        // A column that is about to disappear in the rebuild may still have a name it leaves free.
        let kept: Vec<_> = new
            .columns
            .iter()
            .filter_map(|c| planner.old_id(&c.id))
            .collect();
        let dropped = old.columns.iter().filter(|c| !kept.contains(&&c.id));
        let taken: Vec<&Column> = dropped
            .filter(|c| rebuilt.contains(&new.id) && is_new_name(&columns, &c.name))
            .collect();
        for (i, column) in taken.into_iter().enumerate() {
            columns.push((column.name.clone(), format!("dbcraft_old_{i}")));
        }
        for (from, to) in rename_order(&columns) {
            let sql = format!(
                "ALTER TABLE {} RENAME COLUMN {} TO {}",
                quote_qualified(&new.name),
                quote(&from),
                quote(&to)
            );
            let explanation = format!("Renombrar «{from}» a «{to}» en «{}»", new.name);
            planner.step(place::RENAME_COLUMNS, Risk::Caution, explanation, sql);
        }
    }
    for (schema, names) in tables {
        for (from, to) in rename_order(&names) {
            let name = quote_qualified(&QualifiedName::new(schema.clone(), from.clone()));
            let sql = format!("ALTER TABLE {name} RENAME TO {}", quote(&to));
            let explanation = format!("Renombrar «{from}» a «{to}»");
            planner.step(place::RENAME_TABLES, Risk::Caution, explanation, sql);
        }
    }
}

fn create_tables(planner: &mut Planner) {
    let mut created = HashSet::new();
    for change in &planner.changes {
        if let Action::CreateTable(_) | Action::CreateOpaque(..) = &change.action {
            created.insert(change.object.clone());
        }
    }
    for node in creation_order(planner.to.model, &[]) {
        match node {
            Node::Table(table) if created.contains(&table.id) => {
                let explanation = Action::CreateTable(table.name.clone()).to_string();
                let sql = create_table(table, Sqlite);
                planner.step(place::CREATE_TABLES, Risk::Safe, explanation, sql);
                create_indexes(planner, table, "Crear");
            }
            Node::Opaque(object) if object.kind.holds_data() && created.contains(&object.id) => {
                let Some(sql) = object.definition.clone() else {
                    continue;
                };
                let kind = object.kind.clone();
                let explanation = Action::CreateOpaque(kind, object.name.clone()).to_string();
                planner.step(place::CREATE_TABLES, Risk::Safe, explanation, sql);
            }
            _ => {}
        }
    }
}

pub(crate) fn create_indexes(planner: &mut Planner, table: &Table, verb: &str) {
    for index in &table.indexes {
        let explanation = format!("{verb} el índice «{}» en «{}»", index.name, table.name);
        let sql = create_index(table, index, Sqlite);
        planner.step(place::INDEXES, Risk::Safe, explanation, sql);
    }
}

fn table(planner: &mut Planner, change: &Change, rebuilt: &HashSet<ObjectId>) {
    let explanation = change.action.to_string();
    match &change.action {
        Action::DropTable(name) => {
            let sql = format!("DROP TABLE {}", quote_qualified(name));
            planner.step(place::DROP_TABLES, change.risk, explanation, sql);
        }
        Action::AddColumn { table, .. } => {
            let Some((owner, column)) = planner.to.column(&change.object) else {
                return;
            };
            if !rebuilt.contains(&owner.id) {
                let definition = column_definition(column, Sqlite);
                let name = quote_qualified(table);
                let sql = format!("ALTER TABLE {name} ADD COLUMN {definition}");
                planner.step(place::TABLES, change.risk, explanation, sql);
            }
        }
        Action::DropColumn { .. } => {
            let owner = new_version(planner, &change.object);
            let old = planner.from.column(&change.object);
            let old = old.filter(|_| owner.is_some_and(|t| !rebuilt.contains(&t.id)));
            if let Some((table, column)) = old {
                let sql = format!(
                    "ALTER TABLE {} DROP COLUMN {}",
                    quote_qualified(&table.name),
                    quote(&column.name)
                );
                // Before renaming: another column may be waiting for its name.
                planner.step(place::DROP_INDEXES, change.risk, explanation, sql);
            }
        }
        _ => {}
    }
}

/// A rebuilt table gets all its indexes again, so only the others are handled here.
fn index(planner: &mut Planner, change: &Change, rebuilt: &HashSet<ObjectId>) {
    let explanation = change.action.to_string();
    let (drops, creates) = match &change.action {
        Action::DropIndex { .. } => (true, false),
        Action::CreateIndex { .. } => (false, true),
        Action::AlterIndex { .. } => (true, true),
        // It may also have changed, and then it has already been handled.
        Action::RenameIndex { .. } => {
            let mut changes = planner.changes.iter();
            let is_altered = changes.any(|c| {
                c.object == change.object && matches!(c.action, Action::AlterIndex { .. })
            });
            (!is_altered, !is_altered)
        }
        _ => return,
    };
    let old = planner.old_id(&change.object).unwrap_or(&change.object);
    if let (true, Some(Object::Index(table, index))) = (drops, planner.from.get(old)) {
        let name = QualifiedName::new(table.name.schema.clone(), index.name.clone());
        let sql = format!("DROP INDEX {}", quote_qualified(&name));
        // Dropping a column fails while an index uses it.
        planner.step(place::DROP_TABLES, change.risk, explanation.clone(), sql);
    }
    if let (true, Some(Object::Index(table, index))) = (creates, planner.to.get(&change.object)) {
        if !rebuilt.contains(&table.id) {
            let sql = create_index(table, index, Sqlite);
            planner.step(place::INDEXES, change.risk, explanation, sql);
        }
    }
}
