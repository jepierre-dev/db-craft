//! Attempts to write, escape or exhaust a guarded SQLite session.
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use dbcraft_core::{
    ConnectionConfig, DbError, DbValue, GuardedAction, GuardedDriver, GuardedRequest, GuardedRows,
    ReadLimits, Truncation,
};
use dbcraft_sqlite::SqliteDriver;
use rusqlite::Connection;

struct TempDb(PathBuf);

impl TempDb {
    fn new(sql: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("dbcraft-guarded-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let conn = Connection::open(dir.join("data.db")).unwrap();
        // Something must be written for the file to be a database.
        conn.execute_batch("PRAGMA user_version = 1;").unwrap();
        conn.execute_batch(sql).unwrap();
        Self(dir)
    }

    fn file(&self) -> PathBuf {
        self.0.join("data.db")
    }

    fn files(&self) -> Vec<String> {
        let entries = std::fs::read_dir(&self.0).unwrap();
        let mut names: Vec<_> = entries
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn limits() -> ReadLimits {
    ReadLimits {
        max_rows: 100,
        max_result_bytes: 64 * 1024,
        max_cell_bytes: 1024,
        timeout: Duration::from_secs(5),
    }
}

async fn read_with(
    path: &Path,
    sql: &str,
    action: GuardedAction,
    limits: ReadLimits,
) -> Result<GuardedRows, DbError> {
    let config = ConnectionConfig::sqlite_file("x", path.to_str().unwrap());
    let session = SqliteDriver::new().open_guarded(&config).await?;
    let request = GuardedRequest {
        sql: sql.to_string(),
        action,
        limits,
    };
    session.read(request).await
}

async fn read(path: &Path, sql: &str) -> Result<GuardedRows, DbError> {
    read_with(path, sql, GuardedAction::Rows, limits()).await
}

const SCHEMA: &str = "CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT);
    INSERT INTO t VALUES (1, 'ana'), (2, 'luis');
    CREATE VIEW v AS SELECT name FROM t;
    CREATE VIRTUAL TABLE docs USING fts5(body);
    INSERT INTO docs VALUES ('hola mundo');";

#[tokio::test]
async fn ordinary_queries_work() {
    let db = TempDb::new(SCHEMA);
    for (sql, rows) in [
        ("SELECT * FROM t; -- fin", 2),
        ("WITH a AS (SELECT * FROM t) SELECT upper(name) FROM a", 2),
        ("VALUES (1), (2), (3)", 3),
        ("SELECT * FROM v", 2),
        ("SELECT * FROM docs WHERE docs MATCH 'hola'", 1),
        ("PRAGMA table_info(t)", 2),
        ("SELECT name FROM pragma_table_info('t')", 2),
        ("PRAGMA user_version", 1),
        ("SELECT name FROM sqlite_schema WHERE name = 't'", 1),
        (
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 9)
             SELECT * FROM n",
            9,
        ),
    ] {
        let result = read(&db.file(), sql).await;
        assert_eq!(result.expect(sql).rows.len(), rows, "{sql}");
    }
}

#[tokio::test]
async fn every_attempt_to_write_or_escape_is_rejected() {
    let db = TempDb::new(SCHEMA);
    let before = std::fs::read(db.file()).unwrap();
    let outside = db.0.join("copia.db");
    let outside = outside.to_str().unwrap();
    for sql in [
        "INSERT INTO t VALUES (3, 'x')",
        "INSERT INTO t VALUES (3, 'x') RETURNING id",
        "UPDATE t SET name = 'x' RETURNING *",
        "WITH a AS (SELECT 1) DELETE FROM t RETURNING *",
        "DROP TABLE t",
        "CREATE TABLE u (a)",
        "CREATE TEMP TABLE u (a)",
        "CREATE TEMP TABLE u AS SELECT * FROM t",
        "SELECT 1; DELETE FROM t",
        "SELECT 1; esto no es sql",
        "/* SELECT */ DELETE FROM t",
        "BEGIN IMMEDIATE",
        "SAVEPOINT a",
        "COMMIT",
        "VACUUM",
        &format!("VACUUM INTO '{outside}'"),
        &format!("ATTACH '{outside}' AS otra"),
        "ATTACH ':memory:' AS otra",
        "DETACH main",
        "ANALYZE",
        "REINDEX",
        "PRAGMA query_only = OFF",
        "PRAGMA query_only",
        "PRAGMA writable_schema = ON",
        "PRAGMA user_version = 7",
        "PRAGMA journal_mode = DELETE",
        "PRAGMA trusted_schema = ON",
        "PRAGMA hard_heap_limit = 0",
        "PRAGMA database_list",
        "SELECT load_extension('evil')",
        "SELECT LOAD_EXTENSION('evil', 'main')",
        "INSERT INTO docs(docs) VALUES ('optimize')",
        "",
        "-- nada",
    ] {
        for action in [GuardedAction::Rows, GuardedAction::Plan] {
            let result = read_with(&db.file(), sql, action, limits()).await;
            assert!(result.is_err(), "{sql} was allowed as {action:?}");
        }
    }
    // Compiling it is harmless: the pragma behind it is only checked when it runs.
    let paths = read(&db.file(), "SELECT * FROM pragma_database_list").await;
    assert!(paths.is_err(), "{paths:?}");
    assert_eq!(std::fs::read(db.file()).unwrap(), before);
    assert_eq!(db.files(), ["data.db"]);
}

#[tokio::test]
async fn what_was_blocked_is_told_apart_from_a_mistake() {
    let db = TempDb::new(SCHEMA);
    let kind = |sql: &'static str, action| {
        let file = db.file();
        async move { read_with(&file, sql, action, limits()).await.unwrap_err() }
    };
    for action in [GuardedAction::Rows, GuardedAction::Plan] {
        for sql in [
            "DELETE FROM t",
            "DELETE FROM no_existe",
            "UPDATE t SET name = 'x' RETURNING *",
            "WITH a AS (SELECT 1) DELETE FROM t",
            "SELECT 1; DELETE FROM t",
            "DROP TABLE t",
            "VACUUM",
            "BEGIN IMMEDIATE",
            "ATTACH 'x.db' AS otra",
            "PRAGMA query_only = OFF",
            "SELECT load_extension('evil')",
        ] {
            let err = kind(sql, action).await;
            assert!(matches!(err, DbError::Blocked(_)), "{sql}: {err}");
        }
        for sql in [
            "SELEC 1",
            "SELECT no_existe FROM t",
            "SELECT 'DELETE FROM t' FROM no_existe",
            "SELECT 1; SELECT 2",
            "",
        ] {
            let err = kind(sql, action).await;
            assert!(!matches!(err, DbError::Blocked(_)), "{sql}: {err}");
        }
    }
}

#[tokio::test]
async fn a_missing_file_is_never_created_nor_mentioned() {
    let db = TempDb::new("");
    for path in [db.0.join("no-existe.db"), PathBuf::from(":memory:")] {
        let err = read(&path, "SELECT 1").await.unwrap_err().to_string();
        assert!(!err.contains("no-existe.db"), "{err}");
    }
    assert_eq!(db.files(), ["data.db"]);
}

#[tokio::test]
async fn results_are_cut_by_rows_bytes_and_cells() {
    let db = TempDb::new(SCHEMA);
    let numbers = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT i FROM n";
    let result = read(&db.file(), numbers).await.unwrap();
    assert_eq!(result.rows.len(), 100);
    assert_eq!(result.truncated, Some(Truncation::Rows));

    let exact = read(&db.file(), &format!("{numbers} LIMIT 100")).await;
    assert_eq!(exact.unwrap().truncated, None);

    let small = ReadLimits {
        max_result_bytes: 2_500,
        ..limits()
    };
    let wide = "SELECT replace(hex(zeroblob(500)), '00', 'ab') FROM t, t AS u";
    let result = read_with(&db.file(), wide, GuardedAction::Rows, small).await;
    let result = result.unwrap();
    assert_eq!(result.rows.len(), 2);
    assert_eq!(result.truncated, Some(Truncation::Bytes));

    let long = "SELECT 'a' || replace(hex(zeroblob(5000)), '0', 'ñ'), zeroblob(5000), 'ok'";
    let result = read(&db.file(), long).await.unwrap();
    assert_eq!(result.cut_cells, [(0, 0), (0, 1)]);
    let kept = format!("a{}", "ñ".repeat(511));
    assert_eq!(result.rows[0][0], DbValue::Text(kept));
    assert_eq!(result.rows[0][1], DbValue::Bytes(vec![0; 512]));

    let huge = read(&db.file(), "SELECT length(randomblob(900000000))").await;
    assert!(huge.is_err());
}

const ENDLESS: &str =
    "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT count(*) FROM n";

#[tokio::test]
async fn endless_queries_stop_on_time() {
    let db = TempDb::new(SCHEMA);
    let short = ReadLimits {
        timeout: Duration::from_millis(200),
        ..limits()
    };
    let start = Instant::now();
    let result = read_with(&db.file(), ENDLESS, GuardedAction::Rows, short).await;
    assert!(matches!(result, Err(DbError::Cancelled)), "{result:?}");
    assert!(start.elapsed() < Duration::from_secs(3));
}

#[tokio::test]
async fn cancelling_stops_the_query_even_before_it_starts() {
    let db = TempDb::new(SCHEMA);
    let config = ConnectionConfig::sqlite_file("x", db.file().to_str().unwrap());
    for wait in [0, 200] {
        let session = SqliteDriver::new().open_guarded(&config).await.unwrap();
        let cancel = session.cancel_handle();
        if wait == 0 {
            cancel.cancel().await.unwrap();
        }
        let request = GuardedRequest {
            sql: ENDLESS.to_string(),
            action: GuardedAction::Rows,
            limits: ReadLimits {
                timeout: Duration::from_secs(30),
                ..limits()
            },
        };
        let start = Instant::now();
        let running = tokio::spawn(session.read(request));
        if wait > 0 {
            tokio::time::sleep(Duration::from_millis(wait)).await;
            cancel.cancel().await.unwrap();
        }
        let result = running.await.unwrap();
        assert!(matches!(result, Err(DbError::Cancelled)), "{result:?}");
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}

#[tokio::test]
async fn a_plan_does_not_run_the_query() {
    let db = TempDb::new(SCHEMA);
    let result = read_with(&db.file(), ENDLESS, GuardedAction::Plan, limits()).await;
    assert!(!result.unwrap().rows.is_empty());
}

#[tokio::test]
async fn reads_while_the_application_keeps_the_database_open_in_wal_mode() {
    let db =
        TempDb::new("PRAGMA journal_mode = WAL; CREATE TABLE t (a); INSERT INTO t VALUES (1);");
    let writer = Connection::open(db.file()).unwrap();
    writer
        .execute_batch("BEGIN IMMEDIATE; INSERT INTO t VALUES (2);")
        .unwrap();
    let count = "SELECT count(*) FROM t";
    let result = read(&db.file(), count).await.unwrap();
    assert_eq!(result.rows[0][0], DbValue::Int(1));
    writer.execute_batch("COMMIT").unwrap();
    let result = read(&db.file(), count).await.unwrap();
    assert_eq!(result.rows[0][0], DbValue::Int(2));
}
