//! What is told about a statement is what the server did. Same setup as `live.rs`.
use std::time::Duration;

use dbcraft_core::{
    ConnectionConfig, DatabaseDriver, DatabaseSession, DbError, DbValue, ExecutionOutcome,
    QueryOptions, ResultSet, RowPool, RowSpace, TxState,
};
use dbcraft_postgres::PostgresDriver;
use TxState::{FailedTransaction, Idle, InTransaction};

type Session = Box<dyn DatabaseSession>;

/// A parent and a child whose key is only checked by COMMIT, or at the end without one.
const TABLES: [&str; 4] = [
    "CREATE TEMP TABLE parent (id int PRIMARY KEY)",
    "CREATE TEMP TABLE child (id int REFERENCES parent DEFERRABLE INITIALLY DEFERRED)",
    "INSERT INTO parent SELECT g FROM generate_series(1, 50) g",
    "INSERT INTO child SELECT g FROM generate_series(1, 50) g",
];
const ORPHAN: &str = "INSERT INTO child VALUES (999)";

async fn open() -> Session {
    let url = std::env::var("DBCRAFT_TEST_PG_URL").expect("DBCRAFT_TEST_PG_URL is not set");
    let mut cfg = ConnectionConfig::postgres("live", "", 0, "", "", None);
    cfg.url = Some(url);
    cfg.move_url_password_to_secret();
    let mut session = PostgresDriver::new().open_session(&cfg).await.unwrap();
    for sql in TABLES {
        run(&mut session, sql).await;
    }
    session
}

async fn run(s: &mut Session, sql: &str) {
    let result = s.execute(sql, QueryOptions::default()).await;
    result.unwrap_or_else(|e| panic!("{e}\n{sql}"));
}

/// With room for ten rows only.
async fn ten_rows(s: &mut Session, sql: &str) -> Result<ResultSet, DbError> {
    let options = QueryOptions {
        max_rows: 10,
        keep_open: Some(Duration::from_secs(60)),
        ..QueryOptions::default()
    };
    match s.execute(sql, options).await? {
        ExecutionOutcome::Rows(rs) => Ok(rs),
        ExecutionOutcome::Affected { .. } => panic!("expected rows\n{sql}"),
    }
}

async fn number(s: &mut Session, sql: &str) -> i64 {
    match ten_rows(s, sql).await.unwrap().rows.value(0, 0) {
        Some(DbValue::Int(number)) => number,
        other => panic!("{other:?}"),
    }
}

/// Asked in a way that only works inside a transaction.
async fn state_in_the_server(s: &mut Session) -> TxState {
    match s.execute("SAVEPOINT probe", QueryOptions::default()).await {
        Ok(_) => InTransaction,
        Err(err) if err.to_string().contains("aborted") => FailedTransaction,
        Err(err) if err.to_string().contains("transaction blocks") => Idle,
        Err(err) => panic!("{err}"),
    }
}

