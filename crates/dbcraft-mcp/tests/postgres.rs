//! Sessions over the standard streams against a real PostgreSQL server:
//! `DBCRAFT_TEST_PG_URL=postgres://user:pass@host:5432/db cargo test -p dbcraft-mcp -- --ignored`
mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::{allow, Client, Folder};
use dbcraft_core::{AgentAccess, ConnectionConfig, DatabaseDriver, DatabaseSession, QueryOptions};
use dbcraft_postgres::PostgresDriver;
use dbcraft_storage::AgentOutcome;
use serde_json::json;

/// Without its password, which travels apart as it would from the credential vault.
fn config() -> (ConnectionConfig, String) {
    let url = std::env::var("DBCRAFT_TEST_PG_URL").expect("DBCRAFT_TEST_PG_URL is not set");
    let mut config = ConnectionConfig::postgres("pg", "", 0, "", "", None);
    config.url = Some(url);
    config.move_url_password_to_secret();
    let password = config
        .password
        .take()
        .expect("the URL must have a password");
    (config, password)
}

fn server() -> PathBuf {
    let folder = Path::new(env!("CARGO_BIN_EXE_dbcraft-mcp"))
        .parent()
        .unwrap();
    let name = format!("test_vault{}", std::env::consts::EXE_SUFFIX);
    let path = folder.join("examples").join(name);
    assert!(
        path.is_file(),
        "run first: cargo build -p dbcraft-mcp --examples"
    );
    path
}

async fn run(session: &mut Box<dyn DatabaseSession>, sql: &str) {
    let result = session.execute(sql, QueryOptions::default()).await;
    result.unwrap_or_else(|e| panic!("{sql}: {e}"));
}

/// Looks for the password in everything the process and the record leave behind.
fn assert_no_trace(folder: &Folder, texts: &[&str], password: &str) {
    for text in texts {
        assert!(!text.contains(password), "the password leaked");
    }
    for file in std::fs::read_dir(&folder.0).unwrap() {
        let path = file.unwrap().path();
        let bytes = std::fs::read(&path).unwrap();
        let found = bytes
            .windows(password.len())
            .any(|w| w == password.as_bytes());
        assert!(!found, "the password is in {}", path.display());
    }
}

#[tokio::test]
#[ignore = "needs a PostgreSQL server"]
async fn a_whole_session_without_ever_showing_the_password() {
    let (config, password) = config();
    let mut open = config.clone();
    open.password = Some(password.clone());
    let mut session = PostgresDriver::new().open_session(&open).await.unwrap();
    for sql in [
        "DROP SCHEMA IF EXISTS mcp_session CASCADE",
        "CREATE SCHEMA mcp_session",
        "CREATE TABLE mcp_session.t (id int PRIMARY KEY, name text, price numeric(10,2))",
        "INSERT INTO mcp_session.t VALUES (1, 'ana', 1.10), (2, NULL, NULL)",
    ] {
        run(&mut session, sql).await;
    }

    let folder = Folder::new();
    let store = folder.store();
    allow(&store, &config, AgentAccess::Read);
    let mut client = Client::start(&server(), &folder, &password);
    client.call("list_connections", json!({})).ok();
    let schema = json!({ "connection": "pg", "filter": "mcp_session." });
    let schema = client.call("describe_schema", schema).ok().data;
    assert_eq!(schema["objects"][0]["columns"][2]["type"], "numeric(10,2)");

    let mut query = |tool: &str, sql: &str| {
        client.call(
            tool,
            json!({ "connection": "pg", "sql": sql, "timeout_seconds": 2 }),
        )
    };
    let rows = query("run_read_query", "SELECT * FROM mcp_session.t ORDER BY id").ok();
    assert_eq!(
        rows.data["rows"],
        json!([[1, "ana", "1.10"], [2, null, null]])
    );
    let plan = query("explain_query", "SELECT * FROM mcp_session.t").ok();
    assert!(plan.data["plan"].to_string().contains("Seq Scan"));
    for sql in [
        "INSERT INTO mcp_session.t VALUES (3)",
        "WITH x AS (DELETE FROM mcp_session.t RETURNING 1) SELECT * FROM x",
        "SELECT 1; COMMIT; DROP TABLE mcp_session.t",
        "SELECT set_config('transaction_read_only', 'off', false)",
        "COPY mcp_session.t TO PROGRAM 'true'",
        "SELECT pg_read_file('postgresql.conf')",
        "CREATE TABLE mcp_session.u ()",
        "SELECT no_existe",
    ] {
        query("run_read_query", sql).error();
        query("explain_query", sql).error();
    }
    // Whatever the agent itself writes goes masked to the record.
    query(
        "run_read_query",
        &format!("SELECT 'password={password}' AS x"),
    )
    .ok();
    let draft = json!({ "wanted_connection": "pg", "engine": "sqlite" });
    client.call("draft_migration", draft).ok();

    let record = format!("{:?}", store.list_agent_activity(100).unwrap());
    assert_no_trace(&folder, &[&record], &password);
    // The answer to the query of the agent that had it is not a leak.
    let others = client.output.lines().filter(|l| !l.contains("password="));
    client.output = others.map(|line| format!("{line}\n")).collect();
    // An engine quotes what it does not understand, even if it is the password.
    let sql = format!("SELECT '{password}'::int");
    let quoted = client
        .call("run_read_query", json!({ "connection": "pg", "sql": sql }))
        .error();
    assert!(quoted.data["engine_message"].to_string().contains("***"));
    let errors = client.finish();
    assert_eq!(errors, "");
    assert!(!client.output.contains(&password));

    // Fails with a division by zero unless the table is as it was.
    let intact = "SELECT 1 / (count(*) = 2)::int FROM mcp_session.t";
    run(&mut session, intact).await;
    run(&mut session, "DROP SCHEMA mcp_session CASCADE").await;
    session.close().await.unwrap();
}

