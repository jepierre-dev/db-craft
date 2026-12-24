//! The application and the real server, two processes, over the same local data.
mod common;

use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use common::{allow, Client, Folder, ENDLESS};
use dbcraft_core::{AgentAccess, ConnectionConfig};
use dbcraft_storage::{AppStore, MemorySecretStore};
use rusqlite::Connection;
use serde_json::json;

const SECRET: &str = "clave-inventada";
/// SQLite gives up at 5 seconds: anything close to that means that one was waiting for the other.
const PROMPT: Duration = Duration::from_secs(3);

fn start(folder: &Folder) -> Client {
    Client::start(Path::new(env!("CARGO_BIN_EXE_dbcraft-mcp")), folder, "")
}

fn raw(folder: &Folder) -> Connection {
    Connection::open(folder.0.join("dbcraft.sqlite")).unwrap()
}

fn number(conn: &Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |row| row.get(0)).unwrap()
}

/// As version 0.1.0 writes it over data already updated, with the password in the address.
fn write_old_password(folder: &Folder, id: &str) {
    raw(folder)
        .execute(
            "UPDATE connections SET url = ?1 WHERE id = ?2",
            [&format!("postgres://ana:{SECRET}@db/app"), id],
        )
        .unwrap();
}

fn has_secret(folder: &Folder) -> bool {
    std::fs::read_dir(&folder.0).unwrap().any(|entry| {
        let bytes = std::fs::read(entry.unwrap().path()).unwrap();
        let mut parts = bytes.windows(SECRET.len());
        parts.any(|part| part == SECRET.as_bytes())
    })
}

fn list(client: &mut Client) -> String {
    let answer = client.call("list_connections", json!({})).ok();
    format!("{answer:?}")
}

#[test]
fn only_the_application_protects_old_passwords_and_the_server_goes_on() {
    let folder = Folder::new();
    let shop = ConnectionConfig::postgres("shop", "db", 5432, "app", "ana", None);
    allow(&folder.store(), &shop, AgentAccess::Schema);
    write_old_password(&folder, &shop.id.to_string());
    let conn = raw(&folder);
    // VACUUM changes this counter, and whoever is protecting something changes the version.
    let state = |conn: &Connection| {
        let cookie = number(conn, "PRAGMA schema_version");
        (cookie, number(conn, "PRAGMA user_version"))
    };
    let before = state(&conn);

    let mut client = start(&folder);
    assert!(list(&mut client).contains("shop"));
    assert_eq!(state(&conn), before);
    assert!(
        has_secret(&folder),
        "the server leaves it to the application"
    );

    let begin = Instant::now();
    let app = folder.store();
    assert!(begin.elapsed() < PROMPT, "{:?}", begin.elapsed());
    assert!(state(&conn).0 != before.0, "the file was rewritten");
    assert!(!has_secret(&folder));
    let begin = Instant::now();
    assert!(list(&mut client).contains("shop"));
    assert!(begin.elapsed() < PROMPT, "{:?}", begin.elapsed());
    assert_eq!(app.list_agent_activity(10).unwrap().len(), 2);
    drop(client.finish());
    assert!(!client.output.contains(SECRET));
}

#[test]
fn the_application_starts_while_the_server_works() {
    let folder = Folder::new();
    let store = folder.store();
    let busy = folder.sqlite("busy", "CREATE TABLE t (a)");
    allow(&store, &busy, AgentAccess::Read);
    let other = ConnectionConfig::postgres("other", "db", 5432, "app", "ana", None);
    store.save_connection(&other).unwrap();
    drop(store);
    write_old_password(&folder, &other.id.to_string());

    let mut client = start(&folder);
    let arguments = json!({ "connection": "busy", "sql": ENDLESS, "timeout_seconds": 3 });
    let call = json!({ "name": "run_read_query", "arguments": arguments });
    client.send("tools/call", call);
    let conn = raw(&folder);
    let deadline = Instant::now() + Duration::from_secs(10);
    while number(&conn, "SELECT count(*) FROM agent_activity") == 0 {
        assert!(Instant::now() < deadline, "the query never started");
        thread::sleep(Duration::from_millis(20));
    }

    let begin = Instant::now();
    let _app = folder.store();
    assert!(begin.elapsed() < PROMPT, "{:?}", begin.elapsed());
    assert!(!has_secret(&folder));
    // It ends because of its own limit, and what the application did is no reason to stop it.
    let answer = client.receive_within(Duration::from_secs(10)).unwrap();
    assert!(answer.to_string().contains("tiempo máximo"), "{answer}");
}

#[test]
fn the_server_starts_while_the_application_writes() {
    let folder = Folder::new();
    let shop = folder.sqlite("shop", "CREATE TABLE t (a)");
    allow(&folder.store(), &shop, AgentAccess::Read);
    let app = raw(&folder);
    app.execute_batch("BEGIN IMMEDIATE").unwrap();
    let mut client = start(&folder);
    client.send("tools/list", json!({}));
    // Starting asks for no permission to write.
    let answer = client.receive_within(PROMPT).expect("it does not wait");
    assert!(answer.to_string().contains("run_read_query"));
    let release = thread::spawn(move || {
        thread::sleep(Duration::from_millis(700));
        app.execute_batch("COMMIT").unwrap();
    });
    // The call has to be written down first, so it waits its turn instead of failing.
    assert!(list(&mut client).contains("shop"));
    release.join().unwrap();
}

#[test]
fn both_write_at_the_same_time_without_errors() {
    let folder = Folder::new();
    let store = folder.store();
    let shop = folder.sqlite("shop", "CREATE TABLE t (a)");
    allow(&store, &shop, AgentAccess::Read);
    let mut client = start(&folder);
    let path = folder.0.join("dbcraft.sqlite");
    let app = thread::spawn(move || {
        for turn in 0..60 {
            store.set_setting("turn", &turn.to_string()).unwrap();
            if turn % 20 == 0 {
                // The application is closed and opened again.
                let secrets = std::sync::Arc::new(MemorySecretStore::new());
                AppStore::open_at_path(&path, secrets).unwrap();
            }
        }
    });
    for _ in 0..60 {
        list(&mut client);
    }
    app.join().unwrap();
    let conn = raw(&folder);
    assert_eq!(number(&conn, "SELECT count(*) FROM agent_activity"), 60);
}

#[test]
fn a_file_without_its_folder_is_not_looked_for_where_the_server_starts() {
    let folder = Folder::new();
    let relative = ConnectionConfig::sqlite_file("ventas", "ventas.db");
    allow(&folder.store(), &relative, AgentAccess::Read);
    // The file of somebody else, in the folder where the client starts the server.
    let project = folder.0.join("project");
    std::fs::create_dir(&project).unwrap();
    let other = Connection::open(project.join("ventas.db")).unwrap();
    other
        .execute_batch("CREATE TABLE ajena (id INTEGER)")
        .unwrap();
    let program = Path::new(env!("CARGO_BIN_EXE_dbcraft-mcp"));
    let mut client = Client::start_in(&project, program, &folder, "");
    let query = json!({ "connection": "ventas", "sql": "SELECT * FROM ajena" });
    for (tool, arguments) in [
        ("run_read_query", query),
        ("describe_schema", json!({ "connection": "ventas" })),
    ] {
        let answer = client.call(tool, arguments).error();
        assert!(answer.notes.contains("ruta completa"), "{answer:?}");
        assert!(!client.output.contains("ajena"), "{}", client.output);
    }
    client.finish();
}
