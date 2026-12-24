//! A credential vault that asks the user and gets no answer, as on macOS and Linux.
mod common;

use std::io::{pipe, BufReader};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{sleep, JoinHandle};
use std::time::{Duration, Instant};

use common::{allow, Answer, Client, Folder, ENDLESS};
use dbcraft_core::{AgentAccess, ConnectionConfig};
use dbcraft_mcp::{serve, Engines, Limits, Server};
use dbcraft_postgres::PostgresDriver;
use dbcraft_sqlite::SqliteDriver;
use dbcraft_storage::{AppStore, SecretStore, StorageError};
use serde_json::{json, Value};

/// Far less than any wait in these tests.
const PROMPT: Duration = Duration::from_secs(3);

#[derive(Default)]
struct Asking {
    /// Reads waiting for the user, and whether there has been an answer.
    state: Mutex<(usize, bool)>,
    answered: Condvar,
}

impl Asking {
    fn waiting(&self) -> usize {
        self.state.lock().unwrap().0
    }

    fn answer(&self) {
        self.state.lock().unwrap().1 = true;
        self.answered.notify_all();
    }
}

struct Vault(Arc<Asking>);

impl SecretStore for Vault {
    fn set_secret(&self, _: &str, _: &str) -> Result<(), StorageError> {
        unreachable!("the server never writes a secret")
    }

    fn get_secret(&self, _: &str) -> Result<Option<String>, StorageError> {
        let mut state = self.0.state.lock().unwrap();
        state.0 += 1;
        let mut state = self.0.answered.wait_while(state, |s| !s.1).unwrap();
        state.0 -= 1;
        Ok(Some("clave-inventada".to_string()))
    }

    fn delete_secret(&self, _: &str) -> Result<(), StorageError> {
        unreachable!("the server never deletes a secret")
    }
}

struct Scene {
    folder: Folder,
    vault: Arc<Asking>,
    client: Option<Client>,
    serving: Option<JoinHandle<()>>,
}

impl Scene {
    /// With `servers` connections that need the vault, `pg0`, `pg1`..., and a file, `shop`.
    fn new(servers: usize, vault_timeout: Duration) -> Self {
        let folder = Folder::new();
        let store = folder.store();
        for i in 0..servers {
            // Nobody listens on this port.
            let name = format!("pg{i}");
            let config = ConnectionConfig::postgres(name, "127.0.0.1", 1, "app", "ana", None);
            allow(&store, &config, AgentAccess::Read);
        }
        let shop = folder.sqlite("shop", "CREATE TABLE t (id INTEGER)");
        allow(&store, &shop, AgentAccess::Read);

        let vault = Arc::new(Asking::default());
        let path = folder.0.join("dbcraft.sqlite");
        let secrets = Arc::new(Vault(Arc::clone(&vault)));
        let guest = AppStore::open_as_guest(&path, secrets).unwrap();
        let mut engines = Engines::default();
        engines.register(PostgresDriver::new());
        engines.register(SqliteDriver::new());
        let limits = Limits {
            vault_timeout,
            ..Limits::default()
        };
        let server = Server::new(guest, engines, limits);
        let (input, to_server) = pipe().unwrap();
        let (from_server, output) = pipe().unwrap();
        let serving = std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(serve(server, BufReader::new(input), output));
        });
        Self {
            folder,
            vault,
            client: Some(Client::over(to_server, from_server)),
            serving: Some(serving),
        }
    }

    fn client(&mut self) -> &mut Client {
        self.client.as_mut().unwrap()
    }

    fn query(&mut self, connection: &str, sql: &str) -> u64 {
        let arguments = json!({ "connection": connection, "sql": sql });
        self.client().start_call("run_read_query", arguments)
    }

    fn answer(&mut self) -> Value {
        let answer = self.client().receive_within(PROMPT);
        answer.expect("it waits for the vault")
    }

    fn wait_for_reads(&self, count: usize) {
        let deadline = Instant::now() + PROMPT;
        while self.vault.waiting() < count {
            assert!(Instant::now() < deadline, "{}", self.vault.waiting());
            sleep(Duration::from_millis(5));
        }
        // Time for one too many.
        sleep(Duration::from_millis(200));
        assert_eq!(self.vault.waiting(), count);
    }

    fn withdraw(&self, name: &str) {
        let store = self.folder.store();
        let connections = store.list_connections().unwrap();
        let config = connections.iter().find(|c| c.name == name).unwrap();
        store
            .set_agent_access(config.id, AgentAccess::None)
            .unwrap();
    }
}

impl Drop for Scene {
    fn drop(&mut self) {
        // The server ends even if nobody ever answers the vault.
        self.client = None;
        let begin = Instant::now();
        let ended = self.serving.take().unwrap().join();
        let time = begin.elapsed();
        self.vault.answer();
        if !std::thread::panicking() {
            ended.unwrap();
            assert!(time < PROMPT, "{time:?}");
        }
    }
}

#[test]
fn the_rest_goes_on_while_the_vault_asks() {
    let mut scene = Scene::new(1, Duration::from_secs(60));
    // More than can use a database at once.
    let waiting: Vec<_> = (0..6).map(|_| scene.query("pg0", "SELECT 1")).collect();
    scene.wait_for_reads(1);

    let list = scene.client().start_call("list_connections", json!({}));
    assert_eq!(scene.answer()["id"], list);
    let quick = scene.query("shop", "SELECT 1");
    let answer = scene.answer();
    assert_eq!(answer["id"], quick);
    Answer::from(answer).ok();

    // All but one stop waiting, and the one left gets its answer.
    for id in &waiting[1..] {
        scene.client().cancel(*id);
    }
    scene.vault.answer();
    let answer = scene.answer();
    assert_eq!(answer["id"], waiting[0]);
    // It got past the vault: now it is the server that is not there.
    let answer = Answer::from(answer).error();
    assert!(answer.notes.contains("base de datos no pudo"), "{answer:?}");
}

#[test]
fn a_vault_that_does_not_answer_is_given_up_on() {
    let mut scene = Scene::new(12, Duration::from_millis(500));
    for _ in 0..2 {
        for i in 0..12 {
            scene.query(&format!("pg{i}"), "SELECT 1");
        }
        for _ in 0..12 {
            let answer = Answer::from(scene.answer()).error();
            assert!(answer.notes.contains("llavero"), "{answer:?}");
        }
        // Nothing can stop these, so there is a maximum however much the agent insists.
        scene.wait_for_reads(8);
    }
    scene.vault.answer();
    scene.query("pg11", "SELECT 1");
    let answer = Answer::from(scene.answer()).error();
    assert!(!answer.notes.contains("llavero"), "{answer:?}");
}

#[test]
fn withdrawing_the_permission_stops_what_waits_and_what_runs() {
    let mut scene = Scene::new(2, Duration::from_secs(60));
    let waiting = scene.query("pg0", "SELECT 1");
    scene.query("pg1", "SELECT 1");
    let running = scene.query("shop", ENDLESS);
    scene.wait_for_reads(2);
    for (name, id) in [("shop", running), ("pg0", waiting)] {
        scene.withdraw(name);
        let answer = scene.answer();
        assert_eq!(answer["id"], id);
        let answer = Answer::from(answer).error();
        assert!(answer.notes.contains("ninguna conexión"), "{answer:?}");
    }
}
