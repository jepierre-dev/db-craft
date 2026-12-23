//! Against a real PostgreSQL server, ignored by default. Everything lives in a schema of its own
//! (`dbcraft_test_*`), which is dropped at the end:
//! `DBCRAFT_TEST_PG_URL=postgres://user:pass@host:5432/db cargo test -p dbcraft-postgres --test schema_cache_live -- --ignored`
use std::time::Duration;

use dbcraft_core::domain::schema::{MigrationError, MigrationOptions};
use dbcraft_core::services::{MigrationGuard, Refresh, SchemaCache};
use dbcraft_core::{
    ConnectionConfig, DatabaseDriver, DatabaseSession, ExecutionOutcome, QueryOptions,
};
use dbcraft_postgres::PostgresDriver;
use dbcraft_schema::{apply_migration, Migration};

/// The version covers the whole database, so these tests take turns.
static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

type Session = Box<dyn DatabaseSession>;

fn config() -> ConnectionConfig {
    let url = std::env::var("DBCRAFT_TEST_PG_URL").expect("DBCRAFT_TEST_PG_URL is not set");
    let mut config = ConnectionConfig::postgres("live", "", 0, "", "", None);
    config.url = Some(url);
    config.move_url_password_to_secret();
    config
}

async fn open(config: &ConnectionConfig) -> Session {
    PostgresDriver::new().open_session(config).await.unwrap()
}

async fn run(session: &mut Session, sql: &str) {
    let result = session.execute(sql, QueryOptions::default()).await;
    result.unwrap_or_else(|e| panic!("{e}\n{sql}"));
}

async fn drop_schema(session: &mut Session, schema: &str) {
    run(session, "SET client_min_messages = warning").await;
    run(session, &format!("DROP SCHEMA IF EXISTS {schema} CASCADE")).await;
}

/// `@` stands for the schema. After each one, the version has to be another.
const CHANGES: &[&str] = &[
    "CREATE SCHEMA @",
    "CREATE TABLE @.t (id integer PRIMARY KEY, a text, n integer NOT NULL)",
    "ALTER TABLE @.t ADD COLUMN b varchar(20)",
    "ALTER TABLE @.t RENAME COLUMN b TO c",
    "ALTER TABLE @.t ALTER COLUMN c SET NOT NULL",
    "ALTER TABLE @.t ALTER COLUMN c DROP NOT NULL",
    "ALTER TABLE @.t ALTER COLUMN c TYPE varchar(30)",
    "ALTER TABLE @.t ALTER COLUMN c SET DEFAULT 'x'",
    "ALTER TABLE @.t ALTER COLUMN c SET DEFAULT 'y'",
    "ALTER TABLE @.t ALTER COLUMN c DROP DEFAULT",
    "ALTER TABLE @.t ALTER COLUMN c SET STATISTICS 50",
    "ALTER TABLE @.t ALTER COLUMN n ADD GENERATED ALWAYS AS IDENTITY",
    "ALTER TABLE @.t ADD CONSTRAINT positive CHECK (id > 0) NOT VALID",
    "ALTER TABLE @.t VALIDATE CONSTRAINT positive",
    "ALTER TABLE @.t RENAME CONSTRAINT positive TO more",
    "ALTER TABLE @.t DROP CONSTRAINT more",
    "CREATE INDEX i ON @.t (a)",
    "ALTER INDEX @.i RENAME TO j",
    "ALTER TABLE @.t CLUSTER ON j",
    "DROP INDEX @.j",
    "ALTER TABLE @.t SET (fillfactor = 70)",
    "ALTER TABLE @.t REPLICA IDENTITY FULL",
    "ALTER TABLE @.t ENABLE ROW LEVEL SECURITY",
    "CREATE POLICY p ON @.t USING (id > 0)",
    "ALTER POLICY p ON @.t USING (id > 1)",
    "COMMENT ON TABLE @.t IS 'x'",
    "COMMENT ON TABLE @.t IS 'y'",
    "COMMENT ON COLUMN @.t.a IS 'x'",
    "COMMENT ON TABLE @.t IS NULL",
    "CREATE TYPE @.e AS ENUM ('a')",
    "ALTER TYPE @.e ADD VALUE 'b'",
    "ALTER TYPE @.e RENAME VALUE 'b' TO 'c'",
    "CREATE DOMAIN @.d AS text",
    "ALTER DOMAIN @.d SET DEFAULT 'x'",
    "ALTER DOMAIN @.d ADD CONSTRAINT long CHECK (length(VALUE) > 1)",
    "CREATE TYPE @.c AS (a integer)",
    "ALTER TYPE @.c ADD ATTRIBUTE b integer",
    "CREATE SEQUENCE @.s",
    "ALTER SEQUENCE @.s INCREMENT 5",
    "ALTER SEQUENCE @.s OWNED BY @.t.id",
    "ALTER SEQUENCE @.s OWNED BY NONE",
    "CREATE FUNCTION @.f() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN new; END'",
    "CREATE OR REPLACE FUNCTION @.f() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN old; END'",
    "CREATE TRIGGER tr BEFORE INSERT ON @.t FOR EACH ROW EXECUTE FUNCTION @.f()",
    "ALTER TABLE @.t DISABLE TRIGGER tr",
    "CREATE VIEW @.v AS SELECT a FROM @.t",
    "CREATE OR REPLACE VIEW @.v AS SELECT a || 'x' AS a FROM @.t",
    "CREATE RULE r AS ON DELETE TO @.t DO INSTEAD NOTHING",
    "CREATE STATISTICS @.st ON a, c FROM @.t",
    "CREATE TABLE @.parts (id integer) PARTITION BY RANGE (id)",
    "CREATE TABLE @.part PARTITION OF @.parts FOR VALUES FROM (1) TO (9)",
    "ALTER TABLE @.parts DETACH PARTITION @.part",
    "CREATE EXTENSION hstore SCHEMA @",
    "ALTER EXTENSION hstore ADD TABLE @.part",
    "ALTER EXTENSION hstore DROP TABLE @.part",
    "ALTER TABLE @.t RENAME TO u",
    "DROP SCHEMA @ CASCADE",
];

