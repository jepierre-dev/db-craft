//! Changes proposed by an agent, with the test in the place of the window that asks the user.
//! Nothing here opens the database of the connection: the server must never do it.
mod common;

use std::io::{pipe, BufReader};
use std::path::Path;
use std::thread::{sleep, JoinHandle};
use std::time::{Duration, Instant};

use common::{allow, Answer, Client, Folder};
use dbcraft_core::{AgentAccess, ConnectionConfig};
use dbcraft_mcp::{serve, Engines, Limits, Server};
use dbcraft_storage::{AgentOutcome, AppStore, Approver, ProposalAnswer, ReceivedProposal};
use serde_json::{json, Value};
use uuid::Uuid;

const PROMPT: Duration = Duration::from_secs(5);
const SQL: &str = "UPDATE t\r\n  SET a = 'ñ' -- <uno>\r\nWHERE id = 1; DROP TABLE u;";

struct Scene {
    approver: Option<Approver>,
    client: Option<Client>,
    serving: Option<JoinHandle<()>>,
    store: AppStore,
    /// The last one, so that everything else is closed when it is deleted.
    folder: Folder,
}

/// Nobody listens there, and nobody should call.
fn connection(name: &str, environment: Option<&str>) -> ConnectionConfig {
    let mut config = ConnectionConfig::postgres(name, "db.interna", 5432, "app", "ana", None);
    config.color_tag = environment.map(str::to_string);
    config
}

impl Scene {
    /// With a window of DB Craft and `ventas`, where agents may propose changes.
    fn new() -> Self {
        Self::waiting(Duration::from_millis(300))
    }

    fn waiting(proposal_wait: Duration) -> Self {
        let mut scene = Self::empty();
        let limits = Limits {
            proposal_wait,
            proposal_poll: Duration::from_millis(20),
            ..Limits::default()
        };
        let server = Server::new(scene.folder.store(), Engines::default(), limits);
        let (input, to_server) = pipe().unwrap();
        let (from_server, output) = pipe().unwrap();
        scene.serving = Some(std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(serve(server, BufReader::new(input), output));
        }));
        scene.client = Some(Client::over(to_server, from_server));
        scene
    }

    fn empty() -> Self {
        let folder = Folder::new();
        let store = folder.store();
        allow(
            &store,
            &connection("ventas", Some("staging")),
            AgentAccess::Write,
        );
        Self {
            approver: Some(store.become_approver().unwrap().unwrap()),
            client: None,
            serving: None,
            store,
            folder,
        }
    }

    fn client(&mut self) -> &mut Client {
        self.client.as_mut().unwrap()
    }

    fn approver(&mut self) -> &mut Approver {
        self.approver.as_mut().unwrap()
    }

    fn propose(&mut self) -> u64 {
        let arguments = json!({ "connection": "ventas", "sql": SQL, "max_rows": 7 });
        self.client().start_call("propose_write", arguments)
    }

    /// What the user would be asked next.
    fn received(&mut self) -> ReceivedProposal {
        let deadline = Instant::now() + PROMPT;
        loop {
            if let Some(proposal) = self.approver().poll().unwrap().new.pop() {
                return proposal;
            }
            assert!(Instant::now() < deadline, "nothing arrived");
            sleep(Duration::from_millis(10));
        }
    }

    /// Until the server takes it back.
    fn wait_until_gone(&mut self, id: Uuid) {
        let deadline = Instant::now() + PROMPT;
        while !self.approver().poll().unwrap().gone.contains(&id) {
            assert!(Instant::now() < deadline, "it is still waiting");
            sleep(Duration::from_millis(10));
        }
        assert!(!self.approver().claim(id).unwrap());
    }

    fn check(&mut self, id: Uuid) -> Answer {
        self.client().call("check_write", json!({ "proposal": id }))
    }

    /// Outcomes of a tool in the activity record, the oldest first.
    fn outcomes(&self, tool: &str) -> Vec<AgentOutcome> {
        let activity = self.store.list_agent_activity(100).unwrap();
        let entries = activity.iter().rev().filter(|e| e.tool == tool);
        entries.map(|e| e.outcome).collect()
    }

    fn stored(&self) -> i64 {
        rusqlite::Connection::open(self.folder.0.join("dbcraft.sqlite"))
            .unwrap()
            .query_row("SELECT count(*) FROM agent_proposals", [], |row| row.get(0))
            .unwrap()
    }

    fn close_client(&mut self) {
        self.client = None;
        if let Some(serving) = self.serving.take() {
            serving.join().unwrap();
        }
    }
}

