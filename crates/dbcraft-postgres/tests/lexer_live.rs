//! The shared lexer against the server: what PostgreSQL runs is what the warnings have read.
//! Ignored by default, like the rest of the live tests: see `live.rs`.
use dbcraft_core::{
    assess_risk, split_statements, tokenize_for, tries_to_write, ConnectionConfig, DatabaseDriver,
    DatabaseSession, DbError, EngineKind, ExecutionOutcome, QueryOptions, ResultSet,
};
use dbcraft_postgres::PostgresDriver;

const ENGINE: EngineKind = EngineKind::Postgres;

fn config() -> ConnectionConfig {
    let url = std::env::var("DBCRAFT_TEST_PG_URL").expect("DBCRAFT_TEST_PG_URL is not set");
    let mut config = ConnectionConfig::postgres("lexer", "", 0, "", "", None);
    config.url = Some(url);
    config.move_url_password_to_secret();
    config
}

async fn open(config: &ConnectionConfig) -> Box<dyn DatabaseSession> {
    PostgresDriver::new().open_session(config).await.unwrap()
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
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn nothing_that_empties_a_table_goes_without_a_warning() {
    let mut session = open(&config()).await;
    let s = session.as_mut();
    // Only this session sees it, and it goes away with it.
    run(s, "CREATE TEMP TABLE t (a int)").await.unwrap();
    for sql in [
        "WITH x AS (SELECT 1) -- a\rDELETE FROM t",
        "WITH x AS (SELECT E'a'\n'\\'') DELETE FROM t --'",
        "WITH x AS (SELECT E'a' -- c\n -- d\r '\\'') DELETE FROM t --'",
        "EXPLAIN (COSTS off, -- a\rANALYZE) DELETE FROM t",
        "DELETE FROM t /* /* */ WHERE a = 1 */",
        "/**/ \u{b}DELETE FROM t",
    ] {
        run(s, "INSERT INTO t VALUES (1), (2)").await.unwrap();
        let statements = split_statements(sql, ENGINE);
        assert_eq!(statements.len(), 1, "{sql:?}");
        assert!(assess_risk(statements[0].sql, ENGINE).is_some(), "{sql:?}");
        assert!(tries_to_write(sql, ENGINE), "{sql:?}");
        // It is the server that really does it.
        run(s, statements[0].sql).await.unwrap();
        assert_eq!(rows(s, "SELECT * FROM t").await.rows.len(), 0, "{sql:?}");
    }
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn a_comment_does_not_open_a_read_only_connection() {
    let mut config = config();
    config.read_only = true;
    let mut session = open(&config).await;
    for sql in [
        "BEGIN -- a\rREAD WRITE",
        "RESET -- a\rALL",
        "SET TRANSACTION -- a\rREAD WRITE",
    ] {
        assert!(run(session.as_mut(), sql).await.is_err(), "{sql:?}");
    }
    let written = run(session.as_mut(), "CREATE TABLE lexer_never (a int)").await;
    assert!(written.is_err());
}

/// Joins pieces at random. Whenever the server accepts the result, both must see the same columns.
#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn both_see_the_same_columns_in_any_text() {
    const PIECES: [&str; 36] = [
        "1", "1", "2", ",", ",", ", 3", " AS ", " AS a", " ", " ", "\n", "\n", "\r", "\u{b}", "'",
        "'", "'x'", "''", "\"", "\"", ", E'", ", E'a'", "\\'", "\\", "--", "--", "/*", "/*", "*/",
        "*/", "/", "$$", "$a$", ", $$", "+", ", U&'",
    ];
    let mut session = open(&config()).await;
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let mut accepted = 0;
    for _ in 0..10_000 {
        let mut sql = "SELECT 1".to_string();
        for _ in 0..3 + seed % 8 {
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
    }
    assert!(accepted > 500, "{accepted}");
}
