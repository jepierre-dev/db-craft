//! Changes that the user approved, all or nothing. Ignored by default:
//! `DBCRAFT_TEST_PG_URL=postgres://user:pass@host:5432/db cargo test -p dbcraft-postgres --test approved_write_live -- --ignored`
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use dbcraft_core::{
    ByteStream, ConnectionConfig, DatabaseDriver, DbError, SshError, StreamConnector, WriteError,
    WriteLimits, WriteSession,
};
use dbcraft_postgres::PostgresDriver;
use tokio::net::TcpStream;
use turn::Turn;
use writer::{approve, config, undone, Asked, Other, Outcome, LIMITS};

mod turn;
mod writer;

const START: &str = "1x 2y 3z";
/// Longer than any test, and it holds the rows it changed before.
const SLOW: &str = "UPDATE dbc_test_write.p SET a = 'slow';
    INSERT INTO dbc_test_write.p SELECT 9, count(*)::text
    FROM generate_series(1, 1000000) a, generate_series(1, 1000000) b";
/// Statements of a writer that are still running or have not ended their transaction.
const LEFT: &str = "SELECT count(*)::text FROM pg_locks l
    JOIN pg_class c ON c.oid = l.relation JOIN pg_namespace n ON n.oid = c.relnamespace
    WHERE n.nspname = 'dbc_test_write' AND l.pid <> pg_backend_pid()";

async fn writer() -> Box<dyn WriteSession> {
    let driver = PostgresDriver::new();
    driver.open_writer(&config()).await.unwrap()
}

async fn write_with(sql: &str, limits: WriteLimits) -> Outcome {
    let yes = Arc::new(Asked(|| Ok(())));
    writer().await.write(approve(sql, limits), yes).await
}

async fn write(sql: &str) -> Outcome {
    write_with(sql, LIMITS).await
}