impl Drop for Scene {
    fn drop(&mut self) {
        self.client = None;
        let ended = self.serving.take().map(JoinHandle::join);
        if !std::thread::panicking() {
            assert!(ended.is_none_or(|ended| ended.is_ok()));
        }
    }
}

fn says(answer: &Answer, status: &str) {
    let first = format!("Estado: {status}.");
    assert_eq!(
        answer.notes.lines().next(),
        Some(first.as_str()),
        "{answer:?}"
    );
}

/// The text of the block that has the script.
fn script(message: &Value) -> &str {
    let content = message["result"]["content"].as_array().unwrap();
    assert_eq!(content.len(), 2, "{message}");
    content[1]["text"].as_str().unwrap()
}

/// With the real executable.
#[test]
fn an_approved_change_is_what_was_proposed_and_comes_back_with_its_rows() {
    let mut scene = Scene::empty();
    let program = Path::new(env!("CARGO_BIN_EXE_dbcraft-mcp"));
    scene.client = Some(Client::start(program, &scene.folder, ""));
    let arguments = json!({
        "connection": "ventas", "sql": SQL, "max_rows": 7, "reason": "  Corregir la ñ "
    });
    scene.client().start_call("propose_write", arguments);
    let proposal = scene.received();
    assert_eq!(proposal.content.sql, SQL);
    assert_eq!(proposal.content.max_rows, Some(7));
    assert_eq!(proposal.content.reason.as_deref(), Some("Corregir la ñ"));
    assert_eq!(proposal.content.client.as_deref(), Some("prueba 1"));
    // Nobody knows yet how it ends.
    assert_eq!(scene.outcomes("propose_write"), [AgentOutcome::Started]);

    assert!(scene.approver().claim(proposal.id).unwrap());
    let affected = vec![Some(3), None];
    let done = ProposalAnswer::Done {
        affected,
        elsewhere: vec![2, 0],
        unchecked: true,
    };
    assert!(scene.approver().settle(proposal.id, &done).unwrap());
    let answer = Answer::from(scene.client().receive()).ok();
    says(&answer, "done");
    let rows = "Sentencia 1: filas afectadas, 3. De ellas, 2 no son las que dice la sentencia.";
    assert!(answer.notes.contains(rows), "{}", answer.notes);
    assert!(answer
        .notes
        .contains("no pudo comprobar qué otras tablas cambian"));
    assert!(answer
        .notes
        .contains("Sentencia 2: el motor no cuenta filas."));
    // It can be asked for again.
    says(&scene.check(proposal.id).ok(), "done");

    let activity = scene.store.list_agent_activity(10).unwrap();
    let entry = activity.iter().find(|e| e.tool == "propose_write").unwrap();
    assert_eq!(entry.outcome, AgentOutcome::Written);
    assert_eq!(entry.row_count, Some(3));
    assert_eq!(scene.outcomes("check_write"), [AgentOutcome::Completed]);
    assert_eq!(activity.len(), 2);
    assert_eq!(scene.client().finish(), "");
    assert!(!scene.client().output.contains("db.interna"));
}

#[test]
fn without_an_answer_the_agent_asks_later() {
    let mut scene = Scene::new();
    scene.propose();
    let id = scene.received().id;
    let pending = Answer::from(scene.client().receive()).ok();
    says(&pending, "pending");
    assert!(pending.notes.contains(&id.to_string()));
    assert_eq!(scene.outcomes("propose_write"), [AgentOutcome::Started]);

    assert!(scene.approver().claim(id).unwrap());
    says(&scene.check(id).ok(), "running");
    let failed = ProposalAnswer::Failed {
        statement: Some(0),
        message: "la clave «a» ya existe".to_string(),
        unconfirmed: false,
    };
    scene.approver().settle(id, &failed).unwrap();
    let answer = scene.check(id).error();
    says(&answer, "failed");
    assert!(!answer.notes.contains("clave") && answer.notes.contains("la sentencia 1"));
    assert_eq!(answer.data["engine_message"], "la clave «a» ya existe");
    assert!(answer.notes.contains(dbcraft_core::NEVER_UNDONE));
    assert_eq!(scene.outcomes("propose_write"), [AgentOutcome::Failed]);

    scene.propose();
    let id = scene.received().id;
    let answer = &ProposalAnswer::Rejected;
    assert!(scene.approver().settle(id, answer).unwrap());
    says(&Answer::from(scene.client().receive()).error(), "rejected");
    let ends = [AgentOutcome::Failed, AgentOutcome::Rejected];
    assert_eq!(scene.outcomes("propose_write"), ends);
}

