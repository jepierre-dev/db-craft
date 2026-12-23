//! Reading the catalog while another session drops what is being read. Ignored by default.
//! Everything lives in a schema of its own (`dbcraft_test_race`), which is dropped at the end:
//! `DBCRAFT_TEST_PG_URL=postgres://user:pass@host:5432/db cargo test -p dbcraft-postgres --test schema_race_live -- --ignored`
//!
//! Nothing depends on being fast enough: the other session holds the locks until the reader is
//! waiting for them, with its snapshot already taken.
use std::time::Duration;

use dbcraft_core::domain::schema::{
    MigrationError, MigrationOptions, MigrationRequest, SchemaModel,
};
use dbcraft_core::{
    ConnectionConfig, DatabaseDriver, DatabaseSession, DbValue, ExecutionOutcome, ObjectKind,
    ObjectPath, QueryOptions, TxState,
};
use dbcraft_postgres::PostgresDriver;
use dbcraft_schema::plan_migration;

const SCHEMA: &str = "dbcraft_test_race";

static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

type Session = Box<dyn DatabaseSession>;

async fn open() -> Session {
    let url = std::env::var("DBCRAFT_TEST_PG_URL").expect("DBCRAFT_TEST_PG_URL is not set");
    let mut config = ConnectionConfig::postgres("live", "", 0, "", "", None);
    config.url = Some(url);
    config.move_url_password_to_secret();
    PostgresDriver::new().open_session(&config).await.unwrap()
}

/// Runs a statement, with `@` as the schema, and returns the first value if there is one.
async fn run(session: &mut Session, sql: &str) -> Option<DbValue> {
    let sql = sql.replace('@', SCHEMA);
    match session.execute(&sql, QueryOptions::default()).await {
        Ok(ExecutionOutcome::Rows(found)) => found.rows.value(0, 0),
        Ok(_) => None,
        Err(error) => panic!("{error}\n{sql}"),
    }
}

/// What disappears while it is being read. The first one leaves the table without its default;
/// the second one takes the table, the view and everything else with it.
const DROPS: [&str; 2] = ["DROP FUNCTION @.f() CASCADE", "DROP TABLE @.t CASCADE"];

async fn create(session: &mut Session) {
    drop_all(session).await;
    for sql in [
        "CREATE SCHEMA @",
        "CREATE FUNCTION @.f() RETURNS integer LANGUAGE sql AS 'SELECT 1'",
        "CREATE TABLE @.t (id integer PRIMARY KEY, a integer DEFAULT @.f(), CHECK (id > 0))",
        "CREATE INDEX i ON @.t ((a + 1))",
        "CREATE VIEW @.v AS SELECT a FROM @.t",
        "CREATE TABLE @.kept (a text)",
    ] {
        run(session, sql).await;
    }
}

async fn drop_all(session: &mut Session) {
    run(session, "SET client_min_messages = warning").await;
    run(session, "DROP SCHEMA IF EXISTS @ CASCADE").await;
}

/// Leaves the drop pending, and commits it once somebody waits for the table.
async fn drop_under_a_reader(other: &mut Session, sql: &str, reader: impl std::future::Future) {
    let oid = run(other, "SELECT '@.t'::regclass::oid::bigint").await;
    let waiting = format!(
        "SELECT 1 FROM pg_locks WHERE NOT granted AND relation = {}",
        oid.unwrap().display_compact()
    );
    run(other, "BEGIN").await;
    run(other, sql).await;
    let commit = async {
        while run(other, &waiting).await.is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        run(other, "COMMIT").await;
    };
    let both = async { tokio::join!(reader, commit) };
    let limit = Duration::from_secs(20);
    tokio::time::timeout(limit, both)
        .await
        .expect("nobody waited for the table");
}

fn table() -> ObjectPath {
    ObjectPath::new(ObjectKind::Table, vec![SCHEMA.to_string(), "t".to_string()])
}

fn own(model: SchemaModel) -> SchemaModel {
    let mut model = model;
    model.tables.retain(|t| t.name.schema == SCHEMA);
    model.enums.retain(|e| e.name.schema == SCHEMA);
    model.opaque.retain(|o| o.name.schema == SCHEMA);
    model
}

