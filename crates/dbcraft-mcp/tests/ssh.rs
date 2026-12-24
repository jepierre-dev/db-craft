//! Connections through an SSH server, which runs inside the test. Nothing here looks at the keys,
//! the agent or the `known_hosts` of whoever runs it. The ones with a database need
//! `DBCRAFT_TEST_PG_URL` and `cargo build -p dbcraft-mcp --examples`.
mod common;
mod ssh_live;
#[path = "../../dbcraft-ssh/tests/tunnel/support/mod.rs"]
#[allow(dead_code)]
mod support;
#[path = "../../dbcraft-postgres/tests/turn/mod.rs"]
mod turn;

use std::io::{pipe, BufReader};
use std::path::PathBuf;
use std::sync::Arc;
use std::thread::JoinHandle;

use common::{allow, Client, Folder, SSH_PASSWORD};
use dbcraft_core::{AgentAccess, ConnectionConfig, HostFingerprint, HostKeyStore, SshAuthMethod};
use dbcraft_mcp::{serve, tunnels, Engines, Limits, Server};
use dbcraft_postgres::PostgresDriver;
use dbcraft_storage::{AgentOutcome, AppStore, MemorySecretStore};
use serde_json::json;
use support::keys;
use support::server::{Setup, TestServer};

/// The server in this same process, with a vault in memory.
fn start(
    folder: &Folder,
    vault: Arc<MemorySecretStore>,
    known_hosts: Option<PathBuf>,
) -> (Client, JoinHandle<()>) {
    let store = AppStore::open_as_guest(&folder.0.join("dbcraft.sqlite"), vault).unwrap();
    let mut engines = Engines::default();
    engines.register(PostgresDriver::new());
    engines.set_tunnels(tunnels(&store, known_hosts));
    let server = Server::new(store, engines, Limits::default());
    let (input, to_server) = pipe().unwrap();
    let (from_server, output) = pipe().unwrap();
    let serving = std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(serve(server, BufReader::new(input), output));
    });
    (Client::over(to_server, from_server), serving)
}

/// Its database does not exist: only reaching the SSH server matters.
fn config(server: &TestServer, auth: SshAuthMethod) -> ConnectionConfig {
    let mut config = ConnectionConfig::postgres("remota", "127.0.0.1", 1, "app", "ana", None);
    config.ssh = Some(support::config(server, auth));
    config
}

struct Attempt {
    notes: String,
    saved_before: Vec<HostFingerprint>,
    saved_after: Vec<HostFingerprint>,
}

/// Calls the two tools that connect, checks that nothing private comes out and returns why they
/// failed.
fn attempt(
    server: &TestServer,
    config: &ConnectionConfig,
    accepted: Option<&HostFingerprint>,
    known_hosts: Option<PathBuf>,
) -> Attempt {
    let folder = Folder::new();
    let vault = Arc::new(MemorySecretStore::new());
    let path = folder.0.join("dbcraft.sqlite");
    let store = AppStore::open_at_path(&path, vault.clone()).unwrap();
    allow(&store, config, AgentAccess::Read);
    let hosts = store.host_keys().unwrap();
    if let Some(key) = accepted {
        hosts.trust("127.0.0.1", server.port, key).unwrap();
    }
    let saved_before = hosts.trusted("127.0.0.1", server.port).unwrap();

    let (mut client, serving) = start(&folder, vault, known_hosts);
    let schema = client.call("describe_schema", json!({ "connection": "remota" }));
    let query = json!({ "connection": "remota", "sql": "SELECT 1" });
    let query = client.call("run_read_query", query).error();
    assert_eq!(schema.error().notes, query.notes);
    let output = std::mem::take(&mut client.output);
    drop(client);
    serving.join().unwrap();

    let activity = store.list_agent_activity(10).unwrap();
    assert!(activity.iter().all(|c| c.outcome == AgentOutcome::Failed));
    let host_key = keys::fingerprint(&server.host_key).sha256;
    let record = format!("{activity:?}");
    let mut private = vec![SSH_PASSWORD.to_string(), host_key, "id_prueba".to_string()];
    private.push(format!("127.0.0.1:{}", server.port));
    for text in private {
        assert!(!output.contains(&text) && !record.contains(&text), "{text}");
    }
    Attempt {
        notes: query.notes,
        saved_before,
        saved_after: hosts.trusted("127.0.0.1", server.port).unwrap(),
    }
}