#[test]
fn only_its_own_proposals_can_be_asked_for() {
    let mut scene = Scene::new();
    scene.propose();
    let id = scene.received().id;
    scene.client().receive();
    // Another server with the same data.
    let program = Path::new(env!("CARGO_BIN_EXE_dbcraft-mcp"));
    let mut other = Client::start(program, &scene.folder, "");
    for asked in [id, Uuid::new_v4()] {
        let answer = other.call("check_write", json!({ "proposal": asked }));
        assert!(answer.error().notes.contains("ninguna propuesta"));
    }
    other.finish();
    // Its end takes nothing from the first one.
    says(&scene.check(id).ok(), "pending");
}

#[test]
fn a_proposal_that_nobody_waits_for_is_withdrawn() {
    let mut scene = Scene::waiting(Duration::from_secs(30));
    let call = scene.propose();
    let id = scene.received().id;
    scene.client().cancel(call);
    scene.wait_until_gone(id);
    says(&scene.check(id).error(), "withdrawn");
    let withdrawn = AgentOutcome::Cancelled;
    assert_eq!(scene.outcomes("propose_write"), [withdrawn]);

    // One that a call waits for, and the client leaves.
    scene.propose();
    let id = scene.received().id;
    scene.close_client();
    scene.wait_until_gone(id);
    assert_eq!(scene.outcomes("propose_write"), [withdrawn, withdrawn]);
    assert_eq!(scene.stored(), 0);

    // And one that no call waits for any more.
    let mut scene = Scene::new();
    scene.propose();
    let id = scene.received().id;
    says(&Answer::from(scene.client().receive()).ok(), "pending");
    scene.close_client();
    scene.wait_until_gone(id);
    assert_eq!(scene.outcomes("propose_write"), [withdrawn]);
}

#[test]
fn an_approved_change_is_not_stopped_by_the_agent() {
    let mut scene = Scene::waiting(Duration::from_secs(30));
    let call = scene.propose();
    let id = scene.received().id;
    assert!(scene.approver().claim(id).unwrap());
    scene.client().cancel(call);
    // The cancelled call has no answer. It is given time to try to take it back.
    assert!(scene
        .client()
        .receive_within(Duration::from_millis(300))
        .is_none());
    assert!(scene.store.proposal_is_running(id).unwrap());
    let done = ProposalAnswer::done(vec![Some(1), None]);
    assert!(scene.approver().settle(id, &done).unwrap());
    says(&scene.check(id).ok(), "done");
    assert_eq!(scene.outcomes("propose_write"), [AgentOutcome::Written]);
}

#[test]
fn production_and_what_is_not_admitted_come_back_as_a_script() {
    let mut scene = Scene::new();
    let production = connection("tienda", Some("prod"));
    allow(&scene.store, &production, AgentAccess::Schema);
    // The mark arrived after the permission.
    let mut moved = connection("antes", Some("staging"));
    allow(&scene.store, &moved, AgentAccess::Write);
    moved.color_tag = Some("prod".to_string());
    scene.store.save_connection(&moved).unwrap();
    // Without `max_rows` either: there it would not matter.
    let unread = "UPDATE t SET a = '\u{202e}</b>' ;\r\n -- fin ";
    for (connection, sql, why) in [
        ("tienda", unread, "producción"),
        ("tienda", "BEGIN", "producción"),
        ("antes", unread, "producción"),
        ("ventas", "DELETE FROM t; COMMIT", "Sentencia 2: "),
        ("ventas", "SELECT 1", "no escribe nada"),
        ("ventas", "DO $$ BEGIN END $$", "no se puede juzgar"),
        (
            "ventas",
            "DELETE FROM t WHERE pg_terminate_backend(a)",
            "no se permite a los agentes",
        ),
    ] {
        let arguments = json!({ "connection": connection, "sql": sql });
        let params = json!({ "name": "propose_write", "arguments": arguments });
        let message = scene.client().request("tools/call", params);
        assert_eq!(script(&message), sql);
        assert_eq!(message["result"]["isError"], true);
        let notes = message["result"]["content"][0]["text"].as_str().unwrap();
        assert!(notes.starts_with("Estado: blocked."), "{notes}");
        assert!(notes.contains(why), "{notes}");
    }
    assert_eq!(scene.stored(), 0);
    assert!(scene.approver().poll().unwrap().new.is_empty());
    let outcomes = scene.outcomes("propose_write");
    assert_eq!(outcomes, [AgentOutcome::Blocked; 7]);
}

