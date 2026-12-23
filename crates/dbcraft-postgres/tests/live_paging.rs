//! Reading by pages against a real PostgreSQL server. Same setup as `live.rs`.
use std::sync::Arc;
use std::time::Duration;

use dbcraft_core::{
    ConnectionConfig, DatabaseDriver, DatabaseSession, DbError, DbValue, ExecutionOutcome,
    QueryOptions, ResultSet, TxState,
};
use dbcraft_postgres::PostgresDriver;

type Session = Box<dyn DatabaseSession>;

async fn open() -> Session {
    let url = std::env::var("DBCRAFT_TEST_PG_URL").expect("DBCRAFT_TEST_PG_URL is not set");
    let mut cfg = ConnectionConfig::postgres("live", "", 0, "", "", None);
    cfg.url = Some(url);
    cfg.move_url_password_to_secret();
    PostgresDriver::new().open_session(&cfg).await.unwrap()
}

async fn paged(s: &mut Session, sql: &str, page: usize, idle: Duration) -> ResultSet {
    let options = QueryOptions {
        max_rows: page,
        keep_open: Some(idle),
        ..QueryOptions::default()
    };
    match s.execute(sql, options).await.unwrap() {
        ExecutionOutcome::Rows(rs) => rs,
        _ => panic!("expected rows"),
    }
}

const MINUTE: Duration = Duration::from_secs(60);

async fn run(s: &mut Session, sql: &str) {
    s.execute(sql, QueryOptions::default()).await.unwrap();
}

async fn value(s: &mut Session, sql: &str) -> DbValue {
    paged(s, sql, 10, MINUTE).await.rows.value(0, 0).unwrap()
}

async fn pid(s: &mut Session) -> i64 {
    match value(s, "SELECT pg_backend_pid()").await {
        DbValue::Int(pid) => pid,
        other => panic!("{other:?}"),
    }
}

