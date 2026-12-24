//! What cannot be undone: a `COMMIT` whose answer says nothing, and the steps that go outside
//! the transaction. Ignored by default:
//! `DBCRAFT_TEST_PG_URL=postgres://user:pass@host:5432/db cargo test -p dbcraft-postgres --test final_steps_live -- --ignored`
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dbcraft_core::domain::schema::*;
use dbcraft_core::services::MigrationGuard;
use dbcraft_core::{
    apply_row_edits, ConnectionConfig, DatabaseDriver, DatabaseSession, DbError, DbValue,
    ExecutionOutcome, QueryOptions, TxState,
};
use dbcraft_postgres::PostgresDriver;
use dbcraft_schema::{apply_migration, Migration, MigrationResult};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use turn::Turn;

mod turn;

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

async fn text(session: &mut Session, sql: &str) -> String {
    match session.execute(sql, QueryOptions::default()).await {
        Ok(ExecutionOutcome::Rows(result)) => match result.rows.value(0, 0) {
            Some(DbValue::Text(text)) => text,
            other => format!("{other:?}"),
        },
        other => panic!("{other:?}\n{sql}"),
    }
}

/// Passes everything on. But once the server has run the chosen statement, it keeps the answer
/// and sends the one of a pooler that lost its server.
struct Pooler {
    port: u16,
    chosen: Chosen,
}

/// Statements that have to go by in this order, up to the one whose answer is lost.
type Chosen = Arc<Mutex<Vec<&'static str>>>;

const LOST: &[u8] = b"SFATAL\0VFATAL\0C08P01\0Mserver closed the connection unexpectedly\0\0";

impl Pooler {
    async fn to(address: String) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let chosen = Chosen::default();
        let shared = Arc::clone(&chosen);
        tokio::spawn(async move {
            while let Ok((near, _)) = listener.accept().await {
                let far = TcpStream::connect(&address).await.unwrap();
                tokio::spawn(relay(near, far, Arc::clone(&shared)));
            }
        });
        Self { port, chosen }
    }

    fn lose_the_answer_to(&self, statement: &'static str) {
        self.lose_the_last_answer(&[statement]);
    }

    fn lose_the_last_answer(&self, statements: &[&'static str]) {
        *self.chosen.lock().unwrap() = statements.to_vec();
    }
}

/// The messages that a client sends at once, each one with its type.
fn split(mut messages: &[u8]) -> Vec<(u8, &[u8])> {
    let mut found = Vec::new();
    while let [kind, a, b, c, d, ..] = *messages {
        let end = 1 + u32::from_be_bytes([a, b, c, d]) as usize;
        let (message, rest) = messages.split_at_checked(end).unwrap_or((messages, &[]));
        found.push((kind, message));
        messages = rest;
    }
    found
}

async fn relay(mut near: TcpStream, mut far: TcpStream, chosen: Chosen) -> Option<()> {
    let (mut asked, mut answered) = (vec![0u8; 65536], vec![0u8; 65536]);
    let mut prepared = false;
    loop {
        tokio::select! {
            n = near.read(&mut asked) => {
                let asked = &asked[..n.ok().filter(|n| *n > 0)?];
                let messages = split(asked);
                // Only the message that has it counts: others can travel with it.
                let last = {
                    let mut chosen = chosen.lock().unwrap();
                    let next = chosen.first().and_then(|text| {
                        let has = |m: &[u8]| m.windows(text.len()).any(|w| w == text.as_bytes());
                        messages.iter().find(|(_, message)| has(message))
                    });
                    if next.is_some() {
                        chosen.remove(0);
                    }
                    next.filter(|_| chosen.is_empty()).map(|(kind, _)| *kind)
                };
                far.write_all(asked).await.ok()?;
                // It goes in a simple query, or is first parsed and later executed.
                prepared |= last == Some(b'P');
                let executes = messages.iter().any(|(kind, _)| *kind == b'E');
                if last == Some(b'Q') || (prepared && executes) {
                    loop {
                        let n = far.read(&mut answered).await.ok().filter(|n| *n > 0)?;
                        // Ready for the next one: it has finished.
                        if n >= 6 && answered[n - 6] == b'Z' {
                            break;
                        }
                    }
                    let mut message = vec![b'E'];
                    message.extend(u32::try_from(LOST.len() + 4).unwrap().to_be_bytes());
                    message.extend(LOST);
                    near.write_all(&message).await.ok()?;
                    return None;
                }
            }
            n = far.read(&mut answered) => {
                near.write_all(&answered[..n.ok().filter(|n| *n > 0)?]).await.ok()?;
            }
        }
    }
}

