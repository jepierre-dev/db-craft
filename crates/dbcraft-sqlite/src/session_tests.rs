use dbcraft_core::{
    apply_row_edits, DatabaseDriver, DbValue, EngineKind, ObjectKind, ResultSet, RowPool, RowSpace,
};

use super::*;
use crate::SqliteDriver;

#[tokio::test]
async fn sqlite_session_lifecycle_introspection_and_bounded_streaming() {
    let driver = SqliteDriver::new();
    let cfg = ConnectionConfig::sqlite_memory("test-mem");

    let info = driver.test_connection(&cfg).await.unwrap();
    assert_eq!(info.engine, EngineKind::Sqlite);

    let mut session = driver.open_session(&cfg).await.unwrap();

    session
        .execute(
            "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL, balance REAL)",
            QueryOptions::default(),
        )
        .await
        .unwrap();

    session
        .execute(
            "CREATE INDEX idx_users_name ON users(name)",
            QueryOptions::default(),
        )
        .await
        .unwrap();

    session
        .execute("BEGIN", QueryOptions::default())
        .await
        .unwrap();
    assert_eq!(session.tx_state(), TxState::InTransaction);

    for i in 1..=12 {
        session
            .execute(
                &format!("INSERT INTO users (name, balance) VALUES ('user_{i}', {i}.5)"),
                QueryOptions::default(),
            )
            .await
            .unwrap();
    }

    session
        .execute("COMMIT", QueryOptions::default())
        .await
        .unwrap();
    assert_eq!(session.tx_state(), TxState::Idle);

    let outcome = session
        .execute(
            "SELECT id, name, balance FROM users ORDER BY id",
            QueryOptions {
                max_rows: 5,
                ..QueryOptions::default()
            },
        )
        .await
        .unwrap();
    match outcome {
        ExecutionOutcome::Rows(rs) => {
            assert_eq!(rs.columns.len(), 3);
            assert_eq!(rs.rows.len(), 5);
            assert!(rs.truncated);
            assert_eq!(
                rs.rows.value(0, 1).unwrap(),
                DbValue::Text("user_1".to_string())
            );
        }
        _ => panic!("Expected Rows"),
    }

    let empty = session
        .execute(
            "SELECT id, name FROM users WHERE id = -1",
            QueryOptions::default(),
        )
        .await
        .unwrap();
    match empty {
        ExecutionOutcome::Rows(rs) => {
            assert_eq!(rs.columns.len(), 2);
            assert_eq!(rs.columns[0].name, "id");
            assert_eq!(rs.columns[1].name, "name");
            assert!(rs.rows.is_empty());
            assert!(!rs.truncated);
        }
        _ => panic!("Expected Rows"),
    }

    let dbs = session.list_children(None).await.unwrap();
    assert!(dbs.iter().any(|n| n.label == "main"));

    let main_path = ObjectPath::new(ObjectKind::Database, vec!["main".to_string()]);
    let tables = session.list_children(Some(&main_path)).await.unwrap();
    assert_eq!(tables.len(), 1);
    assert_eq!(tables[0].label, "users");

    let details = session.table_details(&tables[0].path).await.unwrap();
    assert_eq!(details.columns.len(), 3);
    assert!(details.columns[0].is_primary_key);
    assert_eq!(details.indexes.len(), 1);
    assert!(details.ddl.is_some());

    session.close().await.unwrap();
}

async fn session_with(sql: &[&str]) -> Box<dyn DatabaseSession> {
    let cfg = ConnectionConfig::sqlite_memory("test-mem");
    let mut session = SqliteDriver::new().open_session(&cfg).await.unwrap();
    for stmt in sql {
        session
            .execute(stmt, QueryOptions::default())
            .await
            .unwrap();
    }
    session
}

async fn count(session: &mut dyn DatabaseSession, sql: &str) -> DbValue {
    match session.execute(sql, QueryOptions::default()).await.unwrap() {
        ExecutionOutcome::Rows(rs) => rs.rows.value(0, 0).unwrap(),
        _ => panic!("Expected Rows"),
    }
}

fn owned(sql: &[&str]) -> Vec<String> {
    sql.iter().map(|s| s.to_string()).collect()
}

#[tokio::test]
async fn row_edits_are_all_or_nothing() {
    let mut session = session_with(&[
        "CREATE TABLE t (id INTEGER PRIMARY KEY, v TEXT NOT NULL)",
        "INSERT INTO t VALUES (1, 'a'), (2, 'b')",
    ])
    .await;
    let edits = owned(&[
        "UPDATE t SET v = 'x' WHERE id = 1;",
        "UPDATE t SET v = NULL WHERE id = 2;",
    ]);
    let err = apply_row_edits(session.as_mut(), &edits).await.unwrap_err();
    assert!(err.to_string().contains("No se aplicó ningún cambio"));
    assert_eq!(session.tx_state(), TxState::Idle);
    assert_eq!(
        count(session.as_mut(), "SELECT count(*) FROM t WHERE v = 'x'").await,
        DbValue::Int(0)
    );
}