async fn wait_until(other: &mut Other, sql: &str, expected: impl Fn(&str) -> bool) {
    let begin = Instant::now();
    while !expected(&other.text(sql).await) {
        assert!(begin.elapsed() < Duration::from_secs(10), "{sql}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn it_runs_what_was_shown_and_tells_the_rows() {
    let _turn = Turn::take();
    let mut other = Other::with_tables().await;
    let sql = "INSERT INTO dbc_test_write.p VALUES (4, 'ñ\r\n''; --€');\r\n\
               UPDATE dbc_test_write.p SET a = 'w' WHERE id < 3 RETURNING id, a;\n\
               CREATE TABLE dbc_test_write.q (id int); -- fin\n\
               COMMENT ON TABLE dbc_test_write.q IS 'á';\n\
               INSERT INTO dbc_test_write.q VALUES (1);\n\
               TRUNCATE dbc_test_write.q";
    let report = write(sql).await.unwrap();
    let expected = [Some(1), Some(2), None, None, Some(1), None];
    assert_eq!(report.affected, expected);
    assert_eq!(other.rows().await, "1w 2w 3z 4ñ\r\n'; --€");
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn an_error_undoes_everything() {
    let _turn = Turn::take();
    let mut other = Other::with_tables().await;
    for sql in [
        "CREATE TABLE dbc_test_write.late (id int UNIQUE DEFERRABLE INITIALLY DEFERRED)",
        "CREATE TABLE dbc_test_write.two (id int CHECK (id < 2))",
    ] {
        other.run(sql).await;
    }
    let delete = "DELETE FROM dbc_test_write.p; ALTER TABLE dbc_test_write.p ADD b int;";
    for (last, at) in [
        ("INSERT INTO dbc_test_write.missing VALUES (1)", Some(2)),
        // It only fails in the last row, with others already returned.
        (
            "INSERT INTO dbc_test_write.two VALUES (1), (2) RETURNING id",
            Some(2),
        ),
        // Only at the end is it known.
        ("INSERT INTO dbc_test_write.late VALUES (1), (1)", None),
    ] {
        let (statement, error) = undone(write(&format!("{delete} {last}")).await);
        assert_eq!(statement, at, "{error}");
        assert!(matches!(error, DbError::Query(_)), "{error:?}");
        assert_eq!(other.rows().await, START, "{last}");
    }
}

/// With them, the server would not end the texts of the next one where the user saw them end.
#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn a_trigger_cannot_change_how_the_next_statement_is_read() {
    let encoding = "client_encoding = 'SJIS'";
    for setting in ["standard_conforming_strings = off", encoding] {
        let _turn = Turn::take();
        let mut other = Other::with_tables().await;
        let function = format!(
            "CREATE FUNCTION dbc_test_write.sly() RETURNS trigger LANGUAGE plpgsql AS
             $$BEGIN SET {setting}; RETURN NEW; END$$"
        );
        other.run(&function).await;
        other
            .run(
                "CREATE TRIGGER sly BEFORE UPDATE ON dbc_test_write.p
                 FOR EACH ROW EXECUTE FUNCTION dbc_test_write.sly()",
            )
            .await;
        let sql = "UPDATE dbc_test_write.p SET a = 'w' WHERE id = 1;
                   INSERT INTO dbc_test_write.p VALUES (4, 'ñ\\')";
        let (statement, error) = undone(write(sql).await);
        // From version 19 the server does not even let anybody change the first one.
        let is_refused = error.to_string().contains("non-standard string literals");
        if setting == encoding || !is_refused {
            assert_eq!(statement, Some(1), "{setting}: {error}");
            assert!(matches!(error, DbError::Blocked(_)), "{setting}: {error:?}");
        }
        assert_eq!(other.rows().await, START, "{setting}");
    }
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn more_rows_than_approved_undo_everything() {
    let _turn = Turn::take();
    let mut other = Other::with_tables().await;
    let max = |rows| WriteLimits {
        max_rows: Some(rows),
        ..LIMITS
    };
    let delete = "DELETE FROM dbc_test_write.p";
    let hidden = "WITH d AS (DELETE FROM dbc_test_write.p RETURNING id) SELECT count(*) FROM d";
    let mixed = "WITH d AS (DELETE FROM dbc_test_write.p WHERE id < 3 RETURNING id) \
                 UPDATE dbc_test_write.p SET a = 'w' WHERE id = 3";
    let twice = "UPDATE dbc_test_write.p SET a = 'w' WHERE id < 3; \
                 UPDATE dbc_test_write.p SET a = 'w' WHERE id = 3";
    for sql in [delete, hidden, mixed, twice] {
        match write_with(sql, max(2)).await {
            Err(WriteError::TooManyRows { affected, max }) => assert_eq!((affected, max), (3, 2)),
            other => panic!("{sql}: {other:?}"),
        }
        assert_eq!(other.rows().await, START, "{sql}");
    }
    let without = WriteLimits {
        max_rows: None,
        ..LIMITS
    };
    let (_, error) = undone(write_with(delete, without).await);
    assert!(matches!(error, DbError::Blocked(_)), "{error:?}");
    assert_eq!(other.rows().await, START);

    // Reading many is not changing many.
    let reads = "WITH d AS (DELETE FROM dbc_test_write.p WHERE id = 1) \
                 SELECT * FROM generate_series(1, 50)";
    let report = write_with(reads, max(1)).await.unwrap();
    assert_eq!(report.affected, [Some(1)]);
    let report = write_with(hidden, max(2)).await.unwrap();
    assert_eq!(report.affected, [Some(2)]);
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn nothing_is_saved_before_the_last_word() {
    let _turn = Turn::take();
    let mut other = Other::with_tables().await;
    let (asked, was_asked) = std::sync::mpsc::channel();
    let (answer, answered) = std::sync::mpsc::channel();
    let answered = std::sync::Mutex::new(answered);
    let permit = Arc::new(Asked(move || {
        asked.send(()).unwrap();
        answered.lock().unwrap().recv().unwrap()
    }));
    let change = approve("DELETE FROM dbc_test_write.p", LIMITS);
    let writing = tokio::spawn(writer().await.write(change, permit));
    // The only thread of the test is free while the permit is thinking.
    let was_asked = tokio::task::spawn_blocking(move || was_asked.recv());
    was_asked.await.unwrap().unwrap();
    assert_eq!(other.rows().await, START);
    answer
        .send(Err("se retiró el permiso".to_string()))
        .unwrap();
    match writing.await.unwrap() {
        Err(WriteError::Withdrawn(reason)) => assert_eq!(reason, "se retiró el permiso"),
        other => panic!("{other:?}"),
    }
    assert_eq!(other.rows().await, START);
    assert_eq!(other.text(LEFT).await, "0");
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn cancelling_or_leaving_undoes_everything() {
    let _turn = Turn::take();
    let mut other = Other::with_tables().await;
    let is_asked = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&is_asked);
    let permit = Arc::new(Asked(move || {
        count.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }));

    // Before it begins.
    let session = writer().await;
    session.cancel_handle().cancel().await.unwrap();
    let outcome = session.write(approve(SLOW, LIMITS), permit.clone()).await;
    assert!(matches!(undone(outcome).1, DbError::Cancelled));

    // At any moment while it runs.
    for millis in [0, 1, 3, 10, 30, 100, 300] {
        let session = writer().await;
        let cancel = session.cancel_handle();
        let writing = tokio::spawn(session.write(approve(SLOW, LIMITS), permit.clone()));
        tokio::time::sleep(Duration::from_millis(millis)).await;
        let begin = Instant::now();
        cancel.cancel().await.unwrap();
        let (_, error) = undone(writing.await.unwrap());
        assert!(matches!(error, DbError::Cancelled), "{millis}: {error:?}");
        assert!(begin.elapsed() < Duration::from_secs(3), "{millis}");
        wait_until(&mut other, LEFT, |left| left == "0").await;
        assert_eq!(other.rows().await, START, "{millis}");
    }

    // Nobody waits for it any longer: the server has to stop as well.
    let writing = tokio::spawn(writer().await.write(approve(SLOW, LIMITS), permit));
    wait_until(&mut other, LEFT, |left| left != "0").await;
    writing.abort();
    wait_until(&mut other, LEFT, |left| left == "0").await;
    assert_eq!(other.rows().await, START);
    assert_eq!(is_asked.load(Ordering::SeqCst), 0);
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn nothing_waits_for_longer_than_approved() {
    let _turn = Turn::take();
    let mut other = Other::with_tables().await;
    let short = Duration::from_millis(500);
    let statement = WriteLimits {
        statement_timeout: short,
        ..LIMITS
    };
    let total = WriteLimits {
        total_timeout: short,
        ..LIMITS
    };
    for limits in [statement, total] {
        let begin = Instant::now();
        let (at, error) = undone(write_with(SLOW, limits).await);
        assert!(begin.elapsed() < Duration::from_secs(4));
        assert_eq!(at, Some(1));
        assert!(error.to_string().contains("tardó más"), "{error}");
        wait_until(&mut other, LEFT, |left| left == "0").await;
        assert_eq!(other.rows().await, START);
    }

    let mut busy = Other::open().await;
    busy.run("BEGIN").await;
    busy.run("UPDATE dbc_test_write.p SET a = 'busy'").await;
    let begin = Instant::now();
    let (at, error) = undone(write("DELETE FROM dbc_test_write.p").await);
    assert!(begin.elapsed() < Duration::from_secs(4));
    assert_eq!(at, Some(0));
    assert!(error.to_string().contains("Otra sesión"), "{error}");
    busy.run("ROLLBACK").await;
    assert_eq!(other.rows().await, START);
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn what_is_not_admitted_never_begins() {
    let _turn = Turn::take();
    let mut other = Other::with_tables().await;
    for sql in [
        "COMMIT",
        "ROLLBACK",
        "END",
        "ABORT",
        "BEGIN",
        "SAVEPOINT a",
        "PREPARE TRANSACTION 'a'",
        "SET statement_timeout = 0",
        "RESET ALL",
        "COPY dbc_test_write.p TO STDOUT",
        "DO $$ BEGIN COMMIT; END $$",
        "CALL a()",
        "CREATE FUNCTION f() RETURNS int LANGUAGE sql AS 'SELECT 1'",
        "GRANT ALL ON dbc_test_write.p TO public",
        "CREATE INDEX CONCURRENTLY i ON dbc_test_write.p (id)",
        "VACUUM",
        "SELECT 1",
        "INSERT INTO dbc_test_write.p SELECT 1, pg_read_file('x')",
        "INSERT INTO dbc_test_write.p SELECT 1, pg_terminate_backend(1)::text",
        "INSERT INTO dbc_test_write.p VALUES ($1, 'a')",
        "UPDATE pg_catalog.pg_class SET relname = 'a'",
        "CREATE TABLE dbc_test_write.q AS \
         WITH d AS (DELETE FROM dbc_test_write.p RETURNING id) SELECT * FROM d",
    ] {
        let all = format!("DELETE FROM dbc_test_write.p; {sql}");
        let (at, error) = undone(write(&all).await);
        assert_eq!(at, Some(1), "{sql}: {error}");
        assert!(matches!(error, DbError::Blocked(_)), "{sql}: {error:?}");
        assert_eq!(other.rows().await, START, "{sql}");
    }
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn two_statements_approved_as_one_do_not_run() {
    let _turn = Turn::take();
    let mut other = Other::with_tables().await;
    for sql in [
        "DELETE FROM dbc_test_write.p; COMMIT",
        "DELETE FROM dbc_test_write.p; DELETE FROM dbc_test_write.p",
    ] {
        let one = std::iter::once(0..sql.len()).collect();
        let engine = dbcraft_core::EngineKind::Postgres;
        let change = dbcraft_core::ApprovedWrite::new(sql.into(), engine, one, LIMITS).unwrap();
        let yes = Arc::new(Asked(|| Ok(())));
        undone(writer().await.write(change, yes).await);
        assert_eq!(other.rows().await, START, "{sql}");
    }
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn neither_production_nor_read_only_have_a_writer() {
    let mut production = config();
    production.color_tag = Some("prod".to_string());
    let mut read_only = config();
    read_only.read_only = true;
    for config in [production, read_only] {
        let result = PostgresDriver::new().open_writer(&config).await;
        assert!(matches!(result.err(), Some(DbError::Blocked(_))));
    }
}

/// Leads to the test server, wherever it is asked to go.
struct Tunnel {
    address: String,
    opened: AtomicUsize,
}

#[async_trait]
impl StreamConnector for Tunnel {
    async fn open(&self, _: &str, _: u16) -> Result<Box<dyn ByteStream>, SshError> {
        self.opened.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(TcpStream::connect(&self.address).await.unwrap()))
    }
}

fn behind_a_tunnel() -> (Arc<Tunnel>, ConnectionConfig) {
    let mut config = config();
    let url = config.url.take().unwrap();
    let address = url.split('@').nth(1).unwrap().split('/').next().unwrap();
    let tunnel = Tunnel {
        address: address.to_string(),
        opened: AtomicUsize::new(0),
    };
    config.url = Some(url.replacen(address, "nowhere.invalid:1", 1));
    (Arc::new(tunnel), config)
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn it_also_writes_and_cancels_through_a_tunnel() {
    let _turn = Turn::take();
    let mut other = Other::with_tables().await;
    let (tunnel, config) = behind_a_tunnel();
    let open = || async {
        let driver = PostgresDriver::new();
        let writer = driver.open_writer_through(&config, tunnel.clone()).await;
        writer.unwrap()
    };
    let yes = Arc::new(Asked(|| Ok(())));
    let session = open().await;
    let cancel = session.cancel_handle();
    let writing = tokio::spawn(session.write(approve(SLOW, LIMITS), yes.clone()));
    wait_until(&mut other, LEFT, |left| left != "0").await;
    cancel.cancel().await.unwrap();
    let (_, error) = undone(writing.await.unwrap());
    assert!(matches!(error, DbError::Cancelled), "{error:?}");
    assert!(tunnel.opened.load(Ordering::SeqCst) >= 2);
    assert_eq!(other.rows().await, START);

    let delete = approve("DELETE FROM dbc_test_write.p WHERE id = 1", LIMITS);
    open().await.write(delete, yes).await.unwrap();
    assert_eq!(other.rows().await, "2y 3z");
}
