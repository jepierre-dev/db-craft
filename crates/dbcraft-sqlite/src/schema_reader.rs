use std::collections::HashMap;

use dbcraft_core::domain::schema::{
    ConstraintKind, ObjectId, OpaqueKind, OpaqueObject, QualifiedName, SchemaModel, Table,
};
use dbcraft_core::{DbError, EngineKind};
use rusqlite::Connection;

use crate::ddl_parser::{parse_index, parse_table, qualify_definition};
use crate::introspection::quote_ident;
use crate::session::map_sqlite_err;

/// Reads every attached database. SQLite only exposes most of the structure as the original
/// `CREATE` text, so that is what gets parsed: two queries per database, whatever its size.
/// Temporary objects are skipped because they belong to the session, not to the schema.
pub(crate) fn read_schema(conn: &Connection) -> Result<SchemaModel, DbError> {
    let mut model = SchemaModel::empty(EngineKind::Sqlite);
    for schema in database_names(conn)? {
        read_database(conn, &schema, &mut model).map_err(map_sqlite_err)?;
    }
    resolve_references(&mut model);
    Ok(model)
}

/// SQLite counts the changes made to the schema of each file, whoever makes them.
pub(crate) fn schema_version(conn: &Connection) -> Result<Option<String>, DbError> {
    // Undoing a transaction also takes the count back, and it could then repeat.
    if !conn.is_autocommit() {
        return Ok(None);
    }
    let read = || -> Result<Option<String>, rusqlite::Error> {
        let mut stmt = conn.prepare(
            "SELECT name, coalesce(file, '') FROM pragma_database_list WHERE name <> 'temp'",
        )?;
        let databases = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        let databases = databases.collect::<Result<Vec<(String, String)>, _>>()?;
        let mut version = String::new();
        for (name, file) in databases {
            // One in memory may be detached and replaced by another with the same count.
            if name != "main" && file.is_empty() {
                return Ok(None);
            }
            let sql = format!("PRAGMA {}.schema_version", quote_ident(&name));
            let count: i64 = conn.query_row(&sql, [], |row| row.get(0))?;
            version.push_str(&format!("{name}\0{file}\0{count}\0"));
        }
        Ok(Some(version))
    };
    read().map_err(map_sqlite_err)
}

fn database_names(conn: &Connection) -> Result<Vec<String>, DbError> {
    let mut stmt = conn
        .prepare("SELECT name FROM pragma_database_list WHERE name <> 'temp' ORDER BY seq")
        .map_err(map_sqlite_err)?;
    let names = stmt
        .query_map([], |row| row.get(0))
        .map_err(map_sqlite_err)?;
    names.collect::<Result<_, _>>().map_err(map_sqlite_err)
}

struct MasterRow {
    kind: String,
    name: String,
    table: String,
    sql: String,
}

fn read_database(
    conn: &Connection,
    schema: &str,
    model: &mut SchemaModel,
) -> Result<(), rusqlite::Error> {
    let shadow = shadow_tables(conn, schema)?;
    let real_columns = column_names(conn, schema)?;
    let first_table = model.tables.len();
    let mut table_index = HashMap::new();
    let mut pending_indexes = Vec::new();

    for row in master_rows(conn, schema)? {
        if shadow.contains(&row.table) {
            continue;
        }
        match row.kind.as_str() {
            "table" => {
                let columns = real_columns.get(&row.name).map_or(&[][..], Vec::as_slice);
                match parse_table(schema, &row.name, &row.sql).filter(|t| same_columns(t, columns))
                {
                    Some(table) => {
                        table_index.insert(row.name.clone(), model.tables.len());
                        model.tables.push(table);
                    }
                    None => model.opaque.push(opaque(schema, table_kind(&row.sql), row)),
                }
            }
            "index" => pending_indexes.push(row),
            "view" => model.opaque.push(opaque(schema, OpaqueKind::View, row)),
            "trigger" => model.opaque.push(opaque(schema, OpaqueKind::Trigger, row)),
            other => {
                let kind = OpaqueKind::Other(other.to_string());
                model.opaque.push(opaque(schema, kind, row));
            }
        }
    }

    for row in pending_indexes {
        let parsed = parse_index(schema, &row.name, &row.sql);
        match (parsed, table_index.get(&row.table)) {
            (Some(index), Some(&position)) => model.tables[position].indexes.push(index),
            _ => model.opaque.push(opaque(schema, OpaqueKind::Index, row)),
        }
    }
    for table in &mut model.tables[first_table..] {
        use_declared_case(table);
    }
    Ok(())
}

fn master_rows(conn: &Connection, schema: &str) -> Result<Vec<MasterRow>, rusqlite::Error> {
    // Rows without SQL are the automatic indexes of primary keys and unique constraints.
    let mut stmt = conn.prepare(&format!(
        "SELECT type, name, tbl_name, sql FROM {}.sqlite_master \
         WHERE sql IS NOT NULL AND substr(lower(name), 1, 7) <> 'sqlite_' ORDER BY name, type",
        quote_ident(schema)
    ))?;
    let rows = stmt.query_map([], |row| {
        Ok(MasterRow {
            kind: row.get(0)?,
            name: row.get(1)?,
            table: row.get(2)?,
            sql: row.get(3)?,
        })
    })?;
    rows.collect()
}