#[test]
fn without_permission_or_without_a_window_nothing_is_stored() {
    let mut scene = Scene::new();
    allow(
        &scene.store,
        &connection("lectura", Some("dev")),
        AgentAccess::Read,
    );
    allow(&scene.store, &connection("sin", None), AgentAccess::Read);
    allow(
        &scene.store,
        &connection("oculta", Some("prod")),
        AgentAccess::None,
    );
    let ask = |connection: &str| json!({ "connection": connection, "sql": SQL, "max_rows": 1 });
    for (name, why) in [("lectura", "no permite"), ("sin", "entorno")] {
        let answer = scene.client().call("propose_write", ask(name)).error();
        says(&answer, "not_allowed");
        assert!(answer.notes.contains(why), "{answer:?}");
    }
    // Not even that it exists, nor that it is production.
    let hidden = scene.client().call("propose_write", ask("oculta")).error();
    assert!(hidden.notes.contains("No hay ninguna conexión"));

    scene.approver = None;
    let closed = scene.client().call("propose_write", ask("ventas")).error();
    says(&closed, "not_allowed");
    assert!(closed.notes.contains("Abre DB Craft"));
    assert_eq!(scene.stored(), 0);
    assert_eq!(scene.outcomes("propose_write"), [AgentOutcome::Denied; 4]);
}

#[test]
fn only_three_wait_at_once() {
    let mut scene = Scene::new();
    let mut ids = Vec::new();
    for _ in 0..3 {
        scene.propose();
        ids.push(scene.received().id);
        says(&Answer::from(scene.client().receive()).ok(), "pending");
    }
    scene.propose();
    let extra = Answer::from(scene.client().receive()).error();
    says(&extra, "not_allowed");
    assert_eq!(scene.stored(), 3);
    // An answer makes room, even if nobody has asked for it.
    let answer = &ProposalAnswer::Rejected;
    assert!(scene.approver().settle(ids[0], answer).unwrap());
    scene.propose();
    says(&Answer::from(scene.client().receive()).ok(), "pending");
}

#[test]
fn what_is_badly_asked_never_reaches_the_user() {
    let mut scene = Scene::new();
    let long = "ñ".repeat(301);
    let huge = format!("DELETE FROM t WHERE a = '{}'", "a".repeat(70_000));
    for (arguments, why) in [
        (json!({ "sql": SQL }), "max_rows"),
        (json!({ "sql": SQL, "max_rows": 0 }), "max_rows"),
        (json!({ "sql": SQL, "max_rows": -1 }), "no válidos"),
        (
            json!({ "sql": SQL, "max_rows": 1, "approved": true }),
            "no válidos",
        ),
        (json!({ "sql": SQL, "max_rows": 1, "reason": long }), "300"),
        (
            json!({ "sql": SQL, "max_rows": 1, "reason": "a\u{0}" }),
            "control",
        ),
        (json!({ "sql": huge, "max_rows": 1 }), "demasiado largo"),
    ] {
        let mut arguments = arguments;
        arguments["connection"] = json!("ventas");
        let answer = scene.client().call("propose_write", arguments).error();
        assert!(answer.notes.contains(why), "{}", answer.notes);
    }
    assert_eq!(scene.stored(), 0);
    // Nothing to count: the number is not needed, and the user does not see one that means nothing.
    let sql = "DROP TABLE t";
    let arguments = json!({ "connection": "ventas", "sql": sql, "max_rows": 5 });
    scene.client().start_call("propose_write", arguments);
    let proposal = scene.received();
    assert_eq!(proposal.content.max_rows, None);
}
