//! The tables whose rows change because the key that they point to does. SQLite itself says it
//! when it prepares the statement, as it has to know which foreign keys to follow.

use dbcraft_core::{tokenize_for, EngineKind};
use rusqlite::{Connection, Error};

use crate::replaced_rows::written_in;
use crate::side_effects::{Target, Verb};

/// To be asked to an empty copy that follows its foreign keys and has no triggers: what is not
/// written by the statement is by a key. An error is a statement that cannot be read there.
/// Needs the connection without an authorizer, and leaves it so.
pub(crate) fn changed_with(
    copy: &mut Connection,
    sql: &str,
    target: &Target,
) -> Result<Vec<String>, Error> {
    let may_change = match target.verb {
        Verb::DropTable => false,
        Verb::Insert => target.replaces || has_update(sql),
        Verb::Update | Verb::Delete => true,
    };
    if !may_change || !follows_changes(copy)? {
        return Ok(Vec::new());
    }
    let mut tables = written_in(copy, sql)?;
    tables.retain(|table| !table.eq_ignore_ascii_case(&target.table));
    Ok(tables)
}

/// `ON CONFLICT … DO UPDATE`. A name can pass for it, and then there is only more to look at.
fn has_update(sql: &str) -> bool {
    let tokens = tokenize_for(sql, EngineKind::Sqlite);
    tokens.iter().any(|t| t.is_word(sql, "UPDATE"))
}

/// Whether there is any key that does something when the one it points to changes.
fn follows_changes(conn: &Connection) -> Result<bool, Error> {
    let sql = "SELECT EXISTS (
                   SELECT 1 FROM sqlite_master t JOIN pragma_foreign_key_list(t.name) k
                   WHERE t.type = 'table' AND k.on_update IN ('CASCADE', 'SET NULL', 'SET DEFAULT'))";
    conn.query_row(sql, [], |row| row.get(0))
}