/// Internal storage of virtual tables: creating the virtual table creates them too.
fn shadow_tables(conn: &Connection, schema: &str) -> Result<Vec<String>, rusqlite::Error> {
    let mut stmt =
        conn.prepare("SELECT name FROM pragma_table_list WHERE type = 'shadow' AND schema = ?1")?;
    let names = stmt.query_map([schema], |row| row.get(0))?;
    names.collect()
}

/// The columns SQLite itself sees, to detect any `CREATE TABLE` the parser misunderstood.
fn column_names(
    conn: &Connection,
    schema: &str,
) -> Result<HashMap<String, Vec<String>>, rusqlite::Error> {
    let mut stmt = conn.prepare(&format!(
        "SELECT m.name, c.name FROM {}.sqlite_master m \
         JOIN pragma_table_xinfo(m.name, ?1) c \
         WHERE m.type = 'table' AND m.sql NOT LIKE 'CREATE VIRTUAL%' ORDER BY m.name, c.cid",
        quote_ident(schema)
    ))?;
    let mut rows = stmt.query([schema])?;
    let mut columns: HashMap<String, Vec<String>> = HashMap::new();
    while let Some(row) = rows.next()? {
        columns.entry(row.get(0)?).or_default().push(row.get(1)?);
    }
    Ok(columns)
}

fn same_columns(table: &Table, expected: &[String]) -> bool {
    table.columns.iter().map(|c| &c.name).eq(expected)
}

fn table_kind(sql: &str) -> OpaqueKind {
    let words = dbcraft_core::services::leading_keywords(sql, EngineKind::Sqlite);
    if words.get(1).is_some_and(|w| w == "VIRTUAL") {
        OpaqueKind::VirtualTable
    } else {
        OpaqueKind::Table
    }
}

fn opaque(schema: &str, kind: OpaqueKind, row: MasterRow) -> OpaqueObject {
    let has_parent = matches!(kind, OpaqueKind::Trigger | OpaqueKind::Index);
    OpaqueObject {
        id: ObjectId::from_name(&format!("{schema}.{}:{}", row.kind, row.name)),
        name: QualifiedName::new(schema, row.name),
        parent: has_parent.then(|| QualifiedName::new(schema, row.table)),
        definition: Some(qualify_definition(&row.sql, schema)),
        kind,
    }
}

/// SQLite names ignore case, so `PRIMARY KEY (ID)` may refer to the column `id`.
fn use_declared_case(table: &mut Table) {
    use dbcraft_core::domain::schema::IndexKey;

    let names: Vec<String> = table.columns.iter().map(|c| c.name.clone()).collect();
    for constraint in &mut table.constraints {
        match &mut constraint.kind {
            ConstraintKind::PrimaryKey { columns } | ConstraintKind::Unique { columns } => {
                columns.iter_mut().for_each(|c| match_case(c, &names));
            }
            ConstraintKind::ForeignKey(fk) => {
                fk.columns.iter_mut().for_each(|c| match_case(c, &names));
            }
            ConstraintKind::Check { .. } => {}
        }
    }
    for part in table.indexes.iter_mut().flat_map(|i| &mut i.parts) {
        if let IndexKey::Column(name) = &mut part.key {
            match_case(name, &names);
        }
    }
}

fn match_case(name: &mut String, declared: &[String]) {
    if let Some(real) = declared.iter().find(|d| d.eq_ignore_ascii_case(name)) {
        name.clone_from(real);
    }
}

/// Completes `REFERENCES parent` without columns, which means the parent's primary key.
fn resolve_references(model: &mut SchemaModel) {
    let key = |name: &QualifiedName| (name.schema.clone(), name.name.to_ascii_lowercase());
    let targets: HashMap<_, _> = model
        .tables
        .iter()
        .map(|t| {
            let columns: Vec<String> = t.columns.iter().map(|c| c.name.clone()).collect();
            let primary = t.primary_key().unwrap_or_default().to_vec();
            (key(&t.name), (t.name.clone(), columns, primary))
        })
        .collect();

    for constraint in model.tables.iter_mut().flat_map(|t| &mut t.constraints) {
        let ConstraintKind::ForeignKey(fk) = &mut constraint.kind else {
            continue;
        };
        let Some((name, columns, primary)) = targets.get(&key(&fk.referenced_table)) else {
            continue;
        };
        fk.referenced_table = name.clone();
        if fk.referenced_columns.is_empty() {
            fk.referenced_columns.clone_from(primary);
        }
        for column in &mut fk.referenced_columns {
            match_case(column, columns);
        }
    }
}
