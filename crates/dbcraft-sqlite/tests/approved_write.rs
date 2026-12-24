//! Changes that the user approved, all or nothing, against files of SQLite.
use std::ops::Range;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dbcraft_core::{
    split_statements, ApprovedWrite, CommitPermit, ConnectionConfig, DatabaseDriver, DbError,
    EngineKind, WriteError, WriteLimits, WriteReport, WriteSession,
};
use dbcraft_sqlite::SqliteDriver;
use rusqlite::Connection;

const LIMITS: WriteLimits = WriteLimits {
    max_rows: Some(10),
    lock_timeout: Duration::from_millis(400),
    statement_timeout: Duration::from_secs(30),
    total_timeout: Duration::from_secs(60),
};
/// It never ends by itself.
const ENDLESS: &str = "UPDATE p SET a = (WITH RECURSIVE n(i) AS \
                       (SELECT 1 UNION ALL SELECT i + 1 FROM n) SELECT count(*) FROM n)";

type Outcome = Result<WriteReport, WriteError>;

struct Shop(PathBuf);

impl Shop {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("dbcraft-write-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let shop = Self(dir);
        shop.other()
            .execute_batch(
                "CREATE TABLE p (id INTEGER PRIMARY KEY, a TEXT);
                 CREATE TABLE c (p INTEGER REFERENCES p (id) DEFERRABLE INITIALLY DEFERRED);
                 INSERT INTO p VALUES (1, 'x'), (2, 'y'), (3, 'z');",
            )
            .unwrap();
        shop
    }

    fn file(&self) -> PathBuf {
        self.0.join("data.db")
    }

    fn config(&self) -> ConnectionConfig {
        let mut config = ConnectionConfig::sqlite_file("shop", self.file().to_str().unwrap());
        config.color_tag = Some("dev".to_string());
        config
    }

    /// Another program that uses the same file.
    fn other(&self) -> Connection {
        Connection::open(self.file()).unwrap()
    }

    async fn writer(&self) -> Box<dyn WriteSession> {
        SqliteDriver::new()
            .open_writer(&self.config())
            .await
            .unwrap()
    }

    async fn write_with(&self, sql: &str, limits: WriteLimits) -> Outcome {
        let writer = self.writer().await;
        writer.write(approve(sql, limits), Arc::new(Yes)).await
    }

    async fn write(&self, sql: &str) -> Outcome {
        self.write_with(sql, LIMITS).await
    }

    /// Everything there is, to see that nothing changed.
    fn state(&self) -> String {
        let sql = "SELECT (SELECT group_concat(sql) FROM sqlite_master) || \
                   (SELECT group_concat(id || a) FROM p) || (SELECT count(*) FROM c)";
        self.other().query_row(sql, [], |row| row.get(0)).unwrap()
    }
}

