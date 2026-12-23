//! A result being read by pages must not get in the way of reading or changing the schema, nor
//! be mistaken for a transaction of the user.
use std::time::Duration;

use dbcraft_core::domain::schema::*;
use dbcraft_core::{
    ConnectionConfig, DatabaseDriver, DatabaseSession, DbError, DbValue, EngineKind,
    ExecutionOutcome, OpenRead, QueryOptions, ResultSet, TxState,
};
use dbcraft_schema::{apply_migration, Migration, MigrationResult};
use dbcraft_sqlite::SqliteDriver;

type Session = Box<dyn DatabaseSession>;

const ROWS: &str = "SELECT id FROM items ORDER BY id";
/// It cannot be repeated, so its statement stays open between pages.
const MOVING_ROWS: &str = "SELECT id, random() FROM items ORDER BY id";

async fn session() -> Session {
    let config = ConnectionConfig::sqlite_memory("test");
    let mut session = SqliteDriver::new().open_session(&config).await.unwrap();
    run(&mut session, "CREATE TABLE items (id INTEGER PRIMARY KEY)").await;
    let fill = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 30) \
                INSERT INTO items SELECT i FROM n";
    run(&mut session, fill).await;
    session
}

async fn run(session: &mut Session, sql: &str) {
    let result = session.execute(sql, QueryOptions::default()).await;
    result.unwrap_or_else(|e| panic!("{e}\n{sql}"));
}

async fn read_first_page(session: &mut Session, sql: &str) -> OpenRead {
    let options = QueryOptions {
        max_rows: 10,
        keep_open: Some(Duration::from_secs(60)),
        ..QueryOptions::default()
    };
    page(session.execute(sql, options).await).more.unwrap()
}

fn page(result: Result<ExecutionOutcome, DbError>) -> ResultSet {
    match result {
        Ok(ExecutionOutcome::Rows(rows)) => rows,
        other => panic!("{other:?}"),
    }
}

async fn count(session: &mut Session) -> Option<DbValue> {
    let sql = "SELECT count(*) FROM items";
    let result = session.execute(sql, QueryOptions::default()).await;
    page(result).rows.value(0, 0)
}

async fn add_column(session: &mut Session, name: &str) -> Result<MigrationResult, MigrationError> {
    let base = session.read_schema().await.unwrap();
    let mut design = base.clone();
    design.tables[0].columns.push(Column {
        id: ObjectId::generate(),
        name: name.to_string(),
        column_type: ColumnType {
            logical: LogicalType::from_native(EngineKind::Sqlite, "TEXT"),
            native: "TEXT".to_string(),
        },
        nullable: true,
        default: None,
        identity: None,
        generated: None,
        collation: None,
        extra: None,
        comment: None,
    });
    let migration = Migration::new(base, design, MigrationOptions::default());
    apply_migration(session.as_mut(), &migration, &[]).await
}

#[tokio::test]
async fn reading_the_schema_does_not_lose_the_place_in_a_result() {
    let mut session = session().await;
    let read = read_first_page(&mut session, ROWS).await;
    assert!(session.schema_version().await.unwrap().is_some());
    assert_eq!(session.read_schema().await.unwrap().tables.len(), 1);
    assert_eq!(session.tx_state(), TxState::Idle);
    let next = session.fetch_more(read.id, 10).await.unwrap();
    assert_eq!(next.rows.value(0, 0), Some(DbValue::Int(11)));
}

#[tokio::test]
async fn a_migration_ends_the_open_read_and_is_not_refused_because_of_it() {
    let mut session = session().await;
    for (sql, column) in [(ROWS, "a"), (MOVING_ROWS, "b")] {
        let base = session.read_schema().await.unwrap();
        let design = base.clone();
        let read = read_first_page(&mut session, sql).await;
        // Straight to the driver, without reading the schema in between.
        let plan = Migration::new(base.clone(), design, MigrationOptions::default()).plan;
        let request = MigrationRequest {
            plan,
            expected: base,
            confirmed: Vec::new(),
        };
        session.apply_migration(&request).await.unwrap();
        let ended = session.fetch_more(read.id, 10).await;
        assert!(matches!(ended, Err(DbError::ReadEnded(_))), "{sql}");

        read_first_page(&mut session, sql).await;
        let result = add_column(&mut session, column).await.unwrap();
        assert!(result.differences.structural.is_empty());
        assert_eq!(session.tx_state(), TxState::Idle);
        assert_eq!(count(&mut session).await, Some(DbValue::Int(30)));
    }
}

#[tokio::test]
async fn the_transaction_of_the_user_survives_both() {
    let mut session = session().await;
    for sql in ["BEGIN", "INSERT INTO items VALUES (31)"] {
        run(&mut session, sql).await;
    }
    let read = read_first_page(&mut session, MOVING_ROWS).await;
    let base = session.read_schema().await.unwrap();
    assert_eq!(session.tx_state(), TxState::InTransaction);
    let _ = session.fetch_more(read.id, 10).await;

    let read = read_first_page(&mut session, ROWS).await;
    let plan = Migration::new(base.clone(), base.clone(), MigrationOptions::default()).plan;
    let request = MigrationRequest {
        plan,
        expected: base,
        confirmed: Vec::new(),
    };
    let refused = session.apply_migration(&request).await.unwrap_err();
    assert!(refused.to_string().contains("transacción abierta"));
    assert_eq!(session.tx_state(), TxState::InTransaction);
    assert!(session.fetch_more(read.id, 10).await.is_ok());

    run(&mut session, "ROLLBACK").await;
    assert_eq!(count(&mut session).await, Some(DbValue::Int(30)));
    add_column(&mut session, "a").await.unwrap();
}