#[tokio::test]
async fn row_edits_refuse_to_touch_duplicates_or_missing_rows() {
    let mut session = session_with(&[
        "CREATE TABLE t (a TEXT)",
        "INSERT INTO t VALUES ('dup'), ('dup')",
    ])
    .await;
    for (sql, reason) in [
        ("DELETE FROM t WHERE a = 'dup';", "2 filas idénticas"),
        ("DELETE FROM t WHERE a = 'nope';", "ya no existe"),
    ] {
        let err = apply_row_edits(session.as_mut(), &owned(&[sql])).await;
        assert!(err.unwrap_err().to_string().contains(reason));
    }
    assert_eq!(
        count(session.as_mut(), "SELECT count(*) FROM t").await,
        DbValue::Int(2)
    );
}

#[tokio::test]
async fn row_edits_inside_a_user_transaction_leave_the_commit_to_the_user() {
    let mut session = session_with(&[
        "CREATE TABLE t (id INTEGER PRIMARY KEY)",
        "BEGIN",
        "INSERT INTO t VALUES (1)",
    ])
    .await;
    let missing = owned(&["DELETE FROM t WHERE id = 9;"]);
    assert!(apply_row_edits(session.as_mut(), &missing).await.is_err());
    let insert = owned(&["INSERT INTO t VALUES (2);"]);
    assert_eq!(apply_row_edits(session.as_mut(), &insert).await.unwrap(), 1);
    assert_eq!(session.tx_state(), TxState::InTransaction);
    assert_eq!(
        count(session.as_mut(), "SELECT count(*) FROM t").await,
        DbValue::Int(2)
    );
}

#[tokio::test]
async fn reports_declared_types_and_real_affected_rows() {
    let mut session = session_with(&[
        "CREATE TABLE t (id INTEGER, price DECIMAL(10,2))",
        "INSERT INTO t VALUES (1, 2), (2, 3)",
    ])
    .await;
    match session
        .execute("BEGIN", QueryOptions::default())
        .await
        .unwrap()
    {
        ExecutionOutcome::Affected { rows_affected, .. } => assert_eq!(rows_affected, 0),
        _ => panic!("Expected Affected"),
    }
    let sql = "SELECT id, price, id + 1 FROM t";
    match session.execute(sql, QueryOptions::default()).await.unwrap() {
        ExecutionOutcome::Rows(rs) => {
            let types: Vec<_> = rs.columns.iter().map(|c| c.data_type.as_str()).collect();
            assert_eq!(types, ["INTEGER", "DECIMAL(10,2)", ""]);
        }
        _ => panic!("Expected Rows"),
    }
}

#[tokio::test]
async fn testing_a_connection_never_creates_the_file() {
    let path = std::env::temp_dir().join(format!("dbcraft-{}.sqlite", std::process::id()));
    let cfg = ConnectionConfig::sqlite_file("typo", path.to_string_lossy());
    assert!(SqliteDriver::new().test_connection(&cfg).await.is_err());
    assert!(!path.exists());
}

fn numbers(rows: usize) -> String {
    format!(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {rows}) \
         INSERT INTO t SELECT i, 'fila ' || i FROM n"
    )
}

fn paged(max_rows: usize) -> QueryOptions {
    QueryOptions {
        max_rows,
        keep_open: Some(std::time::Duration::from_secs(60)),
        ..QueryOptions::default()
    }
}

async fn open_rows(session: &mut dyn DatabaseSession, sql: &str, page: usize) -> ResultSet {
    match session.execute(sql, paged(page)).await.unwrap() {
        ExecutionOutcome::Rows(rs) => rs,
        _ => panic!("Expected Rows"),
    }
}

/// Long enough for the statement to be released.
async fn wait_for_release() {
    tokio::time::sleep(std::time::Duration::from_millis(2_300)).await;
}

#[tokio::test]
async fn pages_continue_even_after_releasing_the_statement() {
    let mut session = session_with(&["CREATE TABLE t (id INTEGER, v TEXT)", &numbers(25)]).await;
    let s = session.as_mut();
    let mut rs = open_rows(s, "SELECT * FROM t", 10).await;
    let id = rs.more.expect("more rows").id;
    rs.append(s.fetch_more(id, 5).await.unwrap());
    assert!(rs.truncated && rs.rows.len() == 15);
    wait_for_release().await;
    rs.append(s.fetch_more(id, 10).await.unwrap());
    assert!(!rs.truncated && rs.more.is_none());
    let ids: Vec<_> = (0..25).map(|r| rs.rows.value(r, 0).unwrap()).collect();
    assert_eq!(ids, (1..=25).map(DbValue::Int).collect::<Vec<_>>());
    assert!(matches!(
        s.fetch_more(id, 5).await,
        Err(DbError::ReadEnded(_))
    ));
}

