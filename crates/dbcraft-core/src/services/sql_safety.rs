use crate::domain::EngineKind;
use crate::services::sql_lexer::{tokenize_for, Token, TokenKind};
use crate::services::sql_splitter::split_statements;

/// Statement shapes that destroy data in bulk and deserve a confirmation before running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatementRisk {
    DeleteWithoutWhere,
    UpdateWithoutWhere,
    Truncate,
    Drop,
    DropColumn,
}

impl StatementRisk {
    /// User-facing explanation of what would happen.
    pub fn description(self) -> &'static str {
        match self {
            StatementRisk::DeleteWithoutWhere => {
                "Este DELETE no tiene WHERE: borrará todas las filas de la tabla."
            }
            StatementRisk::UpdateWithoutWhere => {
                "Este UPDATE no tiene WHERE: modificará todas las filas de la tabla."
            }
            StatementRisk::Truncate => "TRUNCATE vacía la tabla completa.",
            StatementRisk::Drop => "DROP elimina el objeto y todo lo que contiene.",
            StatementRisk::DropColumn => "Eliminar una columna borra sus datos en todas las filas.",
        }
    }
}

/// Classifies a single statement. It is a safety net against accidents, not a security boundary:
/// code hidden inside functions or `DO` blocks is not inspected.
pub fn assess_risk(sql: &str, engine: EngineKind) -> Option<StatementRisk> {
    let tokens = tokenize_for(sql, engine);
    let first = tokens.first()?;
    let is = |t: &Token, word: &str| t.is_word(sql, word);

    if is(first, "EXPLAIN") && !tokens.iter().any(|t| is(t, "ANALYZE")) {
        return None;
    }
    if is(first, "TRUNCATE") {
        return Some(StatementRisk::Truncate);
    }
    if is(first, "DROP") {
        return Some(StatementRisk::Drop);
    }
    if is(first, "ALTER") {
        return drops_column(sql, &tokens).then_some(StatementRisk::DropColumn);
    }

    let mut depth = 0i32;
    for (idx, token) in tokens.iter().enumerate() {
        if token.is_symbol(sql, "(") {
            depth += 1;
        } else if token.is_symbol(sql, ")") {
            depth -= 1;
        }
        let risk = if is(token, "DELETE") {
            StatementRisk::DeleteWithoutWhere
        } else if is(token, "UPDATE") {
            StatementRisk::UpdateWithoutWhere
        } else {
            continue;
        };
        if starts_statement(sql, &tokens[..idx]) && !has_where(sql, &tokens[idx + 1..], depth) {
            return Some(risk);
        }
    }
    None
}

/// True when a statement tries to lift the read-only mode of its own PostgreSQL session.
pub fn escapes_read_only(sql: &str) -> bool {
    if sql.to_ascii_lowercase().contains("transaction_read_only") {
        return true;
    }
    let tokens = tokenize_for(sql, EngineKind::Postgres);
    let word_at = |i: usize, w: &str| tokens.get(i).is_some_and(|t| t.is_word(sql, w));
    if (word_at(0, "RESET") || word_at(0, "DISCARD")) && word_at(1, "ALL") {
        return true;
    }
    (word_at(0, "BEGIN") || word_at(0, "START") || word_at(0, "SET"))
        && (1..tokens.len()).any(|i| word_at(i, "READ") && word_at(i + 1, "WRITE"))
}

/// Whether some statement of the text writes or changes structure. It only explains why something
/// was rejected: what a function does inside cannot be seen here.
pub fn tries_to_write(sql: &str, engine: EngineKind) -> bool {
    const ALWAYS: &[&str] = &[
        "ALTER", "CREATE", "DROP", "GRANT", "REINDEX", "REPLACE", "REVOKE", "TRUNCATE", "VACUUM",
    ];
    const ROWS: &[&str] = &["DELETE", "INSERT", "MERGE", "UPDATE"];
    split_statements(sql, engine).iter().any(|statement| {
        let sql = statement.sql;
        let tokens = tokenize_for(sql, engine);
        let is_any = |t: &Token, words: &[&str]| words.iter().any(|w| t.is_word(sql, w));
        let Some(first) = tokens.first() else {
            return false;
        };
        let selects = is_any(first, &["SELECT", "WITH"]);
        is_any(first, ALWAYS)
            || tokens.iter().enumerate().any(|(i, t)| {
                (is_any(t, ROWS) && starts_statement(sql, &tokens[..i]))
                    || (selects && is_any(t, &["INTO"]))
            })
    })
}

