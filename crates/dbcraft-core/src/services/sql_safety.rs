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
    DropCascade,
    TruncateCascade,
    MergeDelete,
    ColumnType,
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
            StatementRisk::DropCascade => {
                "CASCADE elimina también lo que depende de ello, como vistas y claves foráneas."
            }
            StatementRisk::TruncateCascade => {
                "CASCADE vacía también las tablas que apuntan a esta."
            }
            StatementRisk::MergeDelete => {
                "Este MERGE borra todas las filas que cumplan su condición."
            }
            StatementRisk::ColumnType => {
                "Cambiar el tipo de una columna vuelve a escribir todos sus valores. Lo que no \
                 quepa en el nuevo, o lo que descarte su USING, se pierde."
            }
        }
    }
}

/// Classifies a single statement. It is a safety net against accidents, not a security boundary:
/// code hidden inside functions or `DO` blocks is not inspected.
pub fn assess_risk(sql: &str, engine: EngineKind) -> Option<StatementRisk> {
    use StatementRisk::{DropCascade, TruncateCascade};
    let mut risks = assess_risks(sql, engine).into_iter();
    // Those two only add detail for whoever shows them all.
    risks.find(|risk| !matches!(risk, DropCascade | TruncateCascade))
}

/// Every risk of a single statement, each one once. A `WITH` can have several.
pub fn assess_risks(sql: &str, engine: EngineKind) -> Vec<StatementRisk> {
    let tokens = tokenize_for(sql, engine);
    let Some(first) = tokens.first() else {
        return Vec::new();
    };
    let is = |t: &Token, word: &str| t.is_word(sql, word);

    if is(first, "EXPLAIN") && !tokens.iter().any(|t| is(t, "ANALYZE")) {
        return Vec::new();
    }
    let cascades = cascades(sql, &tokens);
    let mut risks = Vec::new();
    if is(first, "TRUNCATE") {
        risks.push(StatementRisk::Truncate);
        risks.extend(cascades.then_some(StatementRisk::TruncateCascade));
        return risks;
    }
    if is(first, "DROP") {
        risks.push(StatementRisk::Drop);
        risks.extend(cascades.then_some(StatementRisk::DropCascade));
        return risks;
    }
    if is(first, "ALTER") {
        let drops = drops_column(sql, &tokens);
        risks.extend(drops.then_some(StatementRisk::DropColumn));
        risks.extend(changes_type(sql, &tokens).then_some(StatementRisk::ColumnType));
        risks.extend(cascades.then_some(StatementRisk::DropCascade));
        return risks;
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
        let merges = is(token, "DELETE") && idx > 0 && is(&tokens[idx - 1], "THEN");
        let risk = if merges {
            StatementRisk::MergeDelete
        } else if starts_statement(sql, &tokens[..idx])
            && !has_where(sql, &tokens[idx + 1..], depth)
        {
            risk
        } else {
            continue;
        };
        if !risks.contains(&risk) {
            risks.push(risk);
        }
    }
    risks
}

/// `CASCADE` as an order. After `ON DELETE` or `ON UPDATE` it is only a rule for later.
fn cascades(sql: &str, tokens: &[Token]) -> bool {
    tokens.windows(2).any(|pair| {
        pair[1].is_word(sql, "CASCADE")
            && !pair[0].is_word(sql, "DELETE")
            && !pair[0].is_word(sql, "UPDATE")
    })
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
pub(crate) fn starts_statement(sql: &str, before: &[Token]) -> bool {
    match before.last() {
        None => true,
        Some(prev) if prev.is_symbol(sql, "(") || prev.is_symbol(sql, ")") => true,
        Some(_) if ends_search_or_cycle(sql, before) => true,
        Some(_) => before.iter().all(|t| {
            ["EXPLAIN", "ANALYZE", "VERBOSE"]
                .iter()
                .any(|w| t.is_word(sql, w))
        }),
    }
}

/// `WITH … SEARCH … SET a` and `WITH … CYCLE … USING b`: the statement comes next, with no
/// parenthesis in between.
fn ends_search_or_cycle(sql: &str, before: &[Token]) -> bool {
    let [rest @ .., order, name] = before else {
        return false;
    };
    let is = |t: &Token, word: &str| t.is_word(sql, word);
    name.kind != TokenKind::Symbol
        && (is(order, "SET") || is(order, "USING"))
        && rest.iter().any(|t| is(t, "SEARCH") || is(t, "CYCLE"))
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
        } else if depth == start_depth && token.is_word(sql, "RETURNING") {
            // What comes next can be called `where`.
            return false;
        }
    }
    false
}

