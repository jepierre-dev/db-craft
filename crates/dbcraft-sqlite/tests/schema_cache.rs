use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use dbcraft_core::domain::schema::{MigrationError, MigrationOptions};
use dbcraft_core::services::{MigrationGuard, Refresh, SchemaCache};
use dbcraft_core::{ConnectionConfig, DatabaseDriver, DatabaseSession, QueryOptions};
use dbcraft_schema::{apply_migration, Migration};
use dbcraft_sqlite::SqliteDriver;

type Session = Box<dyn DatabaseSession>;

async fn open(config: &ConnectionConfig) -> Session {
    SqliteDriver::new().open_session(config).await.unwrap()
}

async fn run(session: &mut Session, sql: &str) {
    let result = session.execute(sql, QueryOptions::default()).await;
    result.unwrap_or_else(|e| panic!("{e}\n{sql}"));
}

async fn refresh(cache: &SchemaCache, session: &mut Session) -> Refresh {
    cache.refresh(session.as_mut()).await.unwrap()
}

/// A file of its own for each test, removed at the end.
struct File(ConnectionConfig);

impl File {
    fn new(name: &str) -> Self {
        let file = format!("dbcraft-test-{name}-{}.db", std::process::id());
        let mut config = ConnectionConfig::sqlite_memory("test");
        config.database = std::env::temp_dir()
            .join(file)
            .to_string_lossy()
            .into_owned();
        Self(config)
    }
}

