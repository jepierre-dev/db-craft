use crate::domain::EngineKind;
use crate::services::sql_lexer::tokenize_for;

/// A single SQL statement extracted from a multi-statement script, with byte offsets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqlStatement<'a> {
    pub sql: &'a str,
    pub start: usize,
    pub end: usize,
}

/// Splits a SQL script into individual non-empty statements. Semicolons inside strings,
/// quoted identifiers, comments and dollar-quoted bodies never split a statement.
pub fn split_statements(input: &str, engine: EngineKind) -> Vec<SqlStatement<'_>> {
    let mut statements = Vec::new();
    let mut stmt_start = 0;
    let mut has_code = false;

    for token in tokenize_for(input, engine) {
        if token.is_symbol(input, ";") {
            if has_code {
                statements.push(trimmed_statement(input, stmt_start, token.start));
            }
            stmt_start = token.end;
            has_code = false;
        } else {
            has_code = true;
        }
    }
    if has_code {
        statements.push(trimmed_statement(input, stmt_start, input.len()));
    }
    statements
}

/// Returns the SQL statement containing `cursor_byte_offset` (or the nearest preceding statement).
pub fn statement_at_offset(
    input: &str,
    cursor_byte_offset: usize,
    engine: EngineKind,
) -> Option<SqlStatement<'_>> {
    let stmts = split_statements(input, engine);
    if stmts.is_empty() {
        return None;
    }

    let clamped = cursor_byte_offset.min(input.len());

    if let Some(stmt) = stmts
        .iter()
        .find(|s| clamped >= s.start && clamped <= s.end)
    {
        return Some(stmt.clone());
    }

    if let Some(stmt) = stmts.iter().rev().find(|s| s.end <= clamped) {
        return Some(stmt.clone());
    }

    stmts.into_iter().next()
}

fn trimmed_statement(input: &str, raw_start: usize, raw_end: usize) -> SqlStatement<'_> {
    let slice = &input[raw_start..raw_end];
    let start = raw_start + (slice.len() - slice.trim_start().len());
    let end = start + slice.trim().len();
    SqlStatement {
        sql: &input[start..end],
        start,
        end,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_basic_statements_and_ignores_trailing_comments() {
        let sql = "SELECT 1; SELECT 2; -- trailing comment";
        let stmts = split_statements(sql, EngineKind::Postgres);
        assert_eq!(stmts.len(), 2);
        assert_eq!(stmts[0].sql, "SELECT 1");
        assert_eq!(stmts[1].sql, "SELECT 2");
    }

    #[test]
    fn respects_strings_and_comments_with_semicolons() {
        let sql = r#"
            -- comment; with semicolon
            SELECT 'hello; world' AS greeting, 'it''s; fine';
            /* block; /* nested; */ comment */
            SELECT 42;
        "#;
        let stmts = split_statements(sql, EngineKind::Postgres);
        assert_eq!(stmts.len(), 2);
        assert!(stmts[0].sql.contains("'hello; world'"));
        assert!(stmts[1].sql.ends_with("SELECT 42"));
    }

    #[test]
    fn splits_where_the_engine_that_runs_it_does() {
        use EngineKind::{Postgres, Sqlite};
        let texts = |sql, engine| -> Vec<String> {
            let found = split_statements(sql, engine);
            found.iter().map(|s| s.sql.to_string()).collect()
        };
        let sql = "SELECT 1 -- a\r; DROP TABLE t";
        assert_eq!(texts(sql, Postgres), ["SELECT 1 -- a", "DROP TABLE t"]);
        assert_eq!(texts(sql, Sqlite), [sql]);
        let sql = "SELECT 1 /* /* */; DROP TABLE t -- */";
        assert_eq!(
            texts(sql, Sqlite),
            ["SELECT 1 /* /* */", "DROP TABLE t -- */"]
        );
        assert_eq!(texts(sql, Postgres), [sql]);
        assert_eq!(texts("-- a\rDROP TABLE t", Postgres).len(), 1);
    }

    #[test]
    fn respects_postgres_dollar_quoting() {
        let sql = r#"
            CREATE FUNCTION foo() RETURNS void AS $fn$
            BEGIN
                PERFORM 1;
                PERFORM 2;
            END;
            $fn$ LANGUAGE plpgsql;
            SELECT foo();
        "#;
        let stmts = split_statements(sql, EngineKind::Postgres);
        assert_eq!(stmts.len(), 2);
        assert!(stmts[0].sql.starts_with("CREATE FUNCTION"));
        assert_eq!(stmts[1].sql, "SELECT foo()");
    }

    #[test]
    fn finds_statement_at_cursor_offset() {
        let sql = "SELECT 1;\nSELECT 2;\nSELECT 3;";
        let second_pos = sql.find("SELECT 2").unwrap() + 3;
        let stmt = statement_at_offset(sql, second_pos, EngineKind::Postgres).unwrap();
        assert_eq!(stmt.sql, "SELECT 2");
    }

    #[test]
    fn cursor_on_first_statement_never_selects_a_later_one() {
        let sql = "SELECT * FROM users;\n\nDELETE FROM users;";
        for offset in 0..=sql.find(';').unwrap() + 1 {
            assert_eq!(
                statement_at_offset(sql, offset, EngineKind::Postgres)
                    .unwrap()
                    .sql,
                "SELECT * FROM users"
            );
        }
    }

    #[test]
    fn escape_string_with_semicolon_is_not_split() {
        let sql = r"SELECT E'it\'s; DELETE FROM users; --';";
        assert_eq!(split_statements(sql, EngineKind::Postgres).len(), 1);
    }
}