#[tokio::test]
#[ignore = "needs DBCRAFT_TEST_PG_URL"]
async fn the_schema_is_read_again_if_something_disappears_meanwhile() {
    let _turn = TURN.lock().await;
    let (mut session, mut other) = (open().await, open().await);
    for sql in DROPS {
        create(&mut other).await;
        let read = async {
            let model = session.read_schema().await;
            own(model.unwrap_or_else(|e| panic!("{sql}: {e}")))
        };
        let mut found = None;
        drop_under_a_reader(&mut other, sql, async { found = Some(read.await) }).await;
        let after = own(session.read_schema().await.unwrap());
        assert_eq!(found.unwrap(), after, "{sql}");
    }
    drop_all(&mut other).await;
}

#[tokio::test]
#[ignore = "needs DBCRAFT_TEST_PG_URL"]
async fn the_explorer_and_the_table_view_also_try_again() {
    let _turn = TURN.lock().await;
    let (mut session, mut other) = (open().await, open().await);
    for in_transaction in [false, true] {
        create(&mut other).await;
        if in_transaction {
            run(&mut session, "BEGIN").await;
        }
        let read = async { session.table_details(&table()).await.unwrap() };
        let mut found = None;
        drop_under_a_reader(&mut other, DROPS[0], async { found = Some(read.await) }).await;
        assert_eq!(found.unwrap().columns[1].default_value, None);
        if in_transaction {
            run(&mut session, "COMMIT").await;
        }

        create(&mut other).await;
        let read = async { session.list_children(Some(&table())).await.unwrap() };
        let mut found = None;
        drop_under_a_reader(&mut other, DROPS[0], async { found = Some(read.await) }).await;
        assert_eq!(found.unwrap().len(), 2);
    }
    drop_all(&mut other).await;
}

#[tokio::test]
#[ignore = "needs DBCRAFT_TEST_PG_URL"]
async fn the_transaction_of_the_user_survives() {
    let _turn = TURN.lock().await;
    let (mut session, mut other) = (open().await, open().await);
    for sql in DROPS {
        create(&mut other).await;
        for sql in [
            "BEGIN",
            "SET LOCAL search_path = @",
            "INSERT INTO kept VALUES ('mine')",
        ] {
            run(&mut session, sql).await;
        }
        let read = async { session.read_schema().await.unwrap() };
        drop_under_a_reader(&mut other, sql, async { drop(read.await) }).await;
        assert_eq!(session.tx_state(), TxState::InTransaction);
        run(&mut session, "INSERT INTO kept VALUES ('more')").await;
        run(&mut session, "COMMIT").await;
        let rows = run(&mut other, "SELECT count(*)::text FROM @.kept").await;
        assert_eq!(rows.unwrap().display_compact(), "2");
    }

    // This transaction will always see what is no longer there, so trying again is useless.
    create(&mut other).await;
    run(&mut session, "BEGIN ISOLATION LEVEL REPEATABLE READ").await;
    run(&mut session, "INSERT INTO @.kept VALUES ('mine')").await;
    run(&mut other, DROPS[0]).await;
    let errors = [
        session.read_schema().await.unwrap_err(),
        session.table_details(&table()).await.unwrap_err(),
        session.list_children(Some(&table())).await.unwrap_err(),
    ];
    for error in errors {
        let error = error.to_string();
        assert!(error.contains("Otra sesión"), "{error}");
        assert!(error.contains("cache lookup failed"), "{error}");
    }
    assert_eq!(session.tx_state(), TxState::InTransaction);
    run(&mut session, "INSERT INTO @.kept VALUES ('more')").await;
    run(&mut session, "COMMIT").await;
    let rows = run(&mut other, "SELECT count(*)::text FROM @.kept").await;
    assert_eq!(rows.unwrap().display_compact(), "2");
    drop_all(&mut other).await;
}

#[tokio::test]
#[ignore = "needs DBCRAFT_TEST_PG_URL"]
async fn a_migration_ends_in_a_conflict_and_changes_nothing() {
    let _turn = TURN.lock().await;
    let (mut session, mut other) = (open().await, open().await);
    for sql in DROPS {
        create(&mut other).await;
        let expected = session.read_schema().await.unwrap();
        let mut design = expected.clone();
        let mut tables = design.tables.iter_mut();
        let kept = tables.find(|t| t.name.schema == SCHEMA && t.name.name == "kept");
        kept.unwrap().columns[0].nullable = false;
        let request = MigrationRequest {
            plan: plan_migration(&expected, &design, MigrationOptions::default()),
            expected,
            confirmed: Vec::new(),
        };
        // The plan has nothing to do with `t`, so it only waits for it while verifying.
        let apply = async { session.apply_migration(&request).await.unwrap_err() };
        let mut found = None;
        drop_under_a_reader(&mut other, sql, async { found = Some(apply.await) }).await;
        let error = found.unwrap();
        let MigrationError::Conflict(changes) = &error else {
            panic!("{sql}: {error}");
        };
        let is_named = |name: &str| changes.iter().any(|c| c.contains(name));
        assert!(is_named("dbcraft_test_race.t»"), "{error}");
        assert!(!is_named("kept"), "{error}");
        let after = session.read_schema().await.unwrap();
        let mut tables = after.tables.iter();
        let kept = tables.find(|t| t.name.schema == SCHEMA && t.name.name == "kept");
        assert!(kept.unwrap().columns[0].nullable);
        assert_eq!(session.tx_state(), TxState::Idle);
    }
    drop_all(&mut other).await;
}

