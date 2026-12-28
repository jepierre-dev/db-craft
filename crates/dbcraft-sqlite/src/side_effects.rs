//! What a statement does beyond the table that it names, asked to SQLite itself.

use dbcraft_core::{tokenize_for, EngineKind, SideEffect, TokenKind};
use rusqlite::{Connection, Error, OptionalExtension};

/// The table that a change names, and what it can do with its rows.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Target {
    pub table: String,
    pub verb: Verb,
    /// `INSERT OR REPLACE`: whatever is in the way is deleted.
    pub replaces: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verb {
    Insert,
    Update,
    Delete,
    DropTable,
}

/// The verb of the statement and where it begins, skipping any name that a `WITH` gives a query.
/// A name in a `WITH` is followed by `(`, for its columns, or by `AS`; a real verb never is, so a
/// query called `replace`, `update` or `delete` is not mistaken for the verb.
fn verb_at(sql: &str) -> Option<(usize, Verb)> {
    let tokens = tokenize_for(sql, EngineKind::Sqlite);
    let is = |i: usize, word: &str| tokens.get(i).is_some_and(|t| t.is_word(sql, word));
    let is_sign = |i: usize, sign: &str| tokens.get(i).is_some_and(|t| t.is_symbol(sql, sign));
    // After a `WITH`, the statement is what comes outside its parentheses.
    let mut depth = 0i32;
    (0..tokens.len()).find_map(|i| {
        depth += i32::from(is_sign(i, "(")) - i32::from(is_sign(i, ")"));
        if depth > 0 {
            return None;
        }
        if is_sign(i + 1, "(") || is(i + 1, "AS") {
            return None;
        }
        let verb = match () {
            () if is(i, "INSERT") || is(i, "REPLACE") => Verb::Insert,
            () if is(i, "UPDATE") => Verb::Update,
            () if is(i, "DELETE") => Verb::Delete,
            () if i == 0 && is(0, "DROP") && is(1, "TABLE") => Verb::DropTable,
            () => return None,
        };
        Some((i, verb))
    })
}

pub(crate) fn writes_rows(sql: &str) -> bool {
    verb_at(sql).is_some_and(|(_, verb)| verb != Verb::DropTable)
}

/// A statement that replaces rows, whose table could not be read: its silent deletions cannot be
/// counted, so it must not be run with a number that looks complete.
pub(crate) fn replaces_unknown_table(sql: &str) -> bool {
    let tokens = tokenize_for(sql, EngineKind::Sqlite);
    let is = |i: usize, word: &str| tokens.get(i).is_some_and(|t| t.is_word(sql, word));
    let Some((at, _)) = verb_at(sql) else {
        return false;
    };
    let replaces = is(at, "REPLACE") || (is(at + 1, "OR") && is(at + 2, "REPLACE"));
    replaces && target(sql).is_none()
}

/// `None` for everything that neither writes rows nor drops a table.
pub(crate) fn target(sql: &str) -> Option<Target> {
    let tokens = tokenize_for(sql, EngineKind::Sqlite);
    let is = |i: usize, word: &str| tokens.get(i).is_some_and(|t| t.is_word(sql, word));
    let is_sign = |i: usize, sign: &str| tokens.get(i).is_some_and(|t| t.is_symbol(sql, sign));
    let (mut at, verb) = verb_at(sql)?;
    let mut replaces = is(at, "REPLACE");
    at += 1;
    if is(at, "OR") {
        replaces = is(at + 1, "REPLACE");
        at += 2;
    }
    while ["INTO", "FROM", "TABLE", "IF", "EXISTS"]
        .iter()
        .any(|w| is(at, w))
    {
        at += 1;
    }
    if is_sign(at + 1, ".") {
        at += 2;
    }
    let token = tokens.get(at)?;
    let text = token.text(sql);
    let table = match token.kind {
        TokenKind::Symbol => return None,
        TokenKind::Word => text.to_string(),
        _ => unquoted(text)?,
    };
    Some(Target {
        table,
        verb,
        replaces,
    })
}