impl Drop for File {
    fn drop(&mut self) {
        // The thread of a session closes the file a little after the session is dropped.
        for _ in 0..100 {
            if std::fs::remove_file(&self.0.database).is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}

#[tokio::test]
async fn it_is_read_again_only_if_somebody_changed_it() {
    let file = File::new("cache");
    let (mut session, mut other) = (open(&file.0).await, open(&file.0).await);
    let cache = SchemaCache::default();
    assert!(cache.get().is_none());
    run(&mut session, "CREATE TABLE t (a TEXT)").await;
    assert!(matches!(
        refresh(&cache, &mut session).await,
        Refresh::Updated(_)
    ));
    let first = cache.get().unwrap();
    std::thread::sleep(Duration::from_millis(20));
    assert!(first.age() >= Duration::from_millis(20));

    run(&mut other, "INSERT INTO t VALUES ('rows do not matter')").await;
    let Refresh::Unchanged(same) = refresh(&cache, &mut session).await else {
        panic!("it was the same");
    };
    assert!(Arc::ptr_eq(&same.model, &first.model));
    // Both get older while this runs, but the one confirmed later is younger by the pause above.
    let confirmed = cache.get().unwrap().age();
    let pause = Duration::from_millis(20);
    assert!(confirmed + pause <= first.age(), "confirmed again");

    for sql in [
        "CREATE INDEX i ON t (a)",
        "ALTER TABLE t ADD COLUMN b TEXT",
        "CREATE VIEW v AS SELECT a FROM t",
        "DROP VIEW v",
    ] {
        run(&mut other, sql).await;
        assert!(
            matches!(refresh(&cache, &mut session).await, Refresh::Updated(_)),
            "{sql}"
        );
        let model = session.read_schema().await.unwrap();
        assert_eq!(*cache.get().unwrap().model, model);
    }
    run(&mut session, "ATTACH ':memory:' AS extra").await;
    assert_eq!(session.schema_version().await.unwrap(), None);
    // Without a version, it is always read.
    assert!(matches!(
        refresh(&cache, &mut session).await,
        Refresh::Updated(_)
    ));
    assert!(matches!(
        refresh(&cache, &mut session).await,
        Refresh::Updated(_)
    ));
}

#[tokio::test]
async fn changes_that_are_not_committed_never_get_in() {
    let mut session = open(&ConnectionConfig::sqlite_memory("m")).await;
    let cache = SchemaCache::default();
    refresh(&cache, &mut session).await;
    run(&mut session, "BEGIN").await;
    run(&mut session, "CREATE TABLE t (a TEXT)").await;
    assert_eq!(session.schema_version().await.unwrap(), None);
    assert!(cache.refresh(session.as_mut()).await.is_err());
    assert!(cache.get().unwrap().model.tables.is_empty());
    run(&mut session, "ROLLBACK").await;
    // The same count as before undoing, with another table.
    run(&mut session, "CREATE TABLE u (a TEXT)").await;
    refresh(&cache, &mut session).await;
    assert_eq!(cache.get().unwrap().model.tables[0].name.name, "u");
}

#[tokio::test]
async fn whoever_reads_never_waits_for_a_refresh() {
    let file = File::new("busy");
    let (mut a, mut b) = (open(&file.0).await, open(&file.0).await);
    let cache = SchemaCache::default();
    refresh(&cache, &mut a).await;
    // The first one cannot end until this change does, however fast it is.
    run(&mut a, "PRAGMA busy_timeout = 600000").await;
    run(&mut b, "BEGIN EXCLUSIVE").await;
    run(&mut b, "CREATE TABLE t (a TEXT)").await;
    let (first, ()) = tokio::join!(cache.refresh(a.as_mut()), async {
        let second = cache.refresh(b.as_mut()).await;
        assert!(matches!(second.unwrap(), Refresh::InProgress));
        let meanwhile = cache.get().unwrap();
        assert!(meanwhile.model.tables.is_empty(), "the previous one");
        run(&mut b, "COMMIT").await;
    });
    assert!(matches!(first.unwrap(), Refresh::Updated(_)));
    assert_eq!(cache.get().unwrap().model.tables.len(), 1);

    // Abandoned halfway, it does not block the next one.
    {
        let mut abandoned = std::pin::pin!(cache.refresh(a.as_mut()));
        let waker = std::task::Waker::noop();
        let mut context = std::task::Context::from_waker(waker);
        let _ = abandoned.as_mut().poll(&mut context);
    }
    assert!(!matches!(
        refresh(&cache, &mut b).await,
        Refresh::InProgress
    ));
}

#[tokio::test]
async fn a_schema_over_the_limit_is_returned_but_not_kept() {
    let mut session = open(&ConnectionConfig::sqlite_memory("m")).await;
    let cache = SchemaCache::with_limit(1_000);
    refresh(&cache, &mut session).await;
    assert!(cache.get().is_some());
    for i in 0..10 {
        run(&mut session, &format!("CREATE TABLE t{i} (a TEXT)")).await;
    }
    let Refresh::TooLarge(model) = refresh(&cache, &mut session).await else {
        panic!("too large");
    };
    assert_eq!(model.tables.len(), 10);
    assert!(cache.get().is_none());
}

#[tokio::test]
async fn an_open_session_obeys_a_restriction_at_once() {
    let config = ConnectionConfig::sqlite_memory("m");
    let (mut production, mut read_only) = (config.clone(), config.clone());
    production.color_tag = Some("prod".to_string());
    read_only.read_only = true;
    for (restricted, reason) in [(production, "producción"), (read_only, "solo lectura")] {
        let mut session = open(&config).await;
        run(&mut session, "CREATE TABLE t (a TEXT)").await;
        let base = session.read_schema().await.unwrap();
        let mut design = base.clone();
        design.tables[0].columns[0].nullable = false;
        let migration = Migration::new(base, design, MigrationOptions::default());

        MigrationGuard::connection_saved(&restricted);
        for _ in 0..2 {
            let result = apply_migration(session.as_mut(), &migration, &[]).await;
            let error = result.unwrap_err();
            assert!(
                matches!(&error, MigrationError::Rejected(r) if r.contains(reason)),
                "{error}"
            );
            // Removing the mark is not enough.
            MigrationGuard::connection_saved(&config);
        }
        let mut session = open(&config).await;
        run(&mut session, "CREATE TABLE t (a TEXT)").await;
        assert!(apply_migration(session.as_mut(), &migration, &[])
            .await
            .is_ok());
    }
}
