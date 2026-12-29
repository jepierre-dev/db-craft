//! From the proposal of an agent to the change in the database, through the window.

use std::cell::RefCell;
use std::sync::Arc;
use std::time::{Duration, Instant};

use dbcraft_core::{AgentAccess, ConnectionConfig};
use dbcraft_storage::{
    AppStore, MemorySecretStore, ProposalAnswer, ProposalContent, ProposalStatus, SentProposal,
};
use dbcraft_update::{Source, Updater, Version};
use egui::{RawInput, ViewportCommand, ViewportEvent, ViewportId};
use uuid::Uuid;

use super::held_input_tests::{click, place};
use super::tests::{Harness, TempDir};
use super::updates::Updates;
use crate::runtime::agents::AgentRequest;
use crate::state::write_review::Stage;

struct World {
    window: Option<Harness>,
    store: AppStore,
    config: ConnectionConfig,
    dir: TempDir,
}

impl World {
    fn new() -> Self {
        let dir = TempDir::new();
        let target = dir.0.join("ventas.db");
        let conn = rusqlite::Connection::open(&target).unwrap();
        conn.execute_batch("CREATE TABLE t (a); INSERT INTO t VALUES (1), (2)")
            .unwrap();
        let secrets = Arc::new(MemorySecretStore::new());
        let open = || AppStore::open_at_path(&dir.0.join("db.sqlite"), secrets.clone()).unwrap();
        let store = open();
        let mut config = ConnectionConfig::sqlite_file("ventas", target.to_str().unwrap());
        config.color_tag = Some("dev".to_string());
        store.save_connection(&config).unwrap();
        store.set_agents_enabled(true).unwrap();
        store
            .set_agent_access(config.id, AgentAccess::Write)
            .unwrap();
        let mut window = Harness::new(open());
        window.app = window.app.with_agent_writes();
        Self {
            window: Some(window),
            store,
            config,
            dir,
        }
    }

    /// Until the window has it, without opening it.
    fn propose(&mut self, sql: &str) -> SentProposal {
        let content = ProposalContent {
            connection_id: self.config.id,
            sql: sql.to_string(),
            max_rows: Some(5),
            client: None,
            reason: None,
        };
        let sent = loop {
            let sent = self.store.deliver_proposal(Uuid::new_v4(), &content);
            match sent.unwrap() {
                Some(sent) => break sent,
                // The window has not become the approver yet.
                None => std::thread::sleep(Duration::from_millis(20)),
            }
        };
        let window = self.window.as_mut().unwrap();
        window.wait_for("la propuesta", |app| app.agent_writes.waiting() == 1);
        assert!(window.app.agent_writes.dialog.is_none());
        sent
    }

    fn approve(&mut self) {
        for label in ["Revisar", "Aprobar y ejecutar"] {
            let window = self.window.as_mut().unwrap();
            let button = place(window, label);
            click(window, button);
            // Reading it to the end enables the button, and then it has to settle.
            for _ in 0..3 {
                window.pause(1.0);
            }
        }
    }

    /// With an update ready, and nothing asked to GitHub.
    fn with_updates(&mut self) -> &mut Harness {
        let window = self.window.as_mut().unwrap();
        let updater = Updater::new(Version::new(0, 4, 0), None, Source::github());
        window.app.updating = Some(Updates::new(updater));
        window.app.updates.automatic = false;
        window
    }

    fn rows(&self) -> i64 {
        let conn = rusqlite::Connection::open(&self.config.database).unwrap();
        let sql = "SELECT count(*) FROM t";
        conn.query_row(sql, [], |row| row.get(0)).unwrap()
    }
}

#[test]
fn a_change_goes_from_the_agent_to_the_database_through_the_button() {
    let mut world = World::new();
    let sent = RefCell::new(world.propose("DELETE FROM t WHERE a = 1"));
    assert_eq!(world.rows(), 2);
    world.approve();
    let window = world.window.as_mut().unwrap();
    window.wait_for("el final", |app| {
        let dialog = app.agent_writes.dialog.as_ref();
        dialog.is_some_and(|d| matches!(d.stage, Stage::Ended(..)))
    });
    place(window, "Cambios guardados");
    // The user is told before anything is written down, so it may not be there yet.
    let answer = RefCell::new(ProposalStatus::Pending);
    window.wait_for("la respuesta para el agente", |_| {
        let status = sent.borrow_mut().check(&world.store).unwrap();
        let is_answered = matches!(status, ProposalStatus::Answered(_));
        answer.replace(status);
        is_answered
    });
    assert_eq!(world.rows(), 1);
    let affected = vec![Some(1)];
    let done = ProposalStatus::Answered(ProposalAnswer::done(affected));
    assert_eq!(answer.into_inner(), done);
}

/// Whether closing the window asks first, and why.
fn asks_to_close(window: &mut Harness) -> Option<Vec<String>> {
    window.app.confirmation = None;
    let mut input = RawInput::default();
    let viewport = input.viewports.entry(ViewportId::ROOT).or_default();
    viewport.events = vec![ViewportEvent::Close];
    let output = window.frame_with(input);
    let mut commands = output.viewport_output.values().flat_map(|v| &v.commands);
    let is_kept = commands.any(|c| *c == ViewportCommand::CancelClose);
    let question = window.app.confirmation.take();
    assert_eq!(is_kept, question.is_some());
    question.map(|question| question.reasons)
}