fn with_password(server: &TestServer) -> ConnectionConfig {
    let mut config = config(server, SshAuthMethod::Password);
    config.ssh_secret = Some(SSH_PASSWORD.to_string());
    config
}

fn known_hosts(folder: &Folder, server: &TestServer, mark: &str) -> PathBuf {
    let path = folder.0.join("known_hosts");
    let key = server.host_key.to_openssh().unwrap();
    let line = format!("{mark}[127.0.0.1]:{} {key}\n", server.port);
    std::fs::write(&path, line).unwrap();
    path
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unknown_server_is_never_accepted() {
    let server = TestServer::start(Setup::default()).await;
    let result = attempt(&server, &with_password(&server), None, None);
    assert!(result.notes.contains("no confía"), "{}", result.notes);
    assert!(result.notes.contains("DB Craft"));
    assert_eq!((result.saved_before, result.saved_after), (vec![], vec![]));
    assert!(server.log().is_empty(), "the password must not be sent");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_changed_or_revoked_key_is_rejected() {
    let server = TestServer::start(Setup::default()).await;
    let config = with_password(&server);
    let (current, old) = (
        keys::fingerprint(&server.host_key),
        keys::fingerprint(keys::ed25519().public_key()),
    );
    let folder = Folder::new();

    let changed = attempt(&server, &config, Some(&old), None);
    assert!(changed.notes.contains("suplant"), "{}", changed.notes);
    assert_eq!(changed.saved_after, std::slice::from_ref(&old));
    // `known_hosts` has the right one, but the other list says something else.
    let file = known_hosts(&folder, &server, "");
    let contradiction = attempt(&server, &config, Some(&old), Some(file));
    assert_eq!(contradiction.notes, changed.notes);
    assert_eq!(contradiction.saved_after, [old]);

    let file = known_hosts(&folder, &server, "@revoked ");
    let revoked = attempt(&server, &config, Some(&current), Some(file));
    assert!(revoked.notes.contains("revocada"), "{}", revoked.notes);
    assert!(server.log().is_empty(), "the password must not be sent");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_trusted_in_any_of_the_two_lists_is_used_and_no_list_changes() {
    let server = TestServer::start(Setup::default()).await;
    let config = with_password(&server);
    let key = keys::fingerprint(&server.host_key);
    let folder = Folder::new();
    let file = known_hosts(&folder, &server, "");
    let before = std::fs::read(&file).unwrap();
    for (saved, known) in [(Some(&key), None), (None, Some(file.clone()))] {
        let result = attempt(&server, &config, saved, known);
        // It got to the other end, where there is no database.
        let expected = "El servidor SSH no pudo llegar a la base de datos.";
        assert_eq!(result.notes, expected);
        assert_eq!(result.saved_before, result.saved_after);
    }
    assert_eq!(std::fs::read(&file).unwrap(), before);
    assert!(server.log().contains(&"open 127.0.0.1:1".to_string()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_passphrase_is_not_asked_for_and_the_path_is_not_told() {
    let server = TestServer::start(Setup::default()).await;
    let key = keys::fingerprint(&server.host_key);
    let folder = Folder::new();
    let path = folder.0.join("id_prueba");
    let private = keys::encrypted(&keys::ed25519(), "frase");
    std::fs::write(&path, private).unwrap();
    let mut locked = config(&server, SshAuthMethod::PrivateKey { path: path.clone() });
    let result = attempt(&server, &locked, Some(&key), None);
    assert!(result.notes.contains("frase no está guardada"));
    locked.ssh_secret = Some("otra".to_string());
    let result = attempt(&server, &locked, Some(&key), None);
    assert!(result.notes.contains("no es correcta"));

    std::fs::remove_file(&path).unwrap();
    let result = attempt(&server, &locked, Some(&key), None);
    assert!(result.notes.contains("clave privada"), "{}", result.notes);
}
