//! End to end with two processes: this one is the window of DB Craft, clicked through, and the
//! other one is the MCP server of an agent, which is this same program running `agent_process`.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dbcraft_core::{AgentAccess, ConnectionConfig};
use dbcraft_mcp::{serve, Engines, Limits, Server};
use dbcraft_storage::{AppStore, MemorySecretStore};
use serde_json::{json, Value};

use super::held_input_tests::{click, place};
use super::tests::{Harness, TempDir};
use crate::state::write_review::Stage;

const DATA: &str = "DBCRAFT_TEST_AGENT_DATA";
const PATIENCE: Duration = Duration::from_secs(20);

/// Not a test: the other process. It has no drivers, so it could not touch a database if asked to.
#[test]
#[ignore = "started by the other tests"]
fn agent_process() {
    let Some(path) = std::env::var_os(DATA) else {
        return;
    };
    let vault = Arc::new(MemorySecretStore::new());
    let store = AppStore::open_as_guest(Path::new(&path), vault).unwrap();
    let limits = Limits {
        proposal_wait: Duration::from_millis(300),
        proposal_poll: Duration::from_millis(20),
        ..Limits::default()
    };
    let server = Server::new(store, Engines::default(), limits);
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(serve(
            server,
            BufReader::new(std::io::stdin()),
            std::io::stdout(),
        ));
}

pub(super) struct Agent {
    process: Child,
    input: Option<ChildStdin>,
    lines: Receiver<String>,
    last_id: u64,
}

impl Agent {
    pub fn start(data: &Path) -> Self {
        let mut process = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "app::agent_process_tests::agent_process"])
            .args(["--ignored", "--nocapture"])
            .env(DATA, data)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = BufReader::new(process.stdout.take().unwrap());
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            for line in output.lines().map_while(Result::ok) {
                // What the test runner says of itself goes before, even in the same line.
                if let Some(start) = line.find('{') {
                    let _ = tx.send(line[start..].to_string());
                }
            }
        });
        Self {
            input: process.stdin.take(),
            process,
            lines,
            last_id: 0,
        }
    }

    /// What the tool says, always with its status in the first line.
    pub fn call(&mut self, tool: &str, arguments: Value) -> String {
        self.last_id += 1;
        let request = json!({
            "jsonrpc": "2.0", "id": self.last_id, "method": "tools/call",
            "params": {
                "name": tool, "arguments": arguments,
                "_meta": {
                    "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                    "io.modelcontextprotocol/clientCapabilities": {},
                    "io.modelcontextprotocol/clientInfo": { "name": "prueba", "version": "1" },
                },
            },
        });
        writeln!(self.input.as_mut().unwrap(), "{request}").unwrap();
        let line = self.lines.recv_timeout(PATIENCE).expect("no answer");
        let answer: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(answer["id"], self.last_id, "{answer}");
        let text = &answer["result"]["content"][0]["text"];
        text.as_str().expect("an answer").to_string()
    }

    /// Returns the identifier of the proposal, which nobody has answered yet. A window that has
    /// just been opened may not be ready for it.
    pub fn propose(&mut self, connection: &str, sql: &str, max_rows: u64) -> String {
        let begin = Instant::now();
        let said = loop {
            let said = self.try_to_propose(connection, sql, max_rows);
            if !said.contains("Abre DB Craft") || begin.elapsed() > PATIENCE {
                break said;
            }
        };
        assert!(said.starts_with("Estado: pending."), "{said}");
        id_in(&said)
    }

    /// For what DB Craft answers without asking the user. That can be before the agent stops waiting,
    /// and then the answer comes at once, or after.
    pub fn propose_to_the_end(&mut self, connection: &str, sql: &str, max_rows: u64) -> String {
        let said = self.try_to_propose(connection, sql, max_rows);
        match said.starts_with("Estado: pending.") {
            true => self.end_of(&id_in(&said)),
            false => said,
        }
    }

    pub fn try_to_propose(&mut self, connection: &str, sql: &str, max_rows: u64) -> String {
        let arguments = json!({ "connection": connection, "sql": sql, "max_rows": max_rows });
        self.call("propose_write", arguments)
    }

    /// How a proposal ended.
    pub fn end_of(&mut self, id: &str) -> String {
        loop {
            let said = self.call("check_write", json!({ "proposal": id }));
            let goes_on = ["pending", "running"];
            if !goes_on
                .iter()
                .any(|s| said.starts_with(&format!("Estado: {s}.")))
            {
                return said;
            }
        }
    }

    /// Closes the client, as its user would.
    pub fn leave(mut self) {
        self.input = None;
        self.process.wait().unwrap();
    }
}

/// The proposal that an answer is about.
fn id_in(said: &str) -> String {
    let is_id = |word: &&str| uuid::Uuid::parse_str(word).is_ok();
    let mut words = said.split(|c: char| !c.is_ascii_hexdigit() && c != '-');
    words.find(is_id).expect("an identifier").to_string()
}

impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// Opens the question and answers it with that button.
pub(super) fn answer(window: &mut Harness, label: &str) {
    window.wait_for("la propuesta", |app| app.agent_writes.waiting() > 0);
    for label in ["Revisar", label] {
        window.pause(1.0);
        let button = place(window, label);
        click(window, button);
        // The window takes some frames to have its size. Then all of it has to be seen.
        for _ in 0..5 {
            window.frame(Vec::new(), egui::Modifiers::NONE);
        }
        window.pause(1.0);
    }
}

pub(super) fn close_result(window: &mut Harness) {
    window.wait_for("el final", |app| {
        let dialog = app.agent_writes.dialog.as_ref();
        dialog.is_some_and(|d| matches!(d.stage, Stage::Ended(..)))
    });
    window.pause(1.0);
    window.pause(1.0);
    let button = place(window, "Cerrar");
    click(window, button);
}

