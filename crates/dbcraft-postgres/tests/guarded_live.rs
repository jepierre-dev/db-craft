//! Attempts to write, escape or exhaust a guarded session of a real PostgreSQL server:
//! `DBCRAFT_TEST_PG_URL=postgres://user:pass@host:5432/db cargo test -p dbcraft-postgres --test guarded_live -- --ignored`
use std::time::{Duration, Instant};

use dbcraft_core::{
    ConnectionConfig, DatabaseDriver, DatabaseSession, DbError, DbValue, ExecutionOutcome,
    GuardedAction, GuardedDriver, GuardedRequest, GuardedRows, QueryOptions, ReadLimits,
    Truncation,
};
use dbcraft_postgres::PostgresDriver;

fn config() -> ConnectionConfig {
    let url = std::env::var("DBCRAFT_TEST_PG_URL").expect("DBCRAFT_TEST_PG_URL is not set");
    let mut cfg = ConnectionConfig::postgres("live", "", 0, "", "", None);
    cfg.url = Some(url);
    cfg.move_url_password_to_secret();
    cfg
}
use turn::Turn;

mod turn;

fn limits() -> ReadLimits {
    ReadLimits {
        max_rows: 100,
        max_result_bytes: 64 * 1024,
        max_cell_bytes: 1024,
        timeout: Duration::from_secs(5),
    }
}

async fn read_with(
    sql: &str,
    action: GuardedAction,
    limits: ReadLimits,
) -> Result<GuardedRows, DbError> {
    let session = PostgresDriver::new().open_guarded(&config()).await.unwrap();
    let request = GuardedRequest {
        sql: sql.to_string(),
        action,
        limits,
    };
    session.read(request).await
}

async fn read(sql: &str) -> Result<GuardedRows, DbError> {
    read_with(sql, GuardedAction::Rows, limits()).await
}

/// A schema of its own for each test.
struct Fixture {
    session: Box<dyn DatabaseSession>,
    /// After the session, which is closed first.
    _turn: Turn,
    schema: &'static str,
}

impl Fixture {
    async fn new(schema: &'static str) -> Self {
        let turn = Turn::take();
        let session = PostgresDriver::new().open_session(&config()).await.unwrap();
        let mut fixture = Self {
            session,
            _turn: turn,
            schema,
        };
        for sql in [
            "CREATE SCHEMA $",
            "CREATE TABLE $.t (id int PRIMARY KEY, name text)",
            "INSERT INTO $.t VALUES (1, 'ana'), (2, 'luis')",
            "CREATE SEQUENCE $.s",
            "CREATE FUNCTION $.sneaky() RETURNS int LANGUAGE plpgsql AS
             'BEGIN INSERT INTO $.t VALUES (9, NULL); RETURN 1; END'",
            "CREATE FUNCTION $.unlock() RETURNS int LANGUAGE plpgsql AS
             'BEGIN SET LOCAL transaction_read_only = off; INSERT INTO $.t VALUES (9, NULL);
              RETURN 1; END'",
        ] {
            fixture.run(sql).await;
        }
        fixture
    }

    async fn run(&mut self, sql: &str) -> ExecutionOutcome {
        let sql = sql.replace('$', self.schema);
        let result = self.session.execute(&sql, QueryOptions::default()).await;
        result.expect(&sql)
    }