#[tokio::test]
async fn never_mixes_rows_of_different_data() {
    let mut session = session_with(&["CREATE TABLE t (id INTEGER, v TEXT)", &numbers(25)]).await;
    let s = session.as_mut();
    let id = open_rows(s, "SELECT * FROM t", 10).await.more.unwrap().id;
    s.execute("SELECT 1", QueryOptions::default())
        .await
        .unwrap();
    assert!(matches!(
        s.fetch_more(id, 5).await,
        Err(DbError::ReadEnded(_))
    ));

    let random = open_rows(s, "SELECT id, random() FROM t", 10).await;
    assert!(random.more.unwrap().idle_limit.is_some());
    wait_for_release().await;
    let ended = s.fetch_more(random.more.unwrap().id, 5).await;
    assert!(matches!(ended, Err(DbError::ReadEnded(_))));
}

#[tokio::test]
async fn an_open_read_lets_others_write_and_notices_it() {
    let path = std::env::temp_dir().join(format!("dbcraft-pages-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let cfg = ConnectionConfig::sqlite_file("pages", path.to_string_lossy());
    let mut reader = SqliteDriver::new().open_session(&cfg).await.unwrap();
    let mut writer = SqliteDriver::new().open_session(&cfg).await.unwrap();
    for sql in ["CREATE TABLE t (id INTEGER, v TEXT)", &numbers(25)] {
        writer.execute(sql, QueryOptions::default()).await.unwrap();
    }
    let id = open_rows(reader.as_mut(), "SELECT * FROM t", 10)
        .await
        .more
        .unwrap()
        .id;
    wait_for_release().await;
    writer
        .execute(
            "UPDATE t SET v = 'otro' WHERE id = 3",
            QueryOptions::default(),
        )
        .await
        .expect("nothing may be locked");
    let err = reader.fetch_more(id, 5).await.unwrap_err();
    assert!(err.to_string().contains("los datos cambiaron"), "{err}");
    reader.close().await.unwrap();
    writer.close().await.unwrap();
    std::fs::remove_file(&path).unwrap();
}

#[tokio::test]
async fn writes_that_return_rows_are_saved_before_answering() {
    let mut session = session_with(&["CREATE TABLE t (id INTEGER, v TEXT)"]).await;
    let s = session.as_mut();
    let sql = format!("{} RETURNING id", numbers(25));
    let rs = open_rows(s, &sql, 10).await;
    assert!(rs.truncated && rs.more.is_none());
    assert_eq!(count(s, "SELECT count(*) FROM t").await, DbValue::Int(25));
}

#[tokio::test]
async fn a_write_with_more_rows_than_fit_tells_if_it_fails_at_the_end() {
    let mut session = session_with(&[
        "PRAGMA foreign_keys = ON",
        "CREATE TABLE parent (id INTEGER PRIMARY KEY)",
        "CREATE TABLE t (id INTEGER REFERENCES parent DEFERRABLE INITIALLY DEFERRED, v TEXT)",
    ])
    .await;
    let s = session.as_mut();
    let sql = format!("{} RETURNING id", numbers(25));
    let err = s.execute(&sql, paged(10)).await.unwrap_err();
    assert!(err.to_string().contains("FOREIGN KEY"), "{err}");
    assert_eq!(count(s, "SELECT count(*) FROM t").await, DbValue::Int(0));
}

#[tokio::test]
async fn rows_that_cannot_be_kept_do_not_hide_that_the_write_was_done() {
    let mut session = session_with(&["CREATE TABLE t (id INTEGER, v TEXT)"]).await;
    let s = session.as_mut();
    let no_room = || QueryOptions {
        space: RowSpace::new(RowPool::new(0, None)),
        ..QueryOptions::default()
    };
    let sql = format!("{} RETURNING id", numbers(25));
    let err = s.execute(&sql, no_room()).await.unwrap_err();
    assert!(matches!(err, DbError::Storage(_)), "{err}");
    let told = err.to_string();
    assert!(told.contains("sus cambios sí se hicieron"), "{told}");
    assert_eq!(count(s, "SELECT count(*) FROM t").await, DbValue::Int(25));
    let err = s.execute("SELECT * FROM t", no_room()).await.unwrap_err();
    assert!(!err.to_string().contains("sus cambios"), "{err}");
}

#[tokio::test]
async fn a_rejected_commit_leaves_the_transaction_open() {
    let mut session = session_with(&[
        "PRAGMA foreign_keys = ON",
        "CREATE TABLE parent (id INTEGER PRIMARY KEY)",
        "CREATE TABLE t (id INTEGER REFERENCES parent DEFERRABLE INITIALLY DEFERRED)",
        "BEGIN",
        "INSERT INTO t VALUES (1)",
    ])
    .await;
    let commit = session.execute("COMMIT", QueryOptions::default()).await;
    assert!(commit.is_err());
    assert_eq!(session.tx_state(), TxState::InTransaction);
    for sql in ["INSERT INTO parent VALUES (1)", "COMMIT"] {
        session.execute(sql, QueryOptions::default()).await.unwrap();
    }
    assert_eq!(session.tx_state(), TxState::Idle);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_can_be_cancelled() {
    let mut session = session_with(&["CREATE TABLE t (id INTEGER, v TEXT)", &numbers(3000)]).await;
    let s = session.as_mut();
    // The first rows are immediate and the next one never comes.
    let sql = "SELECT a.id FROM t a, t b, t c WHERE a.id <= 1 AND b.id <= 1 AND c.id <= 6 \
               OR a.id + b.id + c.id < 0";
    let id = open_rows(s, sql, 5).await.more.unwrap().id;
    let cancel = s.cancel_handle();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        cancel.cancel().await.unwrap();
    });
    assert!(matches!(s.fetch_more(id, 5).await, Err(DbError::Cancelled)));
    assert_eq!(count(s, "SELECT 7").await, DbValue::Int(7));
}

#[tokio::test]
async fn reading_the_schema_leaves_alone_a_read_that_cannot_be_repeated() {
    let mut session = session_with(&["CREATE TABLE t (id INTEGER)"]).await;
    let sql = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 500) \
               SELECT i, random() FROM n";
    let rows = open_rows(session.as_mut(), sql, 100).await;
    let id = rows.more.expect("more rows").id;
    assert!(session.schema_version().await.unwrap().is_some());
    assert_eq!(session.read_schema().await.unwrap().tables.len(), 1);
    let page = session.fetch_more(id, 100).await.unwrap();
    assert_eq!(page.rows.len(), 100);
    assert!(page.more.is_some());
}