struct World {
    agent: Agent,
    window: Option<Harness>,
    config: ConnectionConfig,
    dir: TempDir,
}

impl World {
    /// With a permission given in the panel, by the same user.
    fn new() -> Self {
        let dir = TempDir::new();
        let target = dir.0.join("ventas.db");
        let conn = rusqlite::Connection::open(&target).unwrap();
        conn.execute_batch("CREATE TABLE t (a); INSERT INTO t VALUES (1), (2), (3)")
            .unwrap();
        let mut config = ConnectionConfig::sqlite_file("ventas", target.to_str().unwrap());
        config.color_tag = Some("dev".to_string());
        let data = dir.0.join("db.sqlite");
        let vault = Arc::new(MemorySecretStore::new());
        let store = AppStore::open_at_path(&data, vault).unwrap();
        store.save_connection(&config).unwrap();
        store.set_agents_enabled(true).unwrap();
        let mut window = Harness::new(store);
        window.app = window.app.with_agent_writes();
        let mut agent = Agent::start(&data);
        let said = agent.try_to_propose("ventas", "DELETE FROM t", 9);
        assert!(
            said.contains("No hay ninguna conexión"),
            "no permission yet: {said}"
        );

        window.app.toggle_agents();
        window.wait_for("permisos", |app| app.agents.access.is_some());
        for label in ["Escritura", "Permitir proponer cambios"] {
            window.pause(1.0);
            let button = place(&mut window, label);
            click(&mut window, button);
        }
        window.wait_for("el permiso", |app| {
            let Some(Ok(access)) = &app.agents.access else {
                return false;
            };
            access.connections[0].effective() == AgentAccess::Write
        });
        Self {
            agent,
            window: Some(window),
            config,
            dir,
        }
    }

    fn window(&mut self) -> &mut Harness {
        self.window.as_mut().unwrap()
    }

    fn rows(&self) -> i64 {
        let conn = rusqlite::Connection::open(&self.config.database).unwrap();
        conn.query_row("SELECT count(*) FROM t", [], |row| row.get(0))
            .unwrap()
    }
}

#[test]
fn the_user_decides_what_an_agent_changes() {
    let mut world = World::new();
    let sql = "DELETE FROM t WHERE a = 1; CREATE TABLE u (b)";
    let id = world.agent.propose("ventas", sql, 1);
    assert_eq!(world.rows(), 3, "nobody has answered");
    answer(world.window(), "Aprobar y ejecutar");
    let said = world.agent.end_of(&id);
    assert!(said.starts_with("Estado: done."), "{said}");
    assert_eq!(world.rows(), 2);
    close_result(world.window());

    // More rows than the user accepted.
    let id = world.agent.propose("ventas", "DELETE FROM t", 1);
    answer(world.window(), "Aprobar y ejecutar");
    let said = world.agent.end_of(&id);
    assert!(said.starts_with("Estado: failed."), "{said}");
    assert_eq!(world.rows(), 2);
    close_result(world.window());

    let id = world.agent.propose("ventas", "DROP TABLE t", 1);
    answer(world.window(), "Rechazar");
    let said = world.agent.end_of(&id);
    assert!(said.starts_with("Estado: rejected."), "{said}");
    // The same again does not even reach the user, so the answer may already be in the first call.
    let sql = "drop table T -- por favor";
    let said = world.agent.propose_to_the_end("ventas", sql, 1);
    assert!(said.starts_with("Estado: not_allowed."), "{said}");
    assert_eq!(world.window().app.agent_writes.waiting(), 0);
    assert_eq!(world.rows(), 2);
}

#[test]
fn what_waits_ends_when_either_side_leaves() {
    let mut world = World::new();
    world.agent.propose("ventas", "DELETE FROM t", 9);
    let is_there =
        |waiting| move |app: &crate::app::DbCraftApp| app.agent_writes.waiting() == waiting;
    world.window().wait_for("la propuesta", is_there(1));
    let data = world.dir.0.join("db.sqlite");
    std::mem::replace(&mut world.agent, Agent::start(&data)).leave();
    world.window().wait_for("la retirada", is_there(0));

    let id = world.agent.propose("ventas", "DELETE FROM t", 9);
    world.window().wait_for("la propuesta", is_there(1));
    let mut window = world.window.take().unwrap();
    assert_eq!(window.app.write_lost_on_exit(), None);
    eframe::App::on_exit(&mut window.app, None);
    drop(window);
    let said = world.agent.end_of(&id);
    assert!(said.starts_with("Estado: void."), "{said}");
    let said = world.agent.try_to_propose("ventas", "DELETE FROM t", 9);
    assert!(said.contains("Abre DB Craft"), "{said}");
    assert_eq!(world.rows(), 3);
}

/// The permission of a connection that is marked as production afterwards.
#[test]
fn production_only_gives_the_script_back() {
    let mut world = World::new();
    let id = world.agent.propose("ventas", "DELETE FROM t", 9);
    let mut production = world.config.clone();
    production.color_tag = Some("prod".to_string());
    let store = world.window().app.store.as_ref().unwrap();
    store.save_connection(&production).unwrap();
    let write = AgentAccess::Write;
    assert!(store.set_agent_access(production.id, write).is_err());
    let said = world.agent.end_of(&id);
    assert!(said.starts_with("Estado: void."), "{said}");
    let said = world.agent.try_to_propose("ventas", "DELETE FROM t", 9);
    assert!(said.starts_with("Estado: blocked."), "{said}");
    assert_eq!(world.rows(), 3);
}