async fn through_a_pooler() -> (Pooler, ConnectionConfig) {
    let mut config = config();
    let url = config.url.take().unwrap();
    let address = url.split('@').nth(1).unwrap().split('/').next().unwrap();
    let pooler = Pooler::to(address.to_string()).await;
    config.url = Some(url.replacen(address, &format!("127.0.0.1:{}", pooler.port), 1));
    (pooler, config)
}

const TABLE: [&str; 2] = [
    "CREATE SCHEMA dbc_test_final",
    "CREATE TABLE dbc_test_final.t (id int PRIMARY KEY, old text)",
];
const COUNT: &str = "SELECT count(*)::text FROM dbc_test_final.t";

async fn plan(session: &mut Session, change: impl FnOnce(&mut SchemaModel)) -> Migration {
    let base = session.read_schema().await.unwrap();
    let mut design = base.clone();
    change(&mut design);
    let options = MigrationOptions {
        concurrent_indexes: true,
        ..MigrationOptions::default()
    };
    Migration::new(base, design, options)
}

async fn apply(
    session: &mut Session,
    migration: &Migration,
) -> Result<MigrationResult, MigrationError> {
    let plan = &migration.plan;
    let confirmed: Vec<_> = plan.destructive.iter().map(|d| d.object.clone()).collect();
    apply_migration(session.as_mut(), migration, &confirmed).await
}

fn table(model: &mut SchemaModel) -> &mut Table {
    let mut tables = model.tables.iter_mut();
    let found = tables.find(|t| t.name.schema == "dbc_test_final");
    found.unwrap()
}