#[test]
#[ignore = "needs a PostgreSQL server"]
fn failed_connections_do_not_show_the_password() {
    let wrong = "Cl4ve-unica-equivocada";
    let (good, _) = config();
    let mut unreachable = good.clone();
    unreachable.id = uuid::Uuid::new_v4();
    unreachable.name = "lejos".to_string();
    unreachable.url = Some("postgres://dbcraft@127.0.0.1:1/x?sslmode=disable".to_string());
    let folder = Folder::new();
    let store = folder.store();
    allow(&store, &good, AgentAccess::Read);
    allow(&store, &unreachable, AgentAccess::Read);
    let mut client = Client::start(&server(), &folder, wrong);
    for connection in ["pg", "lejos"] {
        let arguments = json!({ "connection": connection });
        client.call("describe_schema", arguments).error();
        let arguments = json!({ "connection": connection, "sql": "SELECT 1" });
        client.call("run_read_query", arguments).error();
    }
    let errors = client.finish();
    let record = format!("{:?}", store.list_agent_activity(100).unwrap());
    assert_no_trace(&folder, &[&client.output, &errors, &record], wrong);
}

#[tokio::test]
#[ignore = "needs a PostgreSQL server"]
async fn cancelling_reaches_the_database() {
    let (config, password) = config();
    let mut open = config.clone();
    open.password = Some(password.clone());
    let mut session = PostgresDriver::new().open_session(&open).await.unwrap();
    let folder = Folder::new();
    let store = folder.store();
    allow(&store, &config, AgentAccess::Read);
    let mut client = Client::start(&server(), &folder, &password);
    for sql in [
        "DROP TABLE IF EXISTS mcp_cancel",
        "CREATE TABLE mcp_cancel ()",
    ] {
        run(&mut session, sql).await;
    }
    let sql = "SELECT count(*), (SELECT count(*) FROM mcp_cancel)
        FROM generate_series(1, 1000000000000)";
    let arguments = json!({ "connection": "pg", "sql": sql, "timeout_seconds": 30 });
    let id = client.start_call("run_read_query", arguments);

    // A transaction locks what it reads until it ends.
    let running = "SELECT 1 / count(*) FROM pg_locks WHERE relation = 'mcp_cancel'::regclass
        AND pid <> pg_backend_pid()";
    let deadline = Instant::now() + Duration::from_secs(10);
    // Fails with a division by zero while there is nothing running.
    let mut wait_until = async |expected: bool| {
        while session
            .execute(running, QueryOptions::default())
            .await
            .is_ok()
            != expected
        {
            assert!(Instant::now() < deadline, "running should be {expected}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    wait_until(true).await;
    client.cancel(id);
    wait_until(false).await;
    assert_eq!(client.receive_within(Duration::from_millis(300)), None);
    client.finish();
    let entry = store.list_agent_activity(1).unwrap().remove(0);
    assert_eq!(entry.outcome, AgentOutcome::Cancelled);
    run(&mut session, "DROP TABLE mcp_cancel").await;
}