/// Starts reading more rows than a page, and returns the read that stays open.
async fn read_a_page(session: &mut Session) -> u64 {
    let options = QueryOptions {
        max_rows: 10,
        keep_open: Some(Duration::from_secs(60)),
        ..QueryOptions::default()
    };
    let sql = "SELECT g FROM generate_series(1, 100) g";
    let Ok(ExecutionOutcome::Rows(found)) = session.execute(sql, options).await else {
        panic!("rows were expected");
    };
    found.more.expect("the read stays open").id
}

#[tokio::test]
#[ignore = "needs DBCRAFT_TEST_PG_URL"]
async fn an_open_read_and_the_retries_do_not_mix_in_the_same_transaction() {
    let _turn = TURN.lock().await;
    let (mut session, mut other) = (open().await, open().await);
    for in_transaction in [false, true] {
        create(&mut other).await;
        if in_transaction {
            run(&mut session, "BEGIN").await;
        }
        run(&mut session, "INSERT INTO @.kept VALUES ('mine')").await;

        // Another page first, which leaves its own savepoint behind if it is not released.
        let id = read_a_page(&mut session).await;
        assert_eq!(session.fetch_more(id, 10).await.unwrap().rows.len(), 10);
        let read = async { session.table_details(&table()).await.unwrap() };
        drop_under_a_reader(&mut other, DROPS[0], async { drop(read.await) }).await;
        assert!(session.fetch_more(id, 10).await.is_err(), "it was closed");

        let id = read_a_page(&mut session).await;
        let read = async { session.read_schema().await.unwrap() };
        drop_under_a_reader(&mut other, DROPS[1], async { drop(read.await) }).await;
        assert!(session.fetch_more(id, 10).await.is_err(), "it was closed");

        // And reading still works afterwards, with everything the user did in place.
        let id = read_a_page(&mut session).await;
        assert_eq!(session.fetch_more(id, 10).await.unwrap().rows.len(), 10);
        run(&mut session, "INSERT INTO @.kept VALUES ('more')").await;
        if in_transaction {
            assert_eq!(session.tx_state(), TxState::InTransaction);
            run(&mut session, "COMMIT").await;
        }
        assert_eq!(session.tx_state(), TxState::Idle);
        let rows = run(&mut other, "SELECT count(*)::text FROM @.kept").await;
        assert_eq!(rows.unwrap().display_compact(), "2");
    }
    drop_all(&mut other).await;
}

#[tokio::test]
#[ignore = "needs DBCRAFT_TEST_PG_URL"]
async fn a_change_left_open_is_explained_instead_of_waited_for() {
    let _turn = TURN.lock().await;
    let (mut session, mut other) = (open().await, open().await);
    create(&mut other).await;
    run(&mut other, "BEGIN").await;
    run(&mut other, "ALTER TABLE @.t ADD COLUMN b integer").await;
    let limit = Duration::from_secs(12);
    let schema = tokio::time::timeout(limit, session.read_schema()).await;
    let schema = schema.expect("the schema waits too long").unwrap_err();
    assert!(schema.to_string().contains("sin terminar"), "{schema}");
    let details = tokio::time::timeout(limit, session.table_details(&table())).await;
    let details = details.expect("the table waits too long").unwrap_err();
    assert!(details.to_string().contains("sin terminar"), "{details}");

    run(&mut other, "COMMIT").await;
    assert_eq!(session.tx_state(), TxState::Idle);
    let columns = session.table_details(&table()).await.unwrap().columns;
    assert_eq!(columns.len(), 3);
    assert!(session.read_schema().await.is_ok());
    drop_all(&mut other).await;
}