/// The server may still be saving when the client is told that nobody knows.
async fn wait_for_rows(session: &mut Session, expected: &str) {
    for _ in 0..500 {
        if text(session, COUNT).await == expected {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never saved: {expected}");
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn a_migration_whose_commit_gets_a_fatal_answer_may_be_applied() {
    let _turn = Turn::take();
    let mut session = open(&config()).await;
    for sql in TABLE {
        run(&mut session, sql).await;
    }
    let (pooler, far) = through_a_pooler().await;
    let mut lost = open(&far).await;
    let migration = plan(&mut lost, |m| table(m).columns.retain(|c| c.name != "old")).await;
    // Reading the schema again also ends with one.
    pooler.lose_the_last_answer(&["DROP COLUMN", "COMMIT"]);
    let error = apply(&mut lost, &migration).await.unwrap_err();
    assert!(error.is_uncertain(), "{error}");
    assert!(!error.to_string().contains("No se cambió nada"), "{error}");

    let mut model = session.read_schema().await.unwrap();
    assert_eq!(table(&mut model).columns.len(), 1, "it was applied");
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn consoles_and_cell_edits_never_say_that_it_was_not_saved() {
    let _turn = Turn::take();
    let mut session = open(&config()).await;
    for sql in TABLE {
        run(&mut session, sql).await;
    }
    let (pooler, far) = through_a_pooler().await;
    let insert = |id: i32| format!("INSERT INTO dbc_test_final.t VALUES ({id}, 'a')");
    let check = |error: DbError| {
        assert!(matches!(error, DbError::Unconfirmed(_)), "{error}");
        let told = error.to_string();
        assert!(told.contains("No se sabe si"), "{told}");
        for wrong in ["No se aplicó", "revertir"] {
            assert!(!told.contains(wrong), "{told}");
        }
    };

    let mut console = open(&far).await;
    run(&mut console, "BEGIN").await;
    run(&mut console, &insert(1)).await;
    pooler.lose_the_answer_to("COMMIT");
    let result = console.execute("COMMIT", QueryOptions::default()).await;
    check(result.unwrap_err());
    assert_eq!(console.tx_state(), TxState::Idle);
    wait_for_rows(&mut session, "1").await;

    for (id, end) in [(2, ""), (3, " RETURNING id")] {
        let mut console = open(&far).await;
        pooler.lose_the_answer_to("INSERT");
        let sql = insert(id) + end;
        let result = console.execute(&sql, QueryOptions::default()).await;
        check(result.unwrap_err());
        wait_for_rows(&mut session, &id.to_string()).await;
    }

    // A query that writes ends its own transaction.
    run(
        &mut session,
        "CREATE FUNCTION dbc_test_final.add() RETURNS int LANGUAGE sql AS \
         'INSERT INTO dbc_test_final.t VALUES (4, NULL) RETURNING id'",
    )
    .await;
    let mut console = open(&far).await;
    pooler.lose_the_answer_to("COMMIT");
    let query = "SELECT dbc_test_final.add()";
    let result = console.execute(query, QueryOptions::default()).await;
    check(result.unwrap_err());
    wait_for_rows(&mut session, "4").await;

    let mut grid = open(&far).await;
    pooler.lose_the_answer_to("COMMIT");
    check(
        apply_row_edits(grid.as_mut(), &[insert(5)])
            .await
            .unwrap_err(),
    );
    wait_for_rows(&mut session, "5").await;
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn what_the_server_undoes_is_still_told_as_such() {
    let _turn = Turn::take();
    let mut session = open(&config()).await;
    for sql in TABLE {
        run(&mut session, sql).await;
    }
    run(
        &mut session,
        "CREATE TABLE dbc_test_final.child (id int REFERENCES dbc_test_final.t \
         DEFERRABLE INITIALLY DEFERRED)",
    )
    .await;
    let orphan = "INSERT INTO dbc_test_final.child VALUES (9)".to_string();
    let error = apply_row_edits(session.as_mut(), &[orphan]).await;
    let error = error.unwrap_err();
    assert!(matches!(error, DbError::Query(_)), "{error}");

    // Lost in the middle of a transaction: nothing was saved, and nothing failed to be undone.
    let (pooler, far) = through_a_pooler().await;
    let mut grid = open(&far).await;
    pooler.lose_the_answer_to("INSERT");
    let insert = "INSERT INTO dbc_test_final.t VALUES (1, 'a')".to_string();
    let error = apply_row_edits(grid.as_mut(), &[insert]).await;
    let told = error.unwrap_err().to_string();
    assert!(told.contains("No se aplicó ningún cambio"), "{told}");
    assert!(!told.contains("revertir"), "{told}");
    assert_eq!(text(&mut session, COUNT).await, "0");
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn there_is_no_doubt_about_what_only_reads() {
    let _turn = Turn::take();
    let mut session = open(&config()).await;
    for sql in TABLE {
        run(&mut session, sql).await;
    }
    run(
        &mut session,
        "INSERT INTO dbc_test_final.t SELECT g FROM generate_series(1, 20) g",
    )
    .await;
    let (pooler, far) = through_a_pooler().await;
    let mut read_only = far.clone();
    read_only.read_only = true;
    for (sql, lost) in [
        ("EXPLAIN DELETE FROM dbc_test_final.t", "EXPLAIN"),
        ("PREPARE p AS SELECT 1", "PREPARE"),
        ("SELECT id FROM dbc_test_final.t", "COMMIT"),
        ("TABLE dbc_test_final.t", "COMMIT"),
        ("VALUES (1)", "COMMIT"),
    ] {
        for config in [&far, &read_only] {
            // With all the rows, and with some left.
            for max_rows in [5, 100] {
                let mut console = open(config).await;
                pooler.lose_the_answer_to(lost);
                let options = QueryOptions {
                    max_rows,
                    ..QueryOptions::default()
                };
                let error = console.execute(sql, options).await.unwrap_err();
                assert!(!matches!(error, DbError::Unconfirmed(_)), "{sql}: {error}");
            }
        }
    }
    // This one does run what it explains.
    let mut console = open(&far).await;
    pooler.lose_the_answer_to("EXPLAIN");
    let sql = "EXPLAIN ANALYZE DELETE FROM dbc_test_final.t";
    let error = console.execute(sql, QueryOptions::default()).await;
    let error = error.unwrap_err();
    assert!(matches!(error, DbError::Unconfirmed(_)), "{error}");
    wait_for_rows(&mut session, "0").await;
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn after_a_rejected_commit_there_is_doubt_again() {
    let _turn = Turn::take();
    let mut session = open(&config()).await;
    for sql in TABLE {
        run(&mut session, sql).await;
    }
    run(
        &mut session,
        "CREATE TABLE dbc_test_final.child (id int REFERENCES dbc_test_final.t \
         DEFERRABLE INITIALLY DEFERRED)",
    )
    .await;
    let (pooler, far) = through_a_pooler().await;
    let mut console = open(&far).await;
    run(&mut console, "BEGIN").await;
    run(&mut console, "INSERT INTO dbc_test_final.child VALUES (9)").await;
    let result = console.execute("COMMIT", QueryOptions::default()).await;
    assert!(matches!(result, Err(DbError::Query(_))), "{result:?}");

    pooler.lose_the_answer_to("INSERT");
    let sql = "INSERT INTO dbc_test_final.t SELECT g FROM generate_series(1, 3) g RETURNING id";
    let one = QueryOptions {
        max_rows: 1,
        ..QueryOptions::default()
    };
    let error = console.execute(sql, one).await.unwrap_err();
    assert!(matches!(error, DbError::Unconfirmed(_)), "{error}");
    wait_for_rows(&mut session, "3").await;
}

/// Applies the plan while another session makes it wait, and marks the connection as production
/// in the meantime.
async fn mark_while_it_waits(
    blocker: &mut Session,
    block: &[&str],
    change: impl FnOnce(&mut SchemaModel),
) -> MigrationError {
    let config = config();
    let mut session = open(&config).await;
    let migration = plan(&mut session, change).await;
    for sql in block {
        run(blocker, sql).await;
    }
    let mine = "SELECT pg_backend_pid()::text";
    let pid = text(&mut session, mine).await;
    let waiting = format!(
        "SELECT count(*)::text FROM pg_stat_activity \
         WHERE pid = {pid} AND wait_event_type = 'Lock'"
    );
    let applying = tokio::spawn(async move { apply(&mut session, &migration).await });
    let mut watcher = open(&config).await;
    while text(&mut watcher, &waiting).await == "0" {
        assert!(!applying.is_finished(), "{:?}", applying.await);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let mut production = config.clone();
    production.color_tag = Some("prod".to_string());
    MigrationGuard::connection_saved(&production);
    run(blocker, "ROLLBACK").await;
    applying.await.unwrap().unwrap_err()
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn becoming_production_while_waiting_stops_what_goes_before_the_transaction() {
    let _turn = Turn::take();
    let mut session = open(&config()).await;
    for sql in [
        TABLE[0],
        "CREATE TYPE dbc_test_final.e AS ENUM ('a')",
        "CREATE TABLE dbc_test_final.t (id int, e dbc_test_final.e)",
    ] {
        run(&mut session, sql).await;
    }
    let change = |m: &mut SchemaModel| {
        let mut enums = m.enums.iter_mut();
        let states = enums.find(|e| e.name.schema == "dbc_test_final").unwrap();
        states.values.push("b".to_string());
        // Using it is what takes the new value out of the transaction.
        table(m).columns[1].default = Some("'b'::dbc_test_final.e".to_string());
    };
    let of_the_table = ["BEGIN", "LOCK TABLE dbc_test_final.t"];
    let of_the_step = ["BEGIN", "ALTER TYPE dbc_test_final.e ADD VALUE 'z'"];
    for block in [of_the_table, of_the_step] {
        let error = mark_while_it_waits(&mut session, &block, change).await;
        let told = error.to_string();
        assert!(told.contains("producción"), "{told}");
        assert!(told.contains("No se cambió nada"), "{told}");
        let values = "SELECT enum_range(NULL::dbc_test_final.e)::text";
        assert_eq!(text(&mut session, values).await, "{a}", "{block:?}");
    }
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn becoming_production_stops_the_next_step_after_the_transaction() {
    let _turn = Turn::take();
    let mut session = open(&config()).await;
    for sql in TABLE {
        run(&mut session, sql).await;
    }
    let index = |name: &str, column: &str| Index {
        id: ObjectId::generate(),
        name: name.to_string(),
        unique: false,
        parts: vec![IndexPart {
            key: IndexKey::Column(column.to_string()),
            descending: false,
        }],
        predicate: None,
        method: None,
        native: None,
    };
    // An index built without blocking waits for everybody who could be reading.
    let block = [
        "BEGIN ISOLATION LEVEL REPEATABLE READ",
        "SELECT 1 FROM dbc_test_final.t",
    ];
    let error = mark_while_it_waits(&mut session, &block, |m| {
        let indexes = [index("one", "id"), index("two", "old")];
        table(m).indexes.extend(indexes);
    })
    .await;
    let told = error.to_string();
    assert!(told.contains("producción"), "{told}");
    assert!(told.contains("Queda aplicado"), "{told}");
    let made = "SELECT string_agg(indexrelid::regclass::text, ' ') FROM pg_index \
                WHERE indrelid = 'dbc_test_final.t'::regclass AND NOT indisprimary";
    assert_eq!(text(&mut session, made).await, "dbc_test_final.one");
}
