//! Where a statement, or a trigger that it sets off, may delete rows by replacing them. SQLite
//! itself says in which tables they write, when it prepares the statement.

use std::sync::{Arc, Mutex, PoisonError};

use dbcraft_core::{tokenize_for, EngineKind};
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::{Connection, Error, OptionalExtension};

use crate::approved_write::{authorize, NO_AUTHORIZER};

/// A table with the rows it had.
pub(crate) struct Replaceable {
    pub schema: String,
    pub name: String,
    pub rows: u64,
    /// Something inserts in it, and not only changes what it has.
    pub gets_rows: bool,
    /// SQLite tells each row that enters or leaves. Not without `rowid`.
    pub is_announced: bool,
}

impl Replaceable {
    pub(crate) fn count(&self, conn: &Connection) -> Result<u64, Error> {
        count(conn, &self.schema, &self.name)
    }
}

#[derive(Default)]
struct Writes {
    /// Schema, table and whether rows are inserted.
    tables: Vec<(String, String, bool)>,
    /// Schema and name. Also the views that are in the way.
    triggers: Vec<String>,
}

impl Writes {
    fn note(&mut self, context: &AuthContext<'_>) {
        let (table, inserts) = match context.action {
            AuthAction::Insert { table_name } => (table_name, true),
            AuthAction::Update { table_name, .. } => (table_name, false),
            _ => return,
        };
        if let Some(name) = context.accessor {
            if !self.triggers.iter().any(|t| t == name) {
                self.triggers.push(name.to_string());
            }
        }
        let schema = context.database_name.unwrap_or("main");
        let known = self.tables.iter_mut();
        match known
            .into_iter()
            .find(|(s, t, _)| s == schema && t == table)
        {
            Some((.., gets_rows)) => *gets_rows |= inserts,
            None => self
                .tables
                .push((schema.to_string(), table.to_string(), inserts)),
        }
    }
}

/// Needs the connection without an authorizer, and leaves it so.
pub(crate) fn replaceable(conn: &mut Connection, sql: &str) -> Result<Vec<Replaceable>, Error> {
    let writes = writes(conn, sql)?;
    // A trigger inherits the `OR REPLACE` of whoever sets it off, and passes on its own.
    let mut anywhere = replaces(sql);
    for name in &writes.triggers {
        anywhere = anywhere || definition(conn, "trigger", name)?.is_some_and(|sql| replaces(&sql));
    }
    let mut out = Vec::new();
    for (schema, name, gets_rows) in writes.tables {
        let kind = "SELECT type, wr FROM pragma_table_list WHERE schema = ?1 AND name = ?2";
        let kind: Option<(String, bool)> = conn
            .query_row(kind, [&schema, &name], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?;
        // What is written through a view goes to other tables, which are here as well.
        let Some((kind, has_no_rowid)) = kind.filter(|(kind, _)| kind != "view") else {
            continue;
        };
        if anywhere || replaces_by_itself(conn, &name)? {
            out.push(Replaceable {
                rows: count(conn, &schema, &name)?,
                schema,
                name,
                gets_rows,
                is_announced: kind == "table" && !has_no_rowid,
            });
        }
    }
    Ok(out)
}

/// The tables where a statement inserts or changes rows, also through foreign keys.
pub(crate) fn written_in(conn: &mut Connection, sql: &str) -> Result<Vec<String>, Error> {
    let tables = writes(conn, sql)?.tables.into_iter();
    Ok(tables.map(|(_, table, _)| table).collect())
}

/// Prepares it, without running it, to hear where it writes.
fn writes(conn: &mut Connection, sql: &str) -> Result<Writes, Error> {
    let writes = Arc::new(Mutex::new(Writes::default()));
    let noted = Arc::clone(&writes);
    let listen = move |context: AuthContext<'_>| -> Authorization {
        let mut writes = noted.lock().unwrap_or_else(PoisonError::into_inner);
        writes.note(&context);
        authorize(context)
    };
    conn.authorizer(Some(listen))?;
    let prepared = conn.prepare(sql).map(drop);
    conn.authorizer(NO_AUTHORIZER)?;
    prepared?;
    let mut writes = writes.lock().unwrap_or_else(PoisonError::into_inner);
    Ok(std::mem::take(&mut *writes))
}

/// `REPLACE` as an order, and not the function `replace()`. A name can pass for it: then there is
/// only something more to count.
fn replaces(sql: &str) -> bool {
    let tokens = tokenize_for(sql, EngineKind::Sqlite);
    (0..tokens.len()).any(|i| {
        tokens[i].is_word(sql, "REPLACE")
            && !tokens.get(i + 1).is_some_and(|t| t.is_symbol(sql, "("))
    })
}

/// Whether the table itself says `ON CONFLICT REPLACE`.
pub(crate) fn replaces_by_itself(conn: &Connection, table: &str) -> Result<bool, Error> {
    let sql = definition(conn, "table", table)?.unwrap_or_default();
    let tokens = tokenize_for(&sql, EngineKind::Sqlite);
    Ok(tokens
        .windows(2)
        .any(|t| t[0].is_word(&sql, "CONFLICT") && t[1].is_word(&sql, "REPLACE")))
}

fn definition(conn: &Connection, kind: &str, name: &str) -> Result<Option<String>, Error> {
    // With the same name in both, both of them.
    let sql = "SELECT group_concat(sql, ' ; ') FROM (
                   SELECT type, name, sql FROM sqlite_master
                   UNION ALL SELECT type, name, sql FROM sqlite_temp_master)
               WHERE type = ?1 AND name = ?2 COLLATE NOCASE";
    conn.query_row(sql, [kind, name], |row| row.get(0))
}

fn count(conn: &Connection, schema: &str, table: &str) -> Result<u64, Error> {
    let quoted = |name: &str| format!("\"{}\"", name.replace('"', "\"\""));
    let sql = format!("SELECT count(*) FROM {}.{}", quoted(schema), quoted(table));
    let rows: i64 = conn.query_row(&sql, [], |row| row.get(0))?;
    Ok(u64::try_from(rows).unwrap_or(0))
}
