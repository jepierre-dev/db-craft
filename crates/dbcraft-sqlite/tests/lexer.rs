//! The shared lexer against the engine: what SQLite runs is what the warnings have read.
use dbcraft_core::{
    assess_risk, review_write, split_statements, tokenize_for, tries_to_write, ConnectionConfig,
    DatabaseDriver, DatabaseSession, DbError, EngineKind, ExecutionOutcome, QueryOptions,
    RefusalReason, ResultSet, TokenKind,
};
use dbcraft_sqlite::SqliteDriver;

const ENGINE: EngineKind = EngineKind::Sqlite;

async fn open() -> Box<dyn DatabaseSession> {
    let config = ConnectionConfig::sqlite_memory("lexer");
    SqliteDriver::new().open_session(&config).await.unwrap()
}

async fn run(session: &mut dyn DatabaseSession, sql: &str) -> Result<ExecutionOutcome, DbError> {
    session.execute(sql, QueryOptions::default()).await
}

async fn rows(session: &mut dyn DatabaseSession, sql: &str) -> ResultSet {
    match run(session, sql).await {
        Ok(ExecutionOutcome::Rows(rows)) => rows,
        other => panic!("{sql:?}: {other:?}"),
    }
}

#[tokio::test]
async fn nothing_that_empties_a_table_goes_without_a_warning() {
    for sql in [
        "WITH x AS (SELECT 1) /* /* */ DELETE FROM t -- */",
        "DELETE FROM t /* /* */ -- */ WHERE a = 1",
        "WITH [a'b] AS (SELECT 1) DELETE FROM t --'",
        "WITH `a'b` AS (SELECT 1) DELETE FROM t --'",
        "WITH x AS (SELECT 'a\\' AS e) DELETE FROM t --'",
        "\u{feff}DELETE FROM t",
        "/**/ \u{b}DELETE FROM t",
        "DELETE FROM t -- a\rWHERE a = 1",
        "DELETE FROM t -- a\0\nWHERE a = 1",
        "DELETE FROM [t] /*/ WHERE a = 1 */",
    ] {
        let mut session = open().await;
        let s = session.as_mut();
        run(s, "CREATE TABLE t (a)").await.unwrap();
        run(s, "INSERT INTO t VALUES (1), (2)").await.unwrap();

        let statements = split_statements(sql, ENGINE);
        assert_eq!(statements.len(), 1, "{sql:?}");
        assert!(assess_risk(statements[0].sql, ENGINE).is_some(), "{sql:?}");
        assert!(tries_to_write(sql, ENGINE), "{sql:?}");
        // It is the engine that really does it.
        run(s, statements[0].sql).await.unwrap();
        assert_eq!(rows(s, "SELECT * FROM t").await.rows.len(), 0, "{sql:?}");
    }
}

#[tokio::test]
async fn statements_end_where_the_engine_ends_them() {
    for (sql, count) in [
        ("SELECT 1 /* /* */; SELECT 2 -- */", 2),
        ("SELECT 1 AS [a'b]; SELECT 2 --'", 2),
        ("SELECT 1 AS `a'b`; SELECT 2 --'", 2),
        ("SELECT 1 AS [a;b]", 1),
        ("SELECT 1 -- a\r; SELECT 2", 1),
        ("SELECT 1 \0; SELECT 2", 1),
    ] {
        let mut session = open().await;
        let statements = split_statements(sql, ENGINE);
        assert_eq!(statements.len(), count, "{sql:?}");
        for statement in statements {
            rows(session.as_mut(), statement.sql).await;
        }
        // The driver refuses the text as a whole exactly when there is more than one.
        let whole = run(session.as_mut(), sql).await;
        assert_eq!(whole.is_ok(), count == 1, "{sql:?}");
    }
}

/// Joins pieces at random. Whenever the engine accepts the result, both must see the same columns.
#[tokio::test]
async fn both_see_the_same_columns_in_any_text() {
    const PIECES: [&str; 34] = [
        "1", "1", "2", ",", ",", ", 3", " AS ", " AS a", " ", " ", "\n", "\n", "\r", "\u{b}", "'",
        "'", "'x'", "''", "\"", "\"", "`", "[", "]", "--", "--", "/*", "*/", "/", "\\", "E", "$a$",
        "+", "\u{feff}", "\0",
    ];
    let mut session = open().await;
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let mut accepted = 0;
    for _ in 0..60_000 {
        let mut sql = "SELECT 1".to_string();
        for _ in 0..4 + seed % 9 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            sql.push_str(PIECES[(seed >> 20) as usize % PIECES.len()]);
        }
        let Ok(ExecutionOutcome::Rows(found)) = run(session.as_mut(), &sql).await else {
            continue;
        };
        accepted += 1;
        let tokens = tokenize_for(&sql, ENGINE);
        let commas = tokens.iter().filter(|t| t.is_symbol(&sql, ","));
        assert_eq!(found.columns.len(), commas.count() + 1, "{sql:?}");
        assert!(tokens
            .iter()
            .all(|t| t.kind != TokenKind::Symbol || t.text(&sql) != "\\"));
    }
    assert!(accepted > 1_000, "{accepted}");
}

/// What the review of a proposal admits has to fit in the transaction that DB Craft opens.
#[tokio::test]
async fn what_the_review_admits_runs_in_one_transaction() {
    const SCRIPT: &str = "
        CREATE TABLE t (id INTEGER PRIMARY KEY, [a'b] TEXT);
        CREATE UNIQUE INDEX i ON t (`a'b`);
        CREATE VIEW v AS SELECT * FROM t;
        INSERT OR REPLACE INTO t VALUES (1, 'x''; y') RETURNING id;
        WITH x AS (SELECT 1 AS id) UPDATE t SET [a'b] = 'z' WHERE id IN (SELECT id FROM x);
        ALTER TABLE t ADD COLUMN c;
        ALTER TABLE t DROP COLUMN [c];
        DELETE FROM t;
        DROP VIEW v; DROP TABLE t";
    let mut session = open().await;
    let s = session.as_mut();
    run(s, "BEGIN").await.unwrap();
    let review = review_write(SCRIPT, ENGINE).unwrap();
    assert_eq!(review.statements.len(), 10);
    for statement in review.statements {
        let sql = &SCRIPT[statement.range];
        run(s, sql).await.unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
    run(s, "ROLLBACK").await.unwrap();
}

/// Why `ON CONFLICT ROLLBACK` is refused: what comes next would run on its own.
#[tokio::test]
async fn a_conflict_can_end_the_transaction() {
    let mut session = open().await;
    let s = session.as_mut();
    run(s, "CREATE TABLE t (a UNIQUE)").await.unwrap();
    run(s, "BEGIN").await.unwrap();
    run(s, "INSERT INTO t VALUES (1)").await.unwrap();
    let sql = "INSERT OR ROLLBACK INTO t VALUES (1)";
    assert!(run(s, sql).await.is_err());
    assert!(run(s, "COMMIT").await.is_err(), "there is no transaction");
    let refusal = review_write(sql, ENGINE).unwrap_err();
    assert_eq!(refusal.reason, RefusalReason::Transaction);
}