/// `DELETE`/`UPDATE` only count at a statement position, which rules out `FOR UPDATE`,
/// `ON DELETE CASCADE`, `DO UPDATE SET`, `GRANT DELETE`, trigger events, etc.
fn starts_statement(sql: &str, before: &[Token]) -> bool {
    match before.last() {
        None => true,
        Some(prev) if prev.is_symbol(sql, "(") || prev.is_symbol(sql, ")") => true,
        Some(_) => before.iter().all(|t| {
            ["EXPLAIN", "ANALYZE", "VERBOSE"]
                .iter()
                .any(|w| t.is_word(sql, w))
        }),
    }
}

fn has_where(sql: &str, rest: &[Token], start_depth: i32) -> bool {
    let mut depth = start_depth;
    for token in rest {
        if token.is_symbol(sql, "(") {
            depth += 1;
        } else if token.is_symbol(sql, ")") {
            depth -= 1;
            if depth < start_depth {
                return false;
            }
        } else if depth == start_depth && token.is_word(sql, "WHERE") {
            return true;
        }
    }
    false
}

fn drops_column(sql: &str, tokens: &[Token]) -> bool {
    const HARMLESS: &[&str] = &["NOT", "DEFAULT", "CONSTRAINT", "EXPRESSION", "IDENTITY"];
    tokens.get(1).is_some_and(|t| t.is_word(sql, "TABLE"))
        && tokens.windows(2).any(|pair| {
            pair[0].is_word(sql, "DROP")
                && pair[1].kind != TokenKind::Symbol
                && !HARMLESS.iter().any(|w| pair[1].is_word(sql, w))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writing_is_told_apart_from_reading() {
        for sql in [
            "delete from t",
            "/* SELECT */ INSERT INTO t VALUES (1) RETURNING id",
            "WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d",
            "WITH a AS (SELECT 1) UPDATE t SET a = 1",
            "EXPLAIN ANALYZE DELETE FROM t",
            "SELECT 1; DROP TABLE t",
            "SELECT * INTO u FROM t",
        ] {
            assert!(tries_to_write(sql, EngineKind::Postgres), "{sql}");
        }
        for sql in [
            "SELECT * FROM t FOR UPDATE",
            "SELECT 'DELETE FROM t', \"drop\" FROM t -- DROP TABLE t",
            "SELECT replace(a, 'x', 'y'), t.update FROM t",
            "SELEC 1",
            "EXPLAIN SELECT 1",
            "",
        ] {
            assert!(!tries_to_write(sql, EngineKind::Postgres), "{sql}");
        }
    }

    #[test]
    fn flags_bulk_destruction() {
        use StatementRisk::*;
        for (sql, risk) in [
            ("DELETE FROM users", DeleteWithoutWhere),
            ("-- limpia\ndelete from users;", DeleteWithoutWhere),
            ("UPDATE t SET a = 'x WHERE y'", UpdateWithoutWhere),
            (
                "DELETE FROM t RETURNING (SELECT 1 WHERE true)",
                DeleteWithoutWhere,
            ),
            (
                "WITH x AS (SELECT 1) UPDATE t SET a = 1",
                UpdateWithoutWhere,
            ),
            (
                "WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d WHERE id = 1",
                DeleteWithoutWhere,
            ),
            ("EXPLAIN ANALYZE DELETE FROM t", DeleteWithoutWhere),
            ("TRUNCATE users", Truncate),
            ("drop table users", Drop),
            ("ALTER TABLE t DROP COLUMN c", DropColumn),
            ("ALTER TABLE t DROP \"c\"", DropColumn),
        ] {
            assert_eq!(assess_risk(sql, EngineKind::Postgres), Some(risk), "{sql}");
        }
    }

    #[test]
    fn what_only_one_engine_takes_for_a_comment_is_not_hidden() {
        use EngineKind::{Postgres, Sqlite};
        use StatementRisk::*;
        for (sql, engine, risk) in [
            (
                "WITH x AS (SELECT 1) -- a\rDELETE FROM t",
                Postgres,
                DeleteWithoutWhere,
            ),
            ("ALTER TABLE t -- a\rDROP COLUMN b", Postgres, DropColumn),
            (
                "EXPLAIN (-- a\rANALYZE) DELETE FROM t",
                Postgres,
                DeleteWithoutWhere,
            ),
            (
                "DELETE FROM t -- a\rWHERE b = 1",
                Sqlite,
                DeleteWithoutWhere,
            ),
            (
                "WITH x AS (SELECT 1) /* /* */ DELETE FROM t -- */",
                Sqlite,
                DeleteWithoutWhere,
            ),
            (
                "DELETE FROM t /* /* */ -- */ WHERE b = 1",
                Sqlite,
                DeleteWithoutWhere,
            ),
            (
                "DELETE FROM t /* /* */ WHERE b = 1 */",
                Postgres,
                DeleteWithoutWhere,
            ),
            (
                "WITH [a'b] AS (SELECT 1) DELETE FROM t --'",
                Sqlite,
                DeleteWithoutWhere,
            ),
            (
                "WITH `a'b` AS (SELECT 1) DELETE FROM t --'",
                Sqlite,
                DeleteWithoutWhere,
            ),
            (
                "DELETE FROM t -- a\0\nWHERE b = 1",
                Sqlite,
                DeleteWithoutWhere,
            ),
            ("\u{feff}UPDATE t SET a = 1", Sqlite, UpdateWithoutWhere),
            ("ALTER TABLE t DROP [c]", Sqlite, DropColumn),
            (
                "WITH a AS (SELECT E'a'\n'\\'') DELETE FROM t --'",
                Postgres,
                DeleteWithoutWhere,
            ),
        ] {
            assert_eq!(assess_risk(sql, engine), Some(risk), "{engine}: {sql:?}");
            assert!(risk == DropColumn || tries_to_write(sql, engine), "{sql:?}");
            let other = if engine == Postgres { Sqlite } else { Postgres };
            assert_eq!(assess_risk(sql, other), None, "{other}: {sql:?}");
        }
    }

    #[test]
    fn stays_quiet_on_ordinary_statements() {
        for sql in [
            "",
            "SELECT * FROM t",
            "SELECT * FROM t FOR UPDATE",
            "DELETE FROM t WHERE id = 1",
            "UPDATE t SET a = (SELECT max(b) FROM c) WHERE id = 1",
            "EXPLAIN DELETE FROM t",
            "INSERT INTO t VALUES (1) ON CONFLICT (id) DO UPDATE SET a = 1",
            "CREATE TABLE t (a int REFERENCES b(id) ON DELETE CASCADE)",
            "GRANT DELETE ON t TO app",
            "ALTER TABLE t ALTER COLUMN c DROP NOT NULL",
            "SELECT 'DELETE FROM users'",
        ] {
            assert_eq!(assess_risk(sql, EngineKind::Postgres), None, "{sql}");
        }
    }

    #[test]
    fn detects_attempts_to_leave_read_only_mode() {
        for sql in [
            "SET default_transaction_read_only = off",
            "SELECT set_config('default_transaction_read_only', 'off', false)",
            "/* x */ BEGIN READ WRITE",
            "BEGIN -- x\rREAD WRITE",
            "RESET -- x\rALL",
            "SET TRANSACTION READ WRITE",
            "START TRANSACTION ISOLATION LEVEL SERIALIZABLE READ WRITE",
            "RESET ALL",
            "DISCARD ALL",
        ] {
            assert!(escapes_read_only(sql), "{sql}");
        }
        for sql in ["BEGIN", "SET search_path = app", "SELECT 'read write'"] {
            assert!(!escapes_read_only(sql), "{sql}");
        }
    }
}