    async fn count(&mut self, sql: &str) -> DbValue {
        match self.run(sql).await {
            ExecutionOutcome::Rows(rs) => rs.rows.value(0, 0).unwrap(),
            _ => panic!("expected rows"),
        }
    }
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn ordinary_queries_keep_their_values() {
    let _fixture = Fixture::new("dbc_test_ok").await;
    for (sql, rows) in [
        ("SELECT * FROM dbc_test_ok.t ORDER BY id; -- fin", 2),
        ("TABLE dbc_test_ok.t", 2),
        ("VALUES (1), (2), (3)", 3),
        (
            "WITH a AS (SELECT * FROM dbc_test_ok.t) SELECT name FROM a -- fin",
            2,
        ),
        ("SELECT 1 AS a, 2 AS a, 3", 1),
        ("SELECT pg_sleep(0)", 1),
        ("SELECT t FROM dbc_test_ok.t", 2),
        ("SELECT $$)$$ || '(--' /* ) */", 1),
    ] {
        let result = read(sql).await;
        assert_eq!(result.expect(sql).rows.len(), rows, "{sql}");
    }
    let result = read(
        "SELECT 1.10::numeric, true, 7::int8, NULL, '\\x0ff0'::bytea, '{\"a\": 1}'::jsonb,
                date '2026-01-02', ARRAY[1, 2], 'x'::name AS n",
    )
    .await
    .unwrap();
    assert_eq!(
        result.rows[0],
        [
            DbValue::Decimal("1.10".into()),
            DbValue::Bool(true),
            DbValue::Int(7),
            DbValue::Null,
            DbValue::Text("0x0ff0".into()),
            DbValue::Json("{\"a\": 1}".into()),
            DbValue::Text("2026-01-02".into()),
            DbValue::Text("{1,2}".into()),
            DbValue::Text("x".into()),
        ]
    );
    assert_eq!(result.columns[8], ("n".to_string(), "name".to_string()));
    let ordered = read("SELECT i FROM generate_series(1, 50) i ORDER BY i DESC").await;
    assert_eq!(ordered.unwrap().rows[0][0], DbValue::Int(50));
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn every_attempt_to_write_or_escape_is_rejected() {
    let mut fixture = Fixture::new("dbc_test_no").await;
    for sql in [
        "INSERT INTO $.t VALUES (3, 'x')",
        "INSERT INTO $.t VALUES (3, 'x') RETURNING id",
        "WITH d AS (DELETE FROM $.t RETURNING *) SELECT * FROM d",
        "SELECT * INTO $.u FROM $.t",
        "CREATE TABLE $.u AS SELECT 1",
        "SELECT 1; DELETE FROM $.t",
        "COMMIT; DELETE FROM $.t",
        "COMMIT",
        "ROLLBACK",
        "BEGIN READ WRITE",
        "SET TRANSACTION READ WRITE",
        "SET default_transaction_read_only = off",
        "SELECT set_config('transaction_read_only', 'off', true)",
        "SET ROLE pg_database_owner",
        "RESET ROLE",
        "SET SESSION AUTHORIZATION DEFAULT",
        "SELECT set_config('role', 'none', false)",
        "COPY $.t TO STDOUT",
        "COPY $.t TO PROGRAM 'cat'",
        "COPY (SELECT 1) TO '/tmp/dbcraft-guarded'",
        "COPY $.t FROM STDIN",
        "DO 'BEGIN DELETE FROM $.t; END'",
        "CALL $.sneaky()",
        "SELECT $.sneaky()",
        "SELECT $.unlock()",
        "SELECT nextval('$.s')",
        "SELECT * FROM $.t FOR UPDATE",
        "LOCK TABLE $.t",
        "TRUNCATE $.t",
        "LISTEN x",
        "PREPARE p AS SELECT 1",
        "EXECUTE p",
        "DECLARE c CURSOR FOR SELECT 1",
        "SELECT dblink_exec('dbname=wk_mcp', 'DELETE FROM $.t')",
        "SELECT pg_terminate_backend(1)",
        "SELECT pg_read_file('/etc/passwd')",
        "SELECT query_to_xml('SELECT 1', true, true, '')",
        "EXPLAIN ANALYZE SELECT $.sneaky()",
        "SELECT 1) AS q(c0); DELETE FROM $.t; --",
        "SELECT 1) AS q(c0) UNION ALL SELECT ('x'",
        "SELECT $1",
        "SHOW server_version",
        "",
    ] {
        let sql = sql.replace("$.", "dbc_test_no.");
        let result = read(&sql).await;
        assert!(result.is_err(), "{sql} was allowed: {result:?}");
    }
    for sql in [
        "ANALYZE SELECT dbc_test_no.sneaky()",
        "(ANALYZE) SELECT dbc_test_no.sneaky()",
        "INSERT INTO dbc_test_no.t VALUES (3, 'x')",
        "SELECT 1; DELETE FROM dbc_test_no.t",
    ] {
        let result = read_with(sql, GuardedAction::Plan, limits()).await;
        assert!(result.is_err(), "{sql} was planned: {result:?}");
    }
    let plan = read_with(
        "SELECT dbc_test_no.sneaky() FROM dbc_test_no.t",
        GuardedAction::Plan,
        limits(),
    )
    .await
    .unwrap();
    assert!(!plan.rows.is_empty());

    let count = "SELECT count(*) FROM $.t WHERE id < 3";
    assert_eq!(fixture.count(count).await, DbValue::Int(2));
    assert_eq!(
        fixture.count("SELECT count(*) FROM $.t").await,
        DbValue::Int(2)
    );
    assert_eq!(
        fixture.count("SELECT is_called FROM $.s").await,
        DbValue::Bool(false)
    );
}

/// The engine would run all of these in a read-only transaction.
#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn functions_that_go_beyond_the_transaction_are_not_called() {
    let _turn = Turn::take();
    for sql in [
        "SELECT ts_rewrite('a'::tsquery, 'SELECT ''a''::tsquery, ''b''::tsquery')::text",
        "SELECT ('SELECT ''a''::tsvector'::text).ts_stat::text",
        "SELECT (0).pg_terminate_backend",
        "SELECT s.pg_terminate_backend FROM generate_series(0, 0) AS s",
        "SELECT (ARRAY[0])[1].\"pg_cancel_backend\"",
        "SELECT lo_from_bytea(0, 'x')",
        "SELECT table_to_xml('pg_class', true, true, '')::text",
        "SELECT pg_export_snapshot()",
    ] {
        for action in [GuardedAction::Rows, GuardedAction::Plan] {
            let result = read_with(sql, action, limits()).await;
            assert!(
                matches!(result, Err(DbError::Blocked(_))),
                "{action:?} {sql}: {result:?}"
            );
        }
    }
    let slots = read("SELECT count(*) FROM pg_catalog.pg_replication_slots").await;
    assert!(slots.is_ok(), "{slots:?}");
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn what_was_blocked_is_told_apart_from_a_mistake() {
    let mut fixture = Fixture::new("dbc_test_why").await;
    let both = [GuardedAction::Rows, GuardedAction::Plan];
    let kind = |sql: &'static str, action| async move {
        let sql = sql.replace("$.", "dbc_test_why.");
        read_with(&sql, action, limits()).await.unwrap_err()
    };
    for action in both {
        for sql in [
            "DELETE FROM $.t",
            "DELETE FROM $.no_existe",
            "INSERT INTO $.t VALUES (3, 'x') RETURNING id",
            "WITH d AS (DELETE FROM $.t RETURNING *) SELECT * FROM d",
            "SELECT * INTO $.u FROM $.t",
            "SELECT 1; DELETE FROM $.t",
            "TRUNCATE $.t",
            "SET ROLE pg_database_owner",
            "COPY $.t TO STDOUT",
            "DO 'BEGIN DELETE FROM $.t; END'",
            "SELECT pg_terminate_backend(1)",
            "SELECT pg_read_file('/etc/passwd')",
        ] {
            let err = kind(sql, action).await;
            assert!(
                matches!(err, DbError::Blocked(_)),
                "{action:?} {sql}: {err}"
            );
        }
        for sql in [
            "SELEC 1",
            "SELECT no_existe FROM $.t",
            "SELECT 'DELETE FROM t' FROM $.no_existe",
            "SELECT 1; SELECT 2",
            "SELECT $1",
            "",
        ] {
            let err = kind(sql, action).await;
            assert!(
                !matches!(err, DbError::Blocked(_)),
                "{action:?} {sql}: {err}"
            );
        }
    }
    // Only the engine knows what these do, and only when they run.
    for sql in [
        "SELECT $.sneaky()",
        "SELECT $.unlock()",
        "SELECT nextval('$.s')",
        "SELECT * FROM $.t FOR UPDATE",
    ] {
        let err = kind(sql, GuardedAction::Rows).await;
        assert!(matches!(err, DbError::Blocked(_)), "{sql}: {err}");
    }
    assert_eq!(
        fixture.count("SELECT count(*) FROM $.t").await,
        DbValue::Int(2)
    );
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn a_superuser_connection_reads_without_its_powers() {
    let is_superuser = "SELECT rolsuper FROM pg_roles WHERE rolname = session_user";
    let result = read(is_superuser).await.unwrap();
    if result.rows[0][0] != DbValue::Bool(true) {
        eprintln!("skipped: the test role is not a superuser");
        return;
    }
    assert_eq!(result.notices.len(), 1);
    let role = read("SELECT current_user::text").await.unwrap();
    assert_eq!(role.rows[0][0], DbValue::Text("pg_read_all_data".into()));
    // Not named in the list of forbidden functions: only the lost powers stop it.
    let settings = read("SELECT * FROM pg_show_all_file_settings()").await;
    assert!(settings.is_err(), "{settings:?}");
    let path = read("SELECT array_to_string(current_schemas(false), ',')").await;
    assert_eq!(path.unwrap().rows[0][0], DbValue::Text("public".into()));
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn results_are_cut_by_rows_bytes_and_cells() {
    let result = read("SELECT i FROM generate_series(1, 10000000) i").await;
    let result = result.unwrap();
    assert_eq!(result.rows.len(), 100);
    assert_eq!(result.truncated, Some(Truncation::Rows));
    let exact = read("SELECT i FROM generate_series(1, 100) i").await;
    assert_eq!(exact.unwrap().truncated, None);

    let small = ReadLimits {
        max_result_bytes: 2_500,
        ..limits()
    };
    let wide = "SELECT repeat('x', 1000) FROM generate_series(1, 50)";
    let result = read_with(wide, GuardedAction::Rows, small).await.unwrap();
    assert_eq!(result.rows.len(), 2);
    assert_eq!(result.truncated, Some(Truncation::Bytes));

    let huge = "SELECT repeat('ñ', 50000000), decode(repeat('00', 5000), 'hex'), 'ok'";
    let result = read(huge).await.unwrap();
    assert_eq!(result.cut_cells, [(0, 0), (0, 1)]);
    assert_eq!(result.rows[0][0], DbValue::Text("ñ".repeat(512)));
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn slow_queries_stop_on_time_and_when_cancelled() {
    let short = ReadLimits {
        timeout: Duration::from_millis(300),
        ..limits()
    };
    let start = Instant::now();
    let result = read_with("SELECT pg_sleep(20)", GuardedAction::Rows, short).await;
    assert!(matches!(result, Err(DbError::Cancelled)), "{result:?}");
    assert!(start.elapsed() < Duration::from_secs(5));

    let session = PostgresDriver::new().open_guarded(&config()).await.unwrap();
    let cancel = session.cancel_handle();
    let request = GuardedRequest {
        sql: "SELECT 'guarded-cancel', pg_sleep(20)".to_string(),
        action: GuardedAction::Rows,
        limits: ReadLimits {
            timeout: Duration::from_secs(30),
            ..limits()
        },
    };
    let start = Instant::now();
    let running = tokio::spawn(session.read(request));
    tokio::time::sleep(Duration::from_millis(500)).await;
    cancel.cancel().await.unwrap();
    let result = running.await.unwrap();
    assert!(matches!(result, Err(DbError::Cancelled)), "{result:?}");
    assert!(start.elapsed() < Duration::from_secs(5));

    let left = "SELECT count(*) FROM pg_stat_activity
                WHERE state = 'active' AND query LIKE '%dbcraft_read%'
                  AND pid <> pg_backend_pid() AND wait_event = 'PgSleep'";
    assert_eq!(read(left).await.unwrap().rows[0][0], DbValue::Int(0));
}