/// What another session sees: `idle`, `idle in transaction`...
async fn state_of(watcher: &mut Session, pid: i64) -> String {
    let sql = format!("SELECT state FROM pg_stat_activity WHERE pid = {pid}");
    value(watcher, &sql).await.display_compact()
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn pages_share_one_snapshot_and_leave_nothing_behind() {
    let (mut s, mut other) = (open().await, open().await);
    let id = pid(&mut s).await;
    run(&mut other, "DROP TABLE IF EXISTS paging_snapshot").await;
    run(
        &mut other,
        "CREATE TABLE paging_snapshot AS SELECT g AS id FROM generate_series(1, 25) g",
    )
    .await;

    let mut rs = paged(&mut s, "SELECT id FROM paging_snapshot", 10, MINUTE).await;
    assert_eq!(
        s.tx_state(),
        TxState::Idle,
        "the user has not opened anything"
    );
    assert_eq!(state_of(&mut other, id).await, "idle in transaction");
    run(&mut other, "UPDATE paging_snapshot SET id = -id").await;
    while let Some(read) = rs.more {
        rs.append(s.fetch_more(read.id, 10).await.unwrap());
    }
    assert!(!rs.truncated);
    let ids: Vec<_> = (0..25).map(|r| rs.rows.value(r, 0).unwrap()).collect();
    assert_eq!(ids, (1..=25).map(DbValue::Int).collect::<Vec<_>>());
    assert_eq!(state_of(&mut other, id).await, "idle");

    // Any other statement also ends the read, and with it the lock.
    paged(&mut s, "SELECT id FROM paging_snapshot", 10, MINUTE).await;
    run(&mut s, "SELECT 1").await;
    assert_eq!(state_of(&mut other, id).await, "idle");
    paged(&mut s, "SELECT id FROM paging_snapshot", 10, MINUTE).await;
    s.end_read().await.unwrap();
    run(&mut other, "DROP TABLE paging_snapshot").await;
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn an_idle_read_ends_by_itself() {
    let (mut s, mut other) = (open().await, open().await);
    let id = pid(&mut s).await;
    let sql = "SELECT * FROM generate_series(1, 100)";
    let rs = paged(&mut s, sql, 10, Duration::from_secs(1)).await;
    let read = rs.more.unwrap();
    assert_eq!(read.idle_limit, Some(Duration::from_secs(1)));
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    assert_eq!(state_of(&mut other, id).await, "idle");
    let ended = s.fetch_more(read.id, 10).await;
    assert!(matches!(ended, Err(DbError::ReadEnded(_))));
    assert_eq!(value(&mut s, "SELECT 7").await, DbValue::Int(7));
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn queries_with_effects_run_whole_and_are_saved() {
    let mut s = open().await;
    run(&mut s, "CREATE TEMP TABLE seen (id int)").await;
    run(
        &mut s,
        "CREATE FUNCTION pg_temp.note(i int) RETURNS int LANGUAGE sql \
         AS 'INSERT INTO seen VALUES (i) RETURNING id'",
    )
    .await;
    let sql = "SELECT pg_temp.note(g) FROM generate_series(1, 50) g";

    let rs = paged(&mut s, sql, 10, MINUTE).await;
    assert!(rs.truncated && rs.more.is_none() && rs.rows.len() == 10);
    let count = "SELECT count(*) FROM seen";
    assert_eq!(value(&mut s, count).await, DbValue::Int(50));

    // The same inside a transaction that had already written, which still belongs to the user.
    run(&mut s, "BEGIN").await;
    run(&mut s, "INSERT INTO seen VALUES (0)").await;
    let rs = paged(&mut s, sql, 10, MINUTE).await;
    assert!(rs.truncated && rs.more.is_none());
    assert_eq!(value(&mut s, count).await, DbValue::Int(101));
    run(&mut s, "ROLLBACK").await;
    assert_eq!(value(&mut s, count).await, DbValue::Int(50));
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn an_error_while_scrolling_spares_the_transaction_of_the_user() {
    let mut s = open().await;
    run(&mut s, "CREATE TEMP TABLE work (id int)").await;
    run(&mut s, "BEGIN").await;
    run(&mut s, "INSERT INTO work VALUES (1)").await;
    let sql = "SELECT 10 / (15 - g) FROM generate_series(1, 30) g";
    let rs = paged(&mut s, sql, 10, MINUTE).await;
    let read = rs.more.unwrap();
    assert_eq!(read.idle_limit, None, "it holds nothing the user did not");
    assert!(s.fetch_more(read.id, 10).await.is_err());
    assert_eq!(s.tx_state(), TxState::InTransaction);
    run(&mut s, "COMMIT").await;
    assert_eq!(
        value(&mut s, "SELECT count(*) FROM work").await,
        DbValue::Int(1)
    );

    // Outside a transaction the session is also usable afterwards.
    let read = paged(&mut s, sql, 10, MINUTE).await.more.unwrap();
    assert!(s.fetch_more(read.id, 10).await.is_err());
    assert_eq!(value(&mut s, "SELECT 7").await, DbValue::Int(7));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn a_page_can_be_cancelled() {
    let mut s = open().await;
    let sql = "SELECT g, CASE WHEN g > 15 THEN pg_sleep(30) END FROM generate_series(1, 30) g";
    let read = paged(&mut s, sql, 10, MINUTE).await.more.unwrap();
    let cancel: Arc<_> = s.cancel_handle();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        cancel.cancel().await.unwrap();
    });
    let result = s.fetch_more(read.id, 10).await;
    assert!(matches!(result, Err(DbError::Cancelled)), "{result:?}");
    assert_eq!(value(&mut s, "SELECT 7").await, DbValue::Int(7));
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn respects_the_time_limits_of_the_server() {
    let mut s = open().await;
    let sql = "SELECT * FROM generate_series(1, 100)";
    run(&mut s, "SET idle_in_transaction_session_timeout = '5s'").await;
    let read = paged(&mut s, sql, 10, MINUTE).await.more.unwrap();
    assert_eq!(read.idle_limit, Some(Duration::from_secs(4)));
    // With no time to scroll, nothing is left open.
    run(&mut s, "SET idle_in_transaction_session_timeout = '500ms'").await;
    let rs = paged(&mut s, sql, 10, MINUTE).await;
    assert!(rs.truncated && rs.more.is_none());
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(value(&mut s, "SELECT 7").await, DbValue::Int(7));
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn a_session_closed_by_the_server_is_reported_as_such() {
    let (mut s, mut other) = (open().await, open().await);
    let id = pid(&mut s).await;
    let sql = "SELECT * FROM generate_series(1, 100)";
    let read = paged(&mut s, sql, 10, MINUTE).await.more.unwrap();
    run(&mut other, &format!("SELECT pg_terminate_backend({id})")).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let result = s.fetch_more(read.id, 10).await;
    assert!(matches!(result, Err(DbError::Connection(_))), "{result:?}");
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn other_statements_that_return_rows_keep_working() {
    let mut s = open().await;
    run(&mut s, "CREATE TEMP TABLE t (id int)").await;
    let sql = "INSERT INTO t SELECT generate_series(1, 30) RETURNING id";
    let rs = paged(&mut s, sql, 10, MINUTE).await;
    assert!(rs.truncated && rs.more.is_none());
    let sql = "WITH d AS (DELETE FROM t WHERE id > 20 RETURNING id) SELECT * FROM d";
    assert_eq!(paged(&mut s, sql, 100, MINUTE).await.rows.len(), 10);
    let sql = "WITH a AS (SELECT id FROM t) SELECT * FROM a -- fin";
    let rs = paged(&mut s, sql, 5, MINUTE).await;
    assert!(rs.more.is_some());
    assert_eq!(
        value(&mut s, "SELECT count(*) FROM t").await,
        DbValue::Int(20)
    );
    assert!(!paged(&mut s, "SHOW ALL", 1000, MINUTE)
        .await
        .rows
        .is_empty());
    let two = s.execute("SELECT 1; SELECT 2", QueryOptions::default());
    assert!(two.await.is_err());
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn dropping_a_session_does_not_wait_for_its_open_read() {
    let (mut s, mut other) = (open().await, open().await);
    let id = pid(&mut s).await;
    let sql = "SELECT * FROM generate_series(1, 100)";
    assert!(paged(&mut s, sql, 10, MINUTE).await.more.is_some());
    drop(s);
    let alive = format!("SELECT count(*) FROM pg_stat_activity WHERE pid = {id}");
    for _ in 0..50 {
        if value(&mut other, &alive).await == DbValue::Int(0) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the connection is still there");
}