#[tokio::test]
#[ignore = "needs DBCRAFT_TEST_PG_URL"]
async fn every_kind_of_change_is_noticed_and_rows_are_not() {
    let _turn = TURN.lock().await;
    let schema = "dbcraft_test_version";
    let (mut session, mut other) = (open(&config()).await, open(&config()).await);
    drop_schema(&mut other, schema).await;
    let mut last = session.schema_version().await.unwrap().unwrap();
    for sql in CHANGES {
        run(&mut other, &sql.replace('@', schema)).await;
        let version = session.schema_version().await.unwrap().unwrap();
        assert_ne!(version, last, "{sql}");
        last = version;
    }

    for sql in [
        "CREATE SCHEMA @",
        "CREATE TABLE @.t (id serial PRIMARY KEY, a text)",
    ] {
        run(&mut other, &sql.replace('@', schema)).await;
    }
    let cache = SchemaCache::default();
    let refresh = cache.refresh(session.as_mut()).await.unwrap();
    assert!(matches!(refresh, Refresh::Updated(_)));
    for sql in [
        "INSERT INTO @.t (a) SELECT i::text FROM generate_series(1, 5000) i",
        "UPDATE @.t SET a = 'x'",
        "ANALYZE @.t",
        "VACUUM @.t",
        "CREATE TEMP TABLE mine (id serial PRIMARY KEY, a text DEFAULT 'x', CHECK (id > 0))",
        "CREATE TEMP VIEW my_view AS SELECT a FROM mine",
        "DROP TABLE mine CASCADE",
    ] {
        run(&mut other, &sql.replace('@', schema)).await;
        let refresh = cache.refresh(session.as_mut()).await.unwrap();
        assert!(matches!(refresh, Refresh::Unchanged(_)), "{sql}");
    }

    // What is not committed is invisible to the others, and is not kept by its own session.
    run(&mut other, "BEGIN").await;
    run(
        &mut other,
        &format!("ALTER TABLE {schema}.t ADD COLUMN b text"),
    )
    .await;
    assert_eq!(other.schema_version().await.unwrap(), None);
    assert!(cache.refresh(other.as_mut()).await.is_err());
    let refresh = cache.refresh(session.as_mut()).await.unwrap();
    assert!(matches!(refresh, Refresh::Unchanged(_)));
    run(&mut other, "COMMIT").await;
    let refresh = cache.refresh(session.as_mut()).await.unwrap();
    assert!(matches!(refresh, Refresh::Updated(_)));
    let model = session.read_schema().await.unwrap();
    assert_eq!(*cache.get().unwrap().model, model);
    drop_schema(&mut other, schema).await;
}

