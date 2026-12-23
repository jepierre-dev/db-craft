use std::collections::HashSet;

use dbcraft_core::domain::schema::{Column, IdentityKind, QualifiedName, Risk, Table, TableOption};
use dbcraft_core::EngineKind::Sqlite;

use super::conversions::is_rowid_alias;
use super::lookup::unused_name;
use super::planner::Planner;
use super::sqlite::{create_indexes, place};
use crate::ddl::table::create_table;
use crate::sql_text::{quote, quote_qualified, string_literal};

/// Replaces a table by a copy with the new structure, following the procedure SQLite documents
/// for the changes `ALTER TABLE` does not support. Any rename has been made before.
pub(crate) fn rebuild(planner: &mut Planner, old: &Table, new: &Table, risk: Risk) {
    let models = [planner.from.model, planner.to.model];
    let used: HashSet<String> = models
        .iter()
        .flat_map(|m| {
            let tables = m.tables.iter().map(|t| &t.name);
            tables.chain(m.opaque.iter().map(|o| &o.name))
        })
        .map(|name| name.name.to_ascii_lowercase())
        .collect();
    let copy_name = unused_name(&format!("dbcraft_new_{}", new.name.name), &used);
    let mut copy = new.clone();
    copy.name = QualifiedName::new(new.name.schema.clone(), copy_name.clone());
    let (target, original) = (quote_qualified(&copy.name), quote_qualified(&new.name));
    let label = &new.name;

    let explanation = format!("Crear una copia vacía de «{label}» con la estructura nueva");
    let sql = create_table(&copy, Sqlite);
    planner.step(place::TABLES, Risk::Safe, explanation, sql);

    let (columns, values) = copied_columns(planner, old, new);
    if !columns.is_empty() {
        let explanation = format!("Copiar las filas de «{label}»");
        // `ABORT` wins over any `ON CONFLICT IGNORE` of the table, which would lose rows.
        let sql = format!(
            "INSERT OR ABORT INTO {target} ({}) SELECT {} FROM {original}",
            columns.join(", "),
            values.join(", ")
        );
        planner.step(place::TABLES, risk, explanation, sql);
    }
    if is_autoincrement(old) && is_autoincrement(new) {
        keep_sequence(planner, new, &copy_name);
    }

    let explanation = format!("Eliminar la versión anterior de «{label}», ya copiada");
    let sql = format!("DROP TABLE {original}");
    planner.step(place::TABLES, Risk::Caution, explanation, sql);
    let explanation = format!("Dar a la copia el nombre «{label}»");
    let sql = format!("ALTER TABLE {target} RENAME TO {}", quote(&new.name.name));
    planner.step(place::TABLES, Risk::Safe, explanation, sql);
    create_indexes(planner, new, "Crear de nuevo");
}

/// What to insert and where it comes from, including the row number if nothing else keeps it.
fn copied_columns(planner: &Planner, old: &Table, new: &Table) -> (Vec<String>, Vec<String>) {
    let has_rowid = |t: &Table| !t.options.contains(&TableOption::WithoutRowid);
    let is_free = |name: &&str| {
        let mut columns = old.columns.iter().chain(&new.columns);
        !columns.any(|c| c.name.eq_ignore_ascii_case(name))
    };
    let rowid = ["rowid", "_rowid_", "oid"].into_iter().find(is_free);
    let rowid = rowid.filter(|_| has_rowid(old) && has_rowid(new));
    let alias = new.columns.iter().find(|c| is_rowid_alias(new, c));

    let (mut columns, mut values) = (Vec::new(), Vec::new());
    if let (Some(rowid), None) = (rowid, alias) {
        columns.push(rowid.to_string());
        values.push(rowid.to_string());
    }
    for column in new.columns.iter().filter(|c| c.generated.is_none()) {
        let is_alias = |alias: &Column| alias.id == column.id;
        if planner.old_column(column).is_some() {
            columns.push(quote(&column.name));
            values.push(quote(&column.name));
        } else if let (Some(rowid), true) = (rowid, alias.is_some_and(is_alias)) {
            columns.push(quote(&column.name));
            values.push(rowid.to_string());
        }
    }
    // Nothing in common: the rows remain, with their default values.
    if columns.is_empty() {
        if let Some(column) = new.columns.iter().find(|c| c.generated.is_none()) {
            columns.push(quote(&column.name));
            values.push(column.default.clone().unwrap_or_else(|| "NULL".to_string()));
        }
    }
    (columns, values)
}

fn is_autoincrement(table: &Table) -> bool {
    let mut identities = table.columns.iter().filter_map(|c| c.identity.as_ref());
    identities.any(|i| i.kind == IdentityKind::AutoIncrement)
}

/// `AUTOINCREMENT` never repeats a number, not even those of rows that no longer exist.
fn keep_sequence(planner: &mut Planner, table: &Table, copy: &str) {
    let sequence = format!("{}.sqlite_sequence", quote(&table.name.schema));
    let copy = string_literal(copy, Sqlite);
    let explanation = format!("Conservar la numeración de «{}»", table.name);
    let sql = format!("DELETE FROM {sequence} WHERE name = {copy}");
    planner.step(place::TABLES, Risk::Safe, explanation.clone(), sql);
    let sql = format!(
        "INSERT INTO {sequence} (name, seq) SELECT {copy}, seq FROM {sequence} WHERE name = {}",
        string_literal(&table.name.name, Sqlite)
    );
    planner.step(place::TABLES, Risk::Safe, explanation, sql);
}