fn drops_column(sql: &str, tokens: &[Token]) -> bool {
    let is = |i: usize, word: &str| tokens.get(i).is_some_and(|t| t.is_word(sql, word));
    // `ALTER a DROP DEFAULT`, `ALTER COLUMN a DROP NOT NULL`.
    let is_about_column =
        |i: usize| i > 2 && (is(i - 2, "ALTER") || (is(i - 2, "COLUMN") && is(i - 3, "ALTER")));
    is(1, "TABLE")
        && (2..tokens.len()).any(|i| {
            let is_name = |t: &Token| t.kind != TokenKind::Symbol;
            is(i, "DROP")
                && tokens.get(i + 1).is_some_and(is_name)
                && !is(i + 1, "CONSTRAINT")
                && !is_about_column(i)
        })
}

/// `ALTER [COLUMN] a [SET DATA] TYPE …`, also for the attribute of a type.
fn changes_type(sql: &str, tokens: &[Token]) -> bool {
    let is = |i: usize, word: &str| tokens.get(i).is_some_and(|t| t.is_word(sql, word));
    (2..tokens.len()).filter(|&i| is(i, "ALTER")).any(|i| {
        let name = i + 1 + usize::from(is(i + 1, "COLUMN") || is(i + 1, "ATTRIBUTE"));
        let next = name + 1 + 2 * usize::from(is(name + 1, "SET") && is(name + 2, "DATA"));
        is(next, "TYPE")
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
            ("DELETE FROM t RETURNING 1 AS where", DeleteWithoutWhere),
            (
                "UPDATE t SET a = 1 RETURNING b AS \"x\", c AS where",
                UpdateWithoutWhere,
            ),
            (
                "WITH RECURSIVE a(n) AS (SELECT 1) SEARCH DEPTH FIRST BY n SET ord DELETE FROM t",
                DeleteWithoutWhere,
            ),
            (
                "WITH RECURSIVE a(n) AS (SELECT 1) CYCLE n SET c USING \"p\" UPDATE t SET a = 1",
                UpdateWithoutWhere,
            ),
            (
                "MERGE INTO t USING u ON true WHEN MATCHED THEN DELETE",
                MergeDelete,
            ),
            (
                "WITH x AS (MERGE INTO t USING u ON true WHEN MATCHED AND t.a = 1 THEN DELETE \
                 RETURNING 1) TABLE x",
                MergeDelete,
            ),
            ("ALTER TABLE t ALTER COLUMN a TYPE int USING 0", ColumnType),
            (
                "ALTER TABLE s.t ADD b int, ALTER type SET DATA TYPE date",
                ColumnType,
            ),
            ("ALTER TYPE t ALTER ATTRIBUTE a TYPE int", ColumnType),
            ("ALTER TABLE t DROP expression", DropColumn),
            ("ALTER TABLE t ADD b int, DROP identity", DropColumn),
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
    fn every_risk_is_told_once() {
        use StatementRisk::*;
        for (sql, risks) in [
            (
                "WITH a AS (DELETE FROM t), b AS (DELETE FROM u) UPDATE v SET c = 1",
                vec![DeleteWithoutWhere, UpdateWithoutWhere],
            ),
            ("DROP TABLE t CASCADE", vec![Drop, DropCascade]),
            ("TRUNCATE t, u CASCADE", vec![Truncate, TruncateCascade]),
            (
                "ALTER TABLE t DROP c CASCADE",
                vec![DropColumn, DropCascade],
            ),
            ("ALTER TABLE t DROP CONSTRAINT c CASCADE", vec![DropCascade]),
            (
                "ALTER TABLE t ADD FOREIGN KEY (a) REFERENCES u ON DELETE CASCADE",
                vec![],
            ),
        ] {
            assert_eq!(assess_risks(sql, EngineKind::Postgres), risks, "{sql}");
        }
        let detail = "ALTER TABLE t DROP CONSTRAINT c CASCADE";
        assert_eq!(assess_risk(detail, EngineKind::Postgres), None);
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
            "ALTER TABLE t ALTER c DROP EXPRESSION, ALTER COLUMN d DROP DEFAULT",
            "ALTER TABLE t ALTER COLUMN type SET NOT NULL, ADD type text",
            "MERGE INTO t USING u ON true WHEN MATCHED THEN UPDATE SET a = 1",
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