const WRITES: [(&str, &str); 5] = [
    (
        "INSERT INTO child SELECT g FROM generate_series(1, 500) g RETURNING id",
        "SELECT count(*) FROM child",
    ),
    (
        "UPDATE child SET id = id + 20 RETURNING id",
        "SELECT sum(id) FROM child",
    ),
    (
        "DELETE FROM parent RETURNING id",
        "SELECT count(*) FROM parent",
    ),
    (
        "WITH n AS (INSERT INTO child SELECT g FROM generate_series(1, 500) g RETURNING id) \
         SELECT id FROM n",
        "SELECT count(*) FROM child",
    ),
    ("EXECUTE orphans", "SELECT count(*) FROM child"),
];

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn a_write_with_more_rows_than_fit_tells_if_it_fails_at_the_end() {
    let mut s = open().await;
    let orphans = "PREPARE orphans AS \
                   INSERT INTO child SELECT g FROM generate_series(1, 500) g RETURNING id";
    run(&mut s, orphans).await;
    for (sql, check) in WRITES {
        let before = number(&mut s, check).await;
        let result = ten_rows(&mut s, sql).await;
        let err = result.expect_err(sql).to_string();
        assert!(err.contains("foreign key"), "{err}\n{sql}");
        assert_eq!(number(&mut s, check).await, before, "{sql}");
    }

    // And without a failure, only the rows that fit are kept, but all are saved.
    let sql = "INSERT INTO parent SELECT g FROM generate_series(51, 550) g RETURNING id";
    let rs = ten_rows(&mut s, sql).await.unwrap();
    assert!(rs.truncated && rs.more.is_none() && rs.rows.len() == 10);
    assert_eq!(number(&mut s, "SELECT count(*) FROM parent").await, 550);
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn rows_that_cannot_be_kept_do_not_hide_that_the_write_was_done() {
    let mut s = open().await;
    let no_room = || QueryOptions {
        space: RowSpace::new(RowPool::new(0, None)),
        ..QueryOptions::default()
    };
    let insert = "INSERT INTO parent SELECT g FROM generate_series(51, 90) g RETURNING id";
    let err = s.execute(insert, no_room()).await.unwrap_err();
    assert!(matches!(err, DbError::Storage(_)), "{err}");
    let told = err.to_string();
    assert!(told.contains("sus cambios sí se hicieron"), "{told}");
    assert!(told.contains("toda la memoria permitida"), "{told}");
    let count = "SELECT count(*) FROM parent";
    assert_eq!(number(&mut s, count).await, 90);

    // Not if the server rejected it, nor if it changes nothing.
    let orphans = "INSERT INTO child SELECT g FROM generate_series(100, 500) g RETURNING id";
    let err = s.execute(orphans, no_room()).await.unwrap_err();
    assert!(err.to_string().contains("foreign key"), "{err}");
    let function = "CREATE FUNCTION pg_temp.add(i int) RETURNS int LANGUAGE sql AS \
                    'INSERT INTO parent VALUES (i) RETURNING id'";
    run(&mut s, function).await;
    // The last one is undone, because it runs in a transaction of the app.
    for sql in [
        "SHOW search_path",
        "SELECT g FROM generate_series(1, 9) g",
        "SELECT pg_temp.add(g) FROM generate_series(201, 209) g",
    ] {
        let err = s.execute(sql, no_room()).await.unwrap_err();
        assert!(!err.to_string().contains("sus cambios"), "{sql}: {err}");
    }
    assert_eq!(number(&mut s, count).await, 90);
}

/// Its rows arrive at once, but saving them takes far longer than any test.
const SLOW_TO_SAVE: [&str; 3] = [
    "CREATE FUNCTION pg_temp.wait() RETURNS trigger LANGUAGE plpgsql AS \
     'BEGIN PERFORM pg_sleep(60); RETURN NULL; END'",
    "CREATE CONSTRAINT TRIGGER slow AFTER INSERT ON parent DEFERRABLE INITIALLY DEFERRED \
     FOR EACH ROW WHEN (NEW.id = 90) EXECUTE FUNCTION pg_temp.wait()",
    "INSERT INTO parent SELECT g FROM generate_series(51, 90) g RETURNING id, repeat('x', 9000)",
];

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn what_does_not_fit_can_be_cancelled_and_has_a_time_limit() {
    let mut s = open().await;
    let [function, trigger, insert] = SLOW_TO_SAVE;
    run(&mut s, function).await;
    run(&mut s, trigger).await;
    let cancel = s.cancel_handle();
    let cancelling = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(500)).await;
        cancel.cancel().await.unwrap();
    });
    let result = ten_rows(&mut s, insert).await;
    assert!(matches!(result, Err(DbError::Cancelled)), "{result:?}");
    cancelling.await.unwrap();

    run(&mut s, "SET statement_timeout = '500ms'").await;
    // The server does not count the time it takes to save, only the one before.
    let sql = "INSERT INTO parent SELECT g FROM generate_series(51, 90) g \
               RETURNING CASE WHEN id > 65 THEN pg_sleep(60)::text END";
    let result = ten_rows(&mut s, sql).await;
    assert!(matches!(result, Err(DbError::Cancelled)), "{result:?}");
    assert_eq!(number(&mut s, "SELECT count(*) FROM parent").await, 50);
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn a_query_that_starts_writing_in_a_later_page_also_runs_whole() {
    let mut s = open().await;
    let function = "CREATE FUNCTION pg_temp.note(i int) RETURNS int LANGUAGE plpgsql AS \
         'BEGIN IF i > 15 THEN INSERT INTO parent VALUES (i + 100); END IF; RETURN i; END'";
    run(&mut s, function).await;
    for transaction in [false, true] {
        run(&mut s, "DELETE FROM parent WHERE id > 100").await;
        if transaction {
            run(&mut s, "BEGIN").await;
        }
        let sql = "SELECT pg_temp.note(g) FROM generate_series(1, 50) g";
        let read = ten_rows(&mut s, sql).await.unwrap().more.unwrap();
        let page = s.fetch_more(read.id, 10).await.unwrap();
        assert!(page.truncated && page.more.is_none(), "{transaction}");
        let count = "SELECT count(*) FROM parent WHERE id > 100";
        assert_eq!(number(&mut s, count).await, 35, "{transaction}");
    }
    run(&mut s, "COMMIT").await;
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn the_state_of_the_transaction_is_the_one_of_the_server() {
    const BROKEN: &str = "SELECT 1 / 0";
    for (steps, last, succeeds, expected) in [
        // Rejected when saving: the server ends the transaction.
        (&["BEGIN", ORPHAN][..], "COMMIT", false, Idle),
        (&["BEGIN", ORPHAN], "/* fin */ end", false, Idle),
        (&["BEGIN", ORPHAN], "COMMIT AND CHAIN", false, Idle),
        (&["BEGIN", ORPHAN], "PREPARE TRANSACTION 'x'", false, Idle),
        (&["BEGIN", "SAVEPOINT a", ORPHAN], "COMMIT", false, Idle),
        // Rejected before trying: it goes on, failed.
        (&["BEGIN"], "COMMIT now", false, FailedTransaction),
        (&["BEGIN"], "COMMIT PREPARED 'x'", false, FailedTransaction),
        (&["BEGIN"], "ROLLBACK TO a", false, FailedTransaction),
        (
            &["BEGIN", BROKEN],
            "ROLLBACK TO a",
            false,
            FailedTransaction,
        ),
        (&["BEGIN", BROKEN], "SELECT 1", false, FailedTransaction),
        // The server undoes it without an error, but nobody must take that for a success.
        (&["BEGIN", BROKEN], "COMMIT", false, Idle),
        (&["BEGIN", BROKEN], "/* fin */ end", false, Idle),
        (&["BEGIN", BROKEN], "PREPARE TRANSACTION 'x'", false, Idle),
        (&["BEGIN", BROKEN], "COMMIT AND CHAIN", false, InTransaction),
        (&["BEGIN", BROKEN], "ROLLBACK", true, Idle),
        (&["BEGIN"], "ROLLBACK AND CHAIN", true, InTransaction),
        (
            &["BEGIN", "SAVEPOINT a", BROKEN],
            "ROLLBACK TO a",
            true,
            InTransaction,
        ),
        // Without a transaction.
        (&[], "COMMIT", true, Idle),
        (&[], "COMMIT AND CHAIN", false, Idle),
        (&[], "ROLLBACK TO a", false, Idle),
    ] {
        let mut s = open().await;
        for sql in steps {
            let result = s.execute(sql, QueryOptions::default()).await;
            assert_eq!(result.is_ok(), *sql != BROKEN, "{sql}");
        }
        let result = s.execute(last, QueryOptions::default()).await;
        assert_eq!(result.is_ok(), succeeds, "{steps:?} {last}: {result:?}");
        let undone = result.is_err_and(|e| e.to_string().contains("no se guardó nada"));
        let ends_a_failed_one = steps.last() == Some(&BROKEN) && !last.contains(" TO ");
        let expects_undone = ends_a_failed_one && !succeeds && last != "SELECT 1";
        assert_eq!(undone, expects_undone, "{steps:?} {last}");
        let told = s.tx_state();
        assert_eq!(told, expected, "{steps:?} {last}");
        assert_eq!(state_in_the_server(&mut s).await, told, "{steps:?} {last}");
    }
}