fn unquoted(text: &str) -> Option<String> {
    let inside = text.get(1..text.len().checked_sub(1)?)?;
    let quote = text.chars().next()?;
    Some(match quote {
        '[' => inside.to_string(),
        _ => inside.replace(&format!("{quote}{quote}"), &quote.to_string()),
    })
}

/// Whether the table itself says `ON CONFLICT REPLACE`.
pub(crate) fn replaces_by_itself(conn: &Connection, table: &str) -> Result<bool, Error> {
    let sql = "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = ?1 COLLATE NOCASE";
    let found: Option<Option<String>> = conn.query_row(sql, [table], |r| r.get(0)).optional()?;
    let sql = found.flatten().unwrap_or_default();
    let tokens = tokenize_for(&sql, EngineKind::Sqlite);
    Ok(tokens
        .windows(2)
        .any(|t| t[0].is_word(&sql, "CONFLICT") && t[1].is_word(&sql, "REPLACE")))
}

pub(crate) fn count(conn: &Connection, table: &str) -> Result<u64, Error> {
    let sql = format!("SELECT count(*) FROM {}", quoted(table));
    let rows: i64 = conn.query_row(&sql, [], |row| row.get(0))?;
    Ok(u64::try_from(rows).unwrap_or(0))
}

pub(crate) fn has_rows(conn: &Connection, table: &str) -> Result<bool, Error> {
    let sql = format!("SELECT EXISTS (SELECT 1 FROM {})", quoted(table));
    conn.query_row(&sql, [], |row| row.get(0))
}

fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

struct ForeignKey {
    child: String,
    parent: String,
    deletes: bool,
}

/// Follows the foreign keys from `table`, as SQLite would when its rows are deleted.
pub(crate) fn of_deleting(
    conn: &Connection,
    statement: usize,
    table: &str,
) -> Result<SideEffect, Error> {
    let mut keys = conn.prepare(
        "SELECT t.name, k.\"table\", k.on_delete = 'CASCADE'
         FROM sqlite_master t JOIN pragma_foreign_key_list(t.name) k
         WHERE t.type = 'table' AND k.on_delete IN ('CASCADE', 'SET NULL', 'SET DEFAULT')
         ORDER BY t.name",
    )?;
    let keys = keys.query_map([], |row| {
        Ok(ForeignKey {
            child: row.get(0)?,
            parent: row.get(1)?,
            deletes: row.get(2)?,
        })
    })?;
    let keys = keys.collect::<Result<Vec<_>, _>>()?;

    let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    let has = |list: &[String], name: &str| list.iter().any(|t| same(t, name));
    let mut effect = SideEffect {
        statement,
        table: table.to_string(),
        deletes_in: Vec::new(),
        detaches_in: Vec::new(),
    };
    let mut left = vec![table.to_string()];
    while let Some(parent) = left.pop() {
        for key in keys.iter().filter(|key| same(&key.parent, &parent)) {
            if same(&key.child, table) || has(&effect.deletes_in, &key.child) {
                continue;
            }
            if key.deletes {
                effect.detaches_in.retain(|t| !same(t, &key.child));
                effect.deletes_in.push(key.child.clone());
                left.push(key.child.clone());
            } else if !has(&effect.detaches_in, &key.child) {
                effect.detaches_in.push(key.child.clone());
            }
        }
    }
    Ok(effect)
}

