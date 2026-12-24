//! A small MCP client and a temporary data folder. Nothing here uses the files, the credential
//! vault or the settings of the person who runs the tests.
#![allow(dead_code)]
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use dbcraft_core::{AgentAccess, ConnectionConfig, WriteTarget};
use dbcraft_storage::{AppStore, MemorySecretStore};
use serde_json::{json, Value};
use uuid::Uuid;

/// A query that never ends by itself.
pub const ENDLESS: &str =
    "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c) SELECT count(*) FROM c";

/// The one the SSH server of the tests accepts.
pub const SSH_PASSWORD: &str = "clave-secreta";

pub struct Folder(pub PathBuf);

impl Folder {
    pub fn new() -> Self {
        let path = std::env::temp_dir().join(format!("dbcraft-mcp-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    /// The store as the application would have it open.
    pub fn store(&self) -> AppStore {
        let secrets = Arc::new(MemorySecretStore::new());
        AppStore::open_at_path(&self.0.join("dbcraft.sqlite"), secrets).unwrap()
    }

    pub fn sqlite(&self, name: &str, sql: &str) -> ConnectionConfig {
        let path = self.0.join(format!("{name}.db"));
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch(sql)
            .unwrap();
        ConnectionConfig::sqlite_file(name, path.to_str().unwrap())
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn allow(store: &AppStore, config: &ConnectionConfig, access: AgentAccess) {
    store.set_agents_enabled(true).unwrap();
    store.save_connection(config).unwrap();
    if access == AgentAccess::Write {
        let shown = WriteTarget::of(config);
        assert!(store.allow_agent_writes(&shown).unwrap());
    } else {
        store.set_agent_access(config.id, access).unwrap();
    }
}

pub struct Client {
    input: Option<Box<dyn Write>>,
    lines: Receiver<String>,
    process: Option<(Child, JoinHandle<String>)>,
    last_id: u64,
    /// Everything the server wrote.
    pub output: String,
}

impl Client {
    pub fn start(program: &Path, folder: &Folder, password: &str) -> Self {
        Self::start_in(&folder.0, program, folder, password)
    }

    /// `current` is the folder where the client starts it, often the project of the user.
    pub fn start_in(current: &Path, program: &Path, folder: &Folder, password: &str) -> Self {
        let mut process = Command::new(program)
            .current_dir(current)
            .env("DBCRAFT_DATA_DIR", &folder.0)
            .env("DBCRAFT_TEST_PASSWORD", password)
            .env("DBCRAFT_TEST_SSH_PASSWORD", SSH_PASSWORD)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap_or_else(|e| panic!("{}: {e}", program.display()));
        let mut errors = process.stderr.take().unwrap();
        let errors = thread::spawn(move || {
            let mut text = String::new();
            errors.read_to_string(&mut text).unwrap();
            text
        });
        let input = process.stdin.take().unwrap();
        let mut client = Self::over(input, process.stdout.take().unwrap());
        client.process = Some((process, errors));
        client
    }

    pub fn over(input: impl Write + 'static, output: impl Read + Send + 'static) -> Self {
        let (sender, lines) = channel();
        thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                if sender.send(line.unwrap()).is_err() {
                    break;
                }
            }
        });
        Self {
            input: Some(Box::new(input)),
            lines,
            process: None,
            last_id: 0,
            output: String::new(),
        }
    }

    pub fn send_raw(&mut self, line: &str) {
        let input = self.input.as_mut().unwrap();
        input.write_all(format!("{line}\n").as_bytes()).unwrap();
        input.flush().unwrap();
    }

    /// Sends a request of the current revision and returns its identifier.
    pub fn send(&mut self, method: &str, mut params: Value) -> u64 {
        self.last_id += 1;
        params["_meta"] = json!({
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientCapabilities": {},
            "io.modelcontextprotocol/clientInfo": { "name": "prueba", "version": "1" },
        });
        let id = self.last_id;
        let request = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        self.send_raw(&request.to_string());
        id
    }

    pub fn receive_within(&mut self, time: Duration) -> Option<Value> {
        let line = self.lines.recv_timeout(time).ok()?;
        self.output.push_str(&line);
        self.output.push('\n');
        Some(serde_json::from_str(&line).expect("the output must be only protocol"))
    }

    pub fn receive(&mut self) -> Value {
        let message = self.receive_within(Duration::from_secs(40));
        message.expect("the server did not answer")
    }

    pub fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.send(method, params);
        let answer = self.receive();
        assert_eq!(answer["id"], id, "{answer}");
        answer
    }

    pub fn start_call(&mut self, tool: &str, arguments: Value) -> u64 {
        self.send(
            "tools/call",
            json!({ "name": tool, "arguments": arguments }),
        )
    }

    pub fn call(&mut self, tool: &str, arguments: Value) -> Answer {
        let params = json!({ "name": tool, "arguments": arguments });
        Answer::from(self.request("tools/call", params))
    }

    pub fn cancel(&mut self, id: u64) {
        let params = json!({ "requestId": id });
        let method = "notifications/cancelled";
        let message = json!({ "jsonrpc": "2.0", "method": method, "params": params });
        self.send_raw(&message.to_string());
    }

    /// Closes the input and returns what the process wrote to its error stream.
    pub fn finish(&mut self) -> String {
        self.input = None;
        while self.receive_within(Duration::from_secs(10)).is_some() {}
        let (mut process, errors) = self.process.take().unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let status = loop {
            match process.try_wait().unwrap() {
                Some(status) => break status,
                None if Instant::now() > deadline => {
                    process.kill().unwrap();
                    panic!("the server did not exit when the input was closed");
                }
                None => thread::sleep(Duration::from_millis(10)),
            }
        };
        assert!(status.success(), "{status}");
        errors.join().unwrap()
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        if let Some((process, _)) = &mut self.process {
            let _ = process.kill();
            let _ = process.wait();
        }
    }
}

/// The result of a tool.
#[derive(Debug)]
pub struct Answer {
    pub is_error: bool,
    /// The words of the server.
    pub notes: String,
    /// What came from the database.
    pub data: Value,
}

impl From<Value> for Answer {
    fn from(message: Value) -> Self {
        let result = &message["result"];
        assert_eq!(result["resultType"], "complete", "{message}");
        let mut notes = String::new();
        let mut data = Value::Null;
        for block in result["content"].as_array().unwrap() {
            let text = block["text"].as_str().unwrap();
            if text.starts_with("<untrusted-data") {
                data = serde_json::from_str(text.lines().nth(1).unwrap()).unwrap();
            } else {
                notes = text.to_string();
            }
        }
        Self {
            is_error: result["isError"] == true,
            notes,
            data,
        }
    }
}

impl Answer {
    pub fn ok(self) -> Self {
        assert!(!self.is_error, "{self:?}");
        self
    }

    pub fn error(self) -> Self {
        assert!(self.is_error, "{self:?}");
        self
    }
}
