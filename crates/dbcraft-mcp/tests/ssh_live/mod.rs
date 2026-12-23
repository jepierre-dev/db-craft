//! The server as another process, a real database and an SSH server between them.
use std::path::Path;
use std::time::{Duration, Instant};

use dbcraft_core::{
    AgentAccess, ConnectionConfig, DatabaseDriver, HostKeyStore, QueryOptions, SshAuthMethod,
};
use dbcraft_postgres::PostgresDriver;
use dbcraft_storage::{AgentOutcome, AppStore};
use serde_json::json;

use crate::common::{allow, Client, Folder, SSH_PASSWORD};
use crate::support::server::{Setup, TestServer};
use crate::support::{self, keys};

/// Through the server, and with the password of the database apart.
fn config(server: &TestServer) -> (ConnectionConfig, String) {
    let url = std::env::var("DBCRAFT_TEST_PG_URL").expect("DBCRAFT_TEST_PG_URL is not set");
    let mut config = ConnectionConfig::postgres("pg", "", 0, "", "", None);
    config.url = Some(url);
    config.move_url_password_to_secret();
    config.ssh = Some(support::config(server, SshAuthMethod::Password));
    let password = config.password.take();
    (config, password.expect("the URL must have a password"))
}

fn start(folder: &Folder, password: &str) -> Client {
    let name = format!("examples/test_vault{}", std::env::consts::EXE_SUFFIX);
    let program = Path::new(env!("CARGO_BIN_EXE_dbcraft-mcp")).with_file_name(name);
    let advice = "run first: cargo build -p dbcraft-mcp --examples";
    assert!(program.is_file(), "{advice}");
    Client::start(&program, folder, password)
}

fn allow_everything(store: &AppStore, server: &TestServer, config: &ConnectionConfig) {
    allow(store, config, AgentAccess::Read);
    let key = keys::fingerprint(&server.host_key);
    let hosts = store.host_keys().unwrap();
    hosts.trust("127.0.0.1", server.port, &key).unwrap();
}

/// Neither secret is in what the server wrote, its record or its files.
fn assert_no_trace(folder: &Folder, texts: &[&str], password: &str) {
    for secret in [password, SSH_PASSWORD] {
        assert!(texts.iter().all(|t| !t.contains(secret)), "a secret leaked");
        for file in std::fs::read_dir(&folder.0).unwrap() {
            let bytes = std::fs::read(file.unwrap().path()).unwrap();
            let mut parts = bytes.windows(secret.len());
            assert!(!parts.any(|part| part == secret.as_bytes()), "on disk");
        }
    }
}

fn opened(server: &TestServer) -> usize {
    let log = server.log();
    log.iter()
        .filter(|event| event.starts_with("open "))
        .count()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a PostgreSQL server"]
async fn an_allowed_connection_works_through_the_tunnel() {
    let server = TestServer::start(Setup::default()).await;
    let (config, password) = config(&server);
    let folder = Folder::new();
    let store = folder.store();
    allow_everything(&store, &server, &config);
    let mut client = start(&folder, &password);

    let query = |sql: &str| json!({ "connection": "pg", "sql": sql });
    let rows = client.call("run_read_query", query("SELECT 40 + 2")).ok();
    assert_eq!(rows.data["rows"], json!([[42]]));
    let filter = json!({ "connection": "pg", "filter": "nada_se_llama_asi" });
    client.call("describe_schema", filter).ok();
    let write = query("CREATE TABLE mcp_ssh ()");
    client.call("run_read_query", write).error();
    assert_eq!(opened(&server), 3, "nothing goes directly");
    let record = format!("{:?}", store.list_agent_activity(10).unwrap());
    assert_no_trace(&folder, &[&client.output, &record], &password);

    // An engine quotes what it does not understand, even if the agent wrote a secret there.
    let quoted = query(&format!("SELECT '{SSH_PASSWORD}'::int"));
    let quoted = client.call("run_read_query", quoted).error();
    assert!(quoted.data["engine_message"].to_string().contains("***"));
    assert!(!client.output.contains(SSH_PASSWORD));
    assert_eq!(client.finish(), "");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a PostgreSQL server"]
async fn a_cut_in_the_middle_of_a_query_is_told_and_repeats_nothing() {
    let server = TestServer::start(Setup::default()).await;
    let (config, password) = config(&server);
    let mut direct = config.clone();
    (direct.ssh, direct.password) = (None, Some(password.clone()));
    let mut session = PostgresDriver::new().open_session(&direct).await.unwrap();
    for sql in ["DROP TABLE IF EXISTS mcp_cut", "CREATE TABLE mcp_cut ()"] {
        session.execute(sql, QueryOptions::default()).await.unwrap();
    }
    let folder = Folder::new();
    let store = folder.store();
    allow_everything(&store, &server, &config);
    let mut client = start(&folder, &password);

    let sql = "SELECT count(*), (SELECT count(*) FROM mcp_cut)
        FROM generate_series(1, 1000000000000)";
    // PostgreSQL does not notice the cut: the query goes on, with its lock, until this time.
    let endless = json!({ "connection": "pg", "sql": sql, "timeout_seconds": 10 });
    client.start_call("run_read_query", endless);
    // A division by zero until the query has a lock on what it reads.
    let running = "SELECT 1 / count(*) FROM pg_locks WHERE relation = 'mcp_cut'::regclass
        AND pid <> pg_backend_pid()";
    let deadline = Instant::now() + Duration::from_secs(10);
    let options = QueryOptions::default;
    while session.execute(running, options()).await.is_err() {
        assert!(Instant::now() < deadline, "the query did not start");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let before = opened(&server);
    server.crash();
    let begin = Instant::now();
    let answer = crate::common::Answer::from(client.receive()).error();
    assert!(begin.elapsed() < Duration::from_secs(5));
    assert!(answer.notes.contains("Se perdió la conexión"), "{answer:?}");
    assert!(answer.notes.contains("No se ha repetido"));
    assert_eq!(opened(&server), before);
    let entry = store.list_agent_activity(1).unwrap().remove(0);
    assert_eq!(entry.outcome, AgentOutcome::Failed);

    // The next call logs in again.
    let query = json!({ "connection": "pg", "sql": "SELECT 1" });
    client.call("run_read_query", query).ok();
    let errors = client.finish();
    let record = format!("{:?}", store.list_agent_activity(10).unwrap());
    assert_no_trace(&folder, &[&client.output, &errors, &record], &password);
    let sql = "DROP TABLE mcp_cut";
    session.execute(sql, options()).await.unwrap();
}