/// While a read is open, SQLite keeps an interruption meant for something that already ended.
#[tokio::test]
async fn cancelling_a_read_of_the_schema_does_not_stop_the_open_read() {
    let mut session = session_with(&["CREATE TABLE t (id INTEGER, v TEXT)", &numbers(25)]).await;
    let s = session.as_mut();
    let mut rs = open_rows(s, "SELECT * FROM t", 10).await;
    let id = rs.more.expect("more rows").id;
    assert_eq!(s.read_schema().await.unwrap().tables.len(), 1);
    s.cancel_handle().cancel().await.unwrap();
    rs.append(s.fetch_more(id, 5).await.unwrap());

    s.cancel_handle().cancel().await.unwrap();
    assert_eq!(s.read_schema().await.unwrap().tables.len(), 1);
    rs.append(s.fetch_more(id, 100).await.unwrap());
    let ids: Vec<_> = (0..25).map(|r| rs.rows.value(r, 0).unwrap()).collect();
    assert_eq!(ids, (1..=25).map(DbValue::Int).collect::<Vec<_>>());
}

/// Asked at once, so it often gets there before the statement starts.
#[tokio::test]
async fn cancelling_a_statement_that_is_about_to_start_is_not_forgotten() {
    let mut session = session_with(&["CREATE TABLE t (id INTEGER)"]).await;
    let endless = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) \
                   SELECT count(*) FROM n";
    let write = format!("INSERT INTO t {endless}");
    for i in 0..200 {
        let sql = if i % 2 == 0 { endless } else { &write };
        let cancel = session.cancel_handle();
        let running = session.execute(sql, QueryOptions::default());
        let both = async { tokio::join!(running, cancel.cancel()) };
        let limit = std::time::Duration::from_secs(10);
        let (result, _) = tokio::time::timeout(limit, both).await.expect("forgotten");
        assert!(matches!(result, Err(DbError::Cancelled)), "{result:?}");
        assert_eq!(count(session.as_mut(), "SELECT 7").await, DbValue::Int(7));
    }
    let rows = count(session.as_mut(), "SELECT count(*) FROM t").await;
    assert_eq!(rows, DbValue::Int(0));
}

/// What it was for has ended, and this read gives other rows if it is repeated.
#[tokio::test]
async fn cancelling_when_nothing_runs_does_not_end_the_open_read() {
    let mut session = session_with(&["CREATE TABLE t (id INTEGER)"]).await;
    let sql = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 500) \
               SELECT i, random() FROM n";
    let id = open_rows(session.as_mut(), sql, 100).await.more.unwrap().id;
    session.cancel_handle().cancel().await.unwrap();
    let page = session.fetch_more(id, 100).await.unwrap();
    assert_eq!(page.rows.len(), 100);
}