#[tokio::test]
#[ignore = "needs DBCRAFT_TEST_PG_URL"]
async fn an_open_session_obeys_a_restriction_at_once() {
    let _turn = TURN.lock().await;
    let schema = "dbcraft_test_guard";
    let config = config();
    let (mut production, mut read_only) = (config.clone(), config.clone());
    production.color_tag = Some("prod".to_string());
    read_only.read_only = true;
    let mut other = open(&config).await;
    drop_schema(&mut other, schema).await;
    run(&mut other, &format!("CREATE SCHEMA {schema}")).await;
    run(&mut other, &format!("CREATE TABLE {schema}.t (a text)")).await;
    let base = other.read_schema().await.unwrap();
    let mut design = base.clone();
    let mut tables = design.tables.iter_mut();
    let table = tables.find(|t| t.name.schema == schema).unwrap();
    table.columns[0].nullable = false;
    let options = MigrationOptions {
        lock_timeout_ms: 60_000,
        ..Default::default()
    };
    let migration = Migration::new(base.clone(), design, options);

    for (restricted, reason) in [(&production, "producción"), (&read_only, "solo lectura")] {
        let mut session = open(&config).await;
        MigrationGuard::connection_saved(restricted);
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
    }

    // Marked while the plan waits for a table: it was authorized, but nothing is final yet.
    let mut session = open(&config).await;
    run(&mut other, "BEGIN").await;
    run(&mut other, &format!("LOCK TABLE {schema}.t")).await;
    let mark = async {
        let waiting = format!(
            "SELECT 1 FROM pg_locks WHERE NOT granted AND relation = '{schema}.t'::regclass"
        );
        loop {
            match other.execute(&waiting, QueryOptions::default()).await {
                Ok(ExecutionOutcome::Rows(found)) if !found.rows.is_empty() => break,
                Ok(_) => tokio::time::sleep(Duration::from_millis(20)).await,
                Err(error) => panic!("{error}"),
            }
        }
        MigrationGuard::connection_saved(&production);
        run(&mut other, "COMMIT").await;
    };
    let (result, ()) = tokio::join!(apply_migration(session.as_mut(), &migration, &[]), mark);
    let error = result.unwrap_err().to_string();
    assert!(
        error.contains("producción") && error.contains("siguen como estaban"),
        "{error}"
    );
    assert_eq!(other.read_schema().await.unwrap(), base);

    MigrationGuard::connection_saved(&config);
    let mut session = open(&config).await;
    apply_migration(session.as_mut(), &migration, &[])
        .await
        .unwrap();
    drop_schema(&mut other, schema).await;
}

#[tokio::test]
#[ignore = "needs DBCRAFT_TEST_PG_URL"]
async fn the_search_path_follows_the_session() {
    let _turn = TURN.lock().await;
    let schema = "dbcraft_test_search_path";
    let mut session = open(&config()).await;
    drop_schema(&mut session, schema).await;
    assert_eq!(session.search_path().await.unwrap(), ["public"]);
    run(&mut session, &format!("CREATE SCHEMA {schema}")).await;
    run(&mut session, "BEGIN").await;
    let set = format!("SET search_path = {schema}, does_not_exist, public");
    run(&mut session, &set).await;
    assert_eq!(session.search_path().await.unwrap(), [schema, "public"]);
    run(&mut session, "ROLLBACK").await;
    assert_eq!(session.search_path().await.unwrap(), ["public"]);
    drop_schema(&mut session, schema).await;
}