impl Drop for Shop {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn approve(sql: &str, limits: WriteLimits) -> ApprovedWrite {
    let found = split_statements(sql, EngineKind::Sqlite);
    let ranges: Vec<Range<usize>> = found.iter().map(|s| s.start..s.end).collect();
    ApprovedWrite::new(sql.into(), EngineKind::Sqlite, ranges, limits).unwrap()
}

struct Yes;

impl CommitPermit for Yes {
    fn authorize_commit(&self) -> Result<(), String> {
        Ok(())
    }
}

/// Does something when it is asked, and counts how many times it was.
struct Asked<F>(F, AtomicUsize);

impl<F: Fn() -> Result<(), String> + Send + Sync> CommitPermit for Asked<F> {
    fn authorize_commit(&self) -> Result<(), String> {
        self.1.fetch_add(1, Ordering::SeqCst);
        (self.0)()
    }
}

fn asked<F: Fn() -> Result<(), String> + Send + Sync>(answer: F) -> Arc<Asked<F>> {
    Arc::new(Asked(answer, AtomicUsize::new(0)))
}

/// The statement that failed and why.
fn undone(outcome: Outcome) -> (Option<usize>, DbError) {
    match outcome {
        Err(WriteError::Undone { statement, error }) => (statement, error),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn it_runs_what_was_shown_and_tells_the_rows() {
    for wal in [false, true] {
        let shop = Shop::new();
        if wal {
            let mode = shop.other().pragma_update(None, "journal_mode", "wal");
            mode.unwrap();
        }
        let sql = "-- año\r\nINSERT INTO p (a) VALUES ('ñ;\r\n'), ('b') RETURNING id;\r\n\
                   CREATE TABLE nueva (x);\n/* nada */ UPDATE p SET a = a WHERE id = 99;\n\
                   DELETE FROM p WHERE id < 3";
        let report = shop.write(sql).await.unwrap();
        assert_eq!(report.affected, [Some(2), None, Some(0), Some(2)]);
        let kept = "SELECT a FROM p WHERE id = 4";
        let kept: String = shop.other().query_row(kept, [], |r| r.get(0)).unwrap();
        assert_eq!(kept, "ñ;\r\n");
        shop.other().execute_batch("DROP TABLE nueva").unwrap();
    }
}

#[tokio::test]
async fn any_failure_undoes_everything() {
    let shop = Shop::new();
    shop.other()
        .execute_batch(
            "CREATE TABLE strict (x UNIQUE ON CONFLICT ROLLBACK);
             INSERT INTO strict VALUES (1);
             CREATE TABLE guarded (x);
             CREATE TRIGGER g BEFORE INSERT ON guarded
             BEGIN SELECT RAISE(ROLLBACK, 'no quiero'); END;",
        )
        .unwrap();
    let before = shop.state();
    for (last, statement, reason) in [
        ("INSERT INTO p VALUES (1, 'x')", Some(2), "UNIQUE"),
        ("INSERT INTO missing VALUES (1)", Some(2), "no such table"),
        // Checked at the end.
        ("INSERT INTO c VALUES (99)", None, "FOREIGN KEY"),
        // These end the transaction by themselves.
        ("INSERT INTO strict VALUES (1)", Some(2), "UNIQUE"),
        ("INSERT INTO guarded VALUES (1)", Some(2), "no quiero"),
    ] {
        let sql = format!("DELETE FROM p WHERE id = 3; CREATE TABLE n (x); {last}");
        let (at, error) = undone(shop.write(&sql).await);
        assert_eq!(at, statement, "{last}: {error}");
        assert!(error.to_string().contains(reason), "{last}: {error}");
        assert_eq!(shop.state(), before, "{last}");
    }
}

#[tokio::test]
async fn the_maximum_of_rows_counts_all_the_statements() {
    let shop = Shop::new();
    let before = shop.state();
    let limits = |max_rows| WriteLimits { max_rows, ..LIMITS };
    let sql = "UPDATE p SET a = 'n'; DELETE FROM p WHERE id < 3";
    match shop.write_with(sql, limits(Some(4))).await {
        Err(WriteError::TooManyRows { affected, max }) => assert_eq!((affected, max), (5, 4)),
        other => panic!("{other:?}"),
    }
    assert_eq!(shop.state(), before);
    let (_, error) = undone(shop.write_with(sql, limits(None)).await);
    assert!(error.to_string().contains("máximo de filas"), "{error}");
    assert_eq!(shop.state(), before);

    assert!(shop.write_with(sql, limits(Some(5))).await.is_ok());
    let structure = "CREATE TABLE n (x)";
    assert!(shop.write_with(structure, limits(None)).await.is_ok());
}

#[tokio::test]
async fn nothing_runs_if_one_statement_is_not_admitted() {
    let shop = Shop::new();
    let before = shop.state();
    for wrong in [
        "COMMIT",
        "SAVEPOINT a",
        "PRAGMA foreign_keys = OFF",
        "ATTACH 'other.db' AS other",
        "SELECT 1",
        "INSERT OR ROLLBACK INTO p VALUES (1, 'x')",
        "DROP TRIGGER g",
        "DELETE FROM p WHERE id = ?1",
        "VACUUM",
    ] {
        let sql = format!("DELETE FROM p; {wrong}");
        let (at, error) = undone(shop.write(&sql).await);
        assert!(matches!(error, DbError::Blocked(_)), "{wrong}: {error}");
        assert_eq!(at, Some(1), "{wrong}");
        assert_eq!(shop.state(), before, "{wrong}");
    }
    // Two passed off as one.
    let sql = "DELETE FROM p; DELETE FROM c";
    let whole: Vec<_> = std::iter::once(0..sql.len()).collect();
    let change = ApprovedWrite::new(sql.into(), EngineKind::Sqlite, whole, LIMITS).unwrap();
    let outcome = shop.writer().await.write(change, Arc::new(Yes)).await;
    let (_, error) = undone(outcome);
    assert!(error.to_string().contains("más de una"), "{error}");
    assert_eq!(shop.state(), before);
}

#[tokio::test]
async fn the_permit_has_the_last_word() {
    let shop = Arc::new(Shop::new());
    let before = shop.state();
    let (seen, expected) = (Arc::clone(&shop), before.clone());
    let no = asked(move || {
        assert_eq!(seen.state(), expected, "nobody sees it yet");
        Err("el permiso cambió".to_string())
    });
    let change = approve("DELETE FROM p", LIMITS);
    let outcome = shop.writer().await.write(change, no.clone()).await;
    assert!(
        matches!(&outcome, Err(WriteError::Withdrawn(reason)) if reason == "el permiso cambió"),
        "{outcome:?}"
    );
    assert_eq!(no.1.load(Ordering::SeqCst), 1);
    assert_eq!(shop.state(), before);

    // It is not asked about what already failed.
    let change = approve("DELETE FROM missing", LIMITS);
    undone(shop.writer().await.write(change, no.clone()).await);
    assert_eq!(no.1.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn cancelling_works_at_any_moment_before_the_commit() {
    let shop = Shop::new();
    let before = shop.state();
    let sql = format!("DELETE FROM p WHERE id = 1; {ENDLESS}");

    // Before it starts.
    let writer = shop.writer().await;
    writer.cancel_handle().cancel().await.unwrap();
    let outcome = writer.write(approve("DELETE FROM p", LIMITS), Arc::new(Yes));
    let (_, error) = undone(outcome.await);
    assert!(matches!(error, DbError::Cancelled), "{error}");

    // Once, at moments that also fall between two statements.
    for micros in (0..40).map(|i| i * 150) {
        let writer = shop.writer().await;
        let cancel = writer.cancel_handle();
        let writing = tokio::spawn(writer.write(approve(&sql, LIMITS), Arc::new(Yes)));
        let start = Instant::now();
        while start.elapsed() < Duration::from_micros(micros) {
            std::hint::spin_loop();
        }
        cancel.cancel().await.unwrap();
        let (_, error) = undone(writing.await.unwrap());
        assert!(matches!(error, DbError::Cancelled), "{error}");
        assert_eq!(shop.state(), before);
    }

    // While the permit is read.
    let writer = shop.writer().await;
    let cancel = writer.cancel_handle();
    let runtime = tokio::runtime::Handle::current();
    let permit = asked(move || {
        runtime.block_on(cancel.cancel()).unwrap();
        Ok(())
    });
    let outcome = writer.write(approve("DELETE FROM p", LIMITS), permit).await;
    let (_, error) = undone(outcome);
    assert!(matches!(error, DbError::Cancelled), "{error}");
    assert_eq!(shop.state(), before);
}

#[tokio::test]
async fn nobody_waiting_for_it_undoes_it() {
    let shop = Shop::new();
    let before = shop.state();
    let writer = shop.writer().await;
    let writing = writer.write(approve(ENDLESS, LIMITS), Arc::new(Yes));
    let dropped = tokio::time::timeout(Duration::from_millis(100), writing).await;
    assert!(dropped.is_err());
    // The file is free again.
    let other = shop.other();
    other.busy_timeout(Duration::from_secs(20)).unwrap();
    other.execute_batch("BEGIN IMMEDIATE; ROLLBACK").unwrap();
    assert_eq!(shop.state(), before);
}

#[tokio::test]
async fn it_takes_no_longer_than_allowed() {
    let shop = Shop::new();
    let before = shop.state();
    let short = Duration::from_millis(200);
    for limits in [
        WriteLimits {
            statement_timeout: short,
            ..LIMITS
        },
        WriteLimits {
            total_timeout: short,
            ..LIMITS
        },
    ] {
        let sql = format!("DELETE FROM p WHERE id = 1; {ENDLESS}");
        let (at, error) = undone(shop.write_with(&sql, limits).await);
        assert_eq!(at, Some(1));
        assert!(error.to_string().contains("más de lo permitido"), "{error}");
        assert_eq!(shop.state(), before);
    }
}

#[tokio::test]
async fn another_program_writing_makes_it_give_up_soon() {
    let shop = Shop::new();
    let before = shop.state();
    let other = shop.other();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    let start = Instant::now();
    let (at, error) = undone(shop.write("DELETE FROM p").await);
    assert!(start.elapsed() >= LIMITS.lock_timeout);
    assert_eq!(at, None);
    assert!(error.to_string().contains("Otro programa"), "{error}");
    assert_eq!(shop.state(), before);

    // The wait can be cancelled too.
    let writer = shop.writer().await;
    let cancel = writer.cancel_handle();
    let patient = WriteLimits {
        lock_timeout: Duration::from_secs(60),
        ..LIMITS
    };
    let writing = tokio::spawn(writer.write(approve("DELETE FROM p", patient), Arc::new(Yes)));
    tokio::time::sleep(Duration::from_millis(50)).await;
    cancel.cancel().await.unwrap();
    let (_, error) = undone(writing.await.unwrap());
    assert!(matches!(error, DbError::Cancelled), "{error}");
}

/// Without WAL, whoever is reading keeps others from saving.
#[tokio::test]
async fn while_the_commit_waits_the_permit_is_asked_again_and_it_can_be_stopped() {
    let shop = Shop::new();
    let before = shop.state();
    let reader = shop.other();
    let read = || {
        let read = "BEGIN; SELECT count(*) FROM p";
        reader.execute_batch(read).unwrap();
    };
    let patient = WriteLimits {
        lock_timeout: Duration::from_secs(60),
        ..LIMITS
    };
    let sql = "DELETE FROM p WHERE id = 1";
    let start = |permit: Arc<dyn CommitPermit>| {
        let (writer, change) = (shop.writer(), approve(sql, patient));
        async move {
            let writer = writer.await;
            let cancel = writer.cancel_handle();
            (tokio::spawn(writer.write(change, permit)), cancel)
        }
    };
    let several = |permit: &AtomicUsize| permit.load(Ordering::SeqCst) >= 3;

    read();
    let permit = asked(|| Ok(()));
    let (writing, cancel) = start(permit.clone()).await;
    while !several(&permit.1) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    cancel.cancel().await.unwrap();
    let (_, error) = undone(writing.await.unwrap());
    assert!(matches!(error, DbError::Cancelled), "{error}");

    // The permission goes away during the wait.
    let left = AtomicUsize::new(3);
    let permit = asked(move || match left.fetch_sub(1, Ordering::SeqCst) {
        1 => Err("ya no".to_string()),
        _ => Ok(()),
    });
    let (writing, _) = start(permit).await;
    let outcome = writing.await.unwrap();
    assert!(
        matches!(outcome, Err(WriteError::Withdrawn(_))),
        "{outcome:?}"
    );

    // It gives up.
    let (at, error) = undone(shop.write(sql).await);
    assert!(at.is_none() && error.to_string().contains("Otro programa"));
    reader.execute_batch("COMMIT").unwrap();
    assert_eq!(shop.state(), before);

    // Or the reader ends.
    read();
    let permit = asked(|| Ok(()));
    let (writing, _) = start(permit.clone()).await;
    while !several(&permit.1) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    reader.execute_batch("COMMIT").unwrap();
    assert_eq!(writing.await.unwrap().unwrap().affected, [Some(1)]);
    assert_ne!(shop.state(), before);
}

#[tokio::test]
async fn it_only_opens_what_agents_may_change() {
    let shop = Shop::new();
    let refusal = |config: ConnectionConfig| async move {
        let opened = SqliteDriver::new().open_writer(&config).await;
        opened.err().expect("refused")
    };
    let mut production = shop.config();
    production.color_tag = Some("prod".to_string());
    let mut read_only = shop.config();
    read_only.read_only = true;
    for config in [
        production,
        read_only,
        ConnectionConfig::sqlite_memory("memory"),
    ] {
        let error = refusal(config).await;
        assert!(matches!(error, DbError::Blocked(_)), "{error}");
    }

    let mut missing = shop.config();
    missing.database = shop.0.join("missing.db").to_str().unwrap().to_string();
    let error = refusal(missing).await.to_string();
    assert!(!error.contains("missing"), "{error}");
    assert_eq!(std::fs::read_dir(&shop.0).unwrap().count(), 1);
}

/// Whatever the moment, what is said is what happened, and what comes after is left alone.
#[tokio::test]
async fn cancelling_at_the_very_end_never_lies() {
    let shop = Shop::new();
    let count = || {
        let sql = "SELECT count(*) - 3 FROM p";
        let found = shop.other().query_row(sql, [], |row| row.get::<_, i64>(0));
        found.unwrap()
    };
    let limits = WriteLimits {
        max_rows: Some(1_000),
        ..LIMITS
    };
    let sql = "INSERT INTO p (a) WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n \
               WHERE i < 1000) SELECT 'new' FROM n";
    let begin = Instant::now();
    shop.write_with(sql, limits).await.unwrap();
    let usual = begin.elapsed().max(Duration::from_millis(2));
    let (mut saved, mut cancelled) = (1, 0);
    for i in 0..200 {
        let writer = shop.writer().await;
        let cancel = writer.cancel_handle();
        let writing = tokio::spawn(writer.write(approve(sql, limits), Arc::new(Yes)));
        let begin = Instant::now();
        // It sleeps for longer than asked for: another thread has to look at the clock.
        let wait = usual * (i % 40) / 20;
        let late = tokio::task::spawn_blocking(move || {
            while begin.elapsed() < wait {
                std::hint::spin_loop();
            }
        });
        late.await.unwrap();
        cancel.cancel().await.unwrap();
        match writing.await.unwrap() {
            Ok(_) => saved += 1,
            outcome => {
                assert!(matches!(undone(outcome).1, DbError::Cancelled), "{i}");
                cancelled += 1;
            }
        }
        // It has ended: there is nothing left to stop.
        cancel.cancel().await.unwrap();
        assert_eq!(count(), saved * 1_000, "{i}");
    }
    assert!(saved > 1 && cancelled > 0, "{saved} {cancelled}");
}