pub(crate) fn is_empty(effect: &SideEffect) -> bool {
    effect.deletes_in.is_empty() && effect.detaches_in.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_finds_the_table_however_it_is_written() {
        use Verb::*;
        for (sql, table, verb, replaces) in [
            ("INSERT INTO t VALUES (1)", "t", Insert, false),
            (
                "insert or replace into main.[a b] (x) SELECT 1",
                "a b",
                Insert,
                true,
            ),
            ("REPLACE INTO 'it''s' VALUES (1)", "it's", Insert, true),
            (
                "INSERT OR IGNORE INTO t VALUES (replace('a', 'b', 'c'))",
                "t",
                Insert,
                false,
            ),
            (
                "UPDATE OR REPLACE \"a\"\"b\" SET x = 1",
                "a\"b",
                Update,
                true,
            ),
            ("UPDATE t SET x = replace(x, 'a', 'b')", "t", Update, false),
            (
                "WITH d AS (SELECT * FROM u) DELETE FROM `main` . t WHERE a IN d",
                "t",
                Delete,
                false,
            ),
            ("DROP TABLE IF EXISTS \"main\".\"t\"", "t", DropTable, false),
            // A query in a `WITH` called like a verb is not the verb: the real one comes after.
            (
                "WITH replace(a) AS (SELECT 1) INSERT OR REPLACE INTO au SELECT 1 FROM replace",
                "au",
                Insert,
                true,
            ),
            (
                "WITH replace AS (SELECT 1) UPDATE OR REPLACE t SET x = 1",
                "t",
                Update,
                true,
            ),
            (
                "WITH \"update\"(a) AS (SELECT 1) DELETE FROM t WHERE a IN \"update\"",
                "t",
                Delete,
                false,
            ),
        ] {
            let expected = Target {
                table: table.to_string(),
                verb,
                replaces,
            };
            assert_eq!(target(sql), Some(expected), "{sql}");
        }
        for sql in [
            "CREATE TABLE t (a)",
            "DROP VIEW v",
            "ALTER TABLE t DROP COLUMN a",
            "",
            // Only a name, never a verb.
            "WITH replace AS (SELECT 1) SELECT * FROM replace",
            "WITH replace(a) AS (SELECT 1) SELECT * FROM replace",
        ] {
            assert_eq!(target(sql), None, "{sql}");
        }
    }

    #[test]
    fn a_replace_without_a_table_is_not_run() {
        // Recognised: it must be counted, not refused.
        for sql in [
            "REPLACE INTO t VALUES (1)",
            "INSERT OR REPLACE INTO t VALUES (1)",
            "WITH replace(a) AS (SELECT 1) INSERT OR REPLACE INTO au SELECT 1 FROM replace",
            "DELETE FROM t",
            "UPDATE t SET x = 1",
        ] {
            assert!(!replaces_unknown_table(sql), "{sql}");
        }
        // A replace whose table cannot be read: its silent deletions could not be counted.
        for sql in [
            "REPLACE INTO (SELECT 1) VALUES (1)",
            "INSERT OR REPLACE INTO (a) SELECT 1",
        ] {
            assert!(replaces_unknown_table(sql), "{sql}");
        }
    }

    #[test]
    fn it_follows_the_keys_to_the_end() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE a (id INTEGER PRIMARY KEY, up REFERENCES a ON DELETE CASCADE);
             CREATE TABLE b (id INTEGER PRIMARY KEY, a REFERENCES A ON DELETE CASCADE);
             CREATE TABLE c (id INTEGER PRIMARY KEY, b REFERENCES b ON DELETE CASCADE);
             CREATE TABLE d (c REFERENCES c ON DELETE SET NULL, a REFERENCES a);
             CREATE TABLE e (a REFERENCES a ON DELETE RESTRICT, d REFERENCES d ON UPDATE CASCADE);
             CREATE TABLE k (id UNIQUE ON CONFLICT REPLACE, x DEFAULT 'conflict replace');
             CREATE TABLE l (x DEFAULT 'on conflict replace');",
        )
        .unwrap();
        let effect = of_deleting(&conn, 3, "a").unwrap();
        assert_eq!((effect.statement, effect.table.as_str()), (3, "a"));
        assert_eq!(effect.deletes_in, ["b", "c"]);
        assert_eq!(effect.detaches_in, ["d"]);
        assert!(is_empty(&of_deleting(&conn, 0, "d").unwrap()));
        assert!(replaces_by_itself(&conn, "K").unwrap());
        assert!(!replaces_by_itself(&conn, "l").unwrap());
        assert!(!replaces_by_itself(&conn, "missing").unwrap());
    }
}