/// The user must not believe that a permission is gone if it could not be written.
#[test]
fn closing_asks_if_the_permission_is_still_there() {
    let mut world = World::new();
    world.propose("DELETE FROM t WHERE a = 1");
    let other = rusqlite::Connection::open(world.dir.0.join("db.sqlite")).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    let window = world.window.as_mut().unwrap();
    for label in ["Revisar", "Rechazar y quitar la escritura"] {
        let button = place(window, label);
        click(window, button);
        for _ in 0..3 {
            window.pause(1.0);
        }
    }
    let reasons = asks_to_close(window).expect("it asks");
    assert!(reasons.iter().any(|r| r.contains("conserven el permiso")));

    // Staying is enough: it goes on trying.
    other.execute_batch("ROLLBACK").unwrap();
    window.wait_for("el permiso", |app| app.permission_lost_on_exit().is_none());
    assert_eq!(asks_to_close(window), None);
    let grant = world.store.agent_grant(world.config.id).unwrap();
    assert_eq!(grant.level, AgentAccess::Read);
}

#[test]
fn closing_while_it_runs_asks_and_undoes_it() {
    let mut world = World::new();
    let endless = "INSERT INTO t WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c)
                   SELECT count(*) FROM c";
    let mut sent = world.propose(endless);
    let window = world.window.as_mut().unwrap();
    assert_eq!(window.app.write_lost_on_exit(), None);
    world.approve();
    let window = world.window.as_mut().unwrap();
    let text = window.app.write_lost_on_exit().unwrap();
    assert!(text.contains("«ventas»") && text.contains("se deshará"));
    window.app.write_desk.take().unwrap().finish();
    let status = sent.check(&world.store).unwrap();
    assert!(matches!(
        status,
        ProposalStatus::Answered(ProposalAnswer::Failed { .. })
    ));
    assert_eq!(world.rows(), 2);
}

/// Whether the window stays, without any question that could be answered «yes».
fn restart_is_held(window: &mut Harness, why: &str) {
    for is_accepted in [false, true] {
        window.app.restart_to_update();
        window.app.close_confirmed = is_accepted;
        let output = window.close_window();
        let commands = &output.viewport_output[&ViewportId::ROOT].commands;
        assert!(commands.contains(&ViewportCommand::CancelClose));
        assert!(window.app.confirmation.is_none());
        assert!(!window.app.is_restarting() && !window.app.close_confirmed);
        let toasts = window.app.messages.active_toasts(Instant::now());
        assert!(toasts.iter().any(|t| t.text.contains(why)));
    }
}

#[test]
fn an_update_never_restarts_over_a_change_that_runs() {
    let mut world = World::new();
    world.with_updates();
    let endless = "INSERT INTO t WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c)
                   SELECT count(*) FROM c";
    world.propose(endless);
    world.approve();
    let window = world.window.as_mut().unwrap();
    restart_is_held(window, "un cambio que aprobaste");
    assert!(window.app.write_lost_on_exit().is_some(), "it goes on");
    // Closing for another reason still asks, as always.
    assert!(asks_to_close(window).is_some());
    window.app.write_desk.take().unwrap().finish();
}

#[test]
fn an_update_never_restarts_over_a_permission_that_is_being_saved() {
    let mut world = World::new();
    world.with_updates();
    world.propose("DELETE FROM t WHERE a = 1");
    let other = rusqlite::Connection::open(world.dir.0.join("db.sqlite")).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    let window = world.window.as_mut().unwrap();
    for label in ["Revisar", "Rechazar y quitar la escritura"] {
        let button = place(window, label);
        click(window, button);
        for _ in 0..3 {
            window.pause(1.0);
        }
    }
    restart_is_held(window, "un permiso de los agentes");
    other.execute_batch("ROLLBACK").unwrap();
    window.wait_for("el permiso", |app| app.permission_lost_on_exit().is_none());

    // The same for the ones that are changed in the panel.
    window.app.toggle_agents();
    window.wait_for("el panel", |app| app.agents.access.is_some());
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    window.app.ask_agents(AgentRequest::SetEnabled(false));
    restart_is_held(window, "un permiso de los agentes");
    other.execute_batch("ROLLBACK").unwrap();
    window.wait_for("el panel", |app| !app.is_saving_agent_access());
    assert!(!world.store.agents_enabled().unwrap());
    window.app.restart_to_update();
    let output = window.close_window();
    let commands = &output.viewport_output[&ViewportId::ROOT].commands;
    assert!(!commands.contains(&ViewportCommand::CancelClose));
}

#[test]
fn reading_a_change_does_not_count_as_reading_the_notice_of_updates() {
    const NOTICE: &str = "DB Craft buscará versiones nuevas en GitHub";
    let mut world = World::new();
    world.with_updates().app.updates.notice = true;
    world.propose("DELETE FROM t WHERE a = 1");
    let told = |store: &AppStore| store.get_setting("update_told").unwrap();
    let window = world.window.as_mut().unwrap();
    assert!(window.sees(NOTICE), "with the one of the change");
    // One second and a half is left.
    let start = Instant::now();
    for half in 0..=57 {
        let at = start + Duration::from_millis(500 * half);
        window.app.count_notice_as_read(at);
    }
    let button = place(window, "Revisar");
    click(window, button);
    assert!(window.app.agent_writes.dialog.is_some());
    assert!(!window.sees(NOTICE));
    // The time that passes behind the dialog, for real and as if it were painted.
    std::thread::sleep(Duration::from_millis(1_600));
    let later = start + Duration::from_secs(60);
    for second in 0..60 {
        let at = later + Duration::from_secs(second);
        window.app.count_notice_as_read(at);
    }
    window.pause(1.0);
    assert_eq!(told(&world.store), None);
    window.app.agent_writes.dialog = None;
    assert!(window.sees(NOTICE));
    assert_eq!(told(&world.store), None);
    // It goes on from where it was.
    let later = start + Duration::from_secs(200);
    for second in 0..=2 {
        let at = later + Duration::from_secs(second);
        window.app.count_notice_as_read(at);
    }
    assert_eq!(told(&world.store).as_deref(), Some("seen"));
}
