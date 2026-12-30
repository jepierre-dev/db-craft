//! Each kind of confirmation accepts only what was pressed for it. The ones that give something to
//! agents are asked as the user does, and what matters is what ends up saved.

use dbcraft_core::{AgentAccess, ConnectionConfig, WriteTarget};
use egui::{Event, Key, Modifiers, PointerButton, Pos2};
use uuid::Uuid;

use super::agents_tests::Panel;
use super::held_input_tests::place;
use super::tests::Harness;
use crate::state::{Confirmation, ConfirmedAction, DiagramView, TableListing};

const NONE: Modifiers = Modifiers::NONE;
const ACCEPT: &str = "Hacerlo";

fn target() -> Box<WriteTarget> {
    Box::new(WriteTarget::of(&ConnectionConfig::sqlite_memory("memoria")))
}

fn kinds() -> Vec<ConfirmedAction> {
    use ConfirmedAction as A;
    let id = Uuid::new_v4();
    let kinds = vec![
        A::RunStatements {
            tab_id: id,
            statements: vec!["SELECT 1".into()],
        },
        A::RunTableQuery {
            tab_id: id,
            listing: Box::new(TableListing {
                query: Default::default(),
                values: Default::default(),
                shown: "SELECT 1".into(),
                sql: "SELECT 1".into(),
            }),
        },
        A::CloseTab(id),
        A::OverwriteFile(id),
        A::Connect(Box::new(ConnectionConfig::sqlite_memory("memoria"))),
        A::Disconnect,
        A::DeleteConnection(id),
        A::ForgetSshHost {
            host: "127.0.0.1".into(),
            port: 1,
        },
        A::ClearHistory,
        A::AllowAgentRead {
            shown: target(),
            group: None,
            level_shown: AgentAccess::None,
            current: AgentAccess::None,
        },
        A::AllowAgentWrite {
            shown: target(),
            group: None,
            level_shown: AgentAccess::None,
        },
        A::ClearAgentActivity,
        A::ChangeAgentApp { disconnects: false },
        A::ChangeAgentApp { disconnects: true },
        A::ReplaceDiagram(Some(DiagramView::All)),
        A::ReplaceDiagram(None),
        A::CloseDiagram,
        A::DiscardDesign,
        A::CloseApp,
    ];
    // A new kind has to be added above.
    for kind in &kinds {
        match kind {
            A::RunStatements { .. } | A::CloseTab(_) | A::OverwriteFile(_) | A::Connect(_) => {}
            A::RunTableQuery { .. } | A::Disconnect | A::DeleteConnection(_) => {}
            A::ForgetSshHost { .. } => {}
            A::ClearHistory | A::AllowAgentRead { .. } | A::AllowAgentWrite { .. } => {}
            A::ClearAgentActivity | A::ChangeAgentApp { .. } | A::ReplaceDiagram(_) => {}
            A::CloseDiagram | A::DiscardDesign | A::CloseApp => {}
        }
    }
    kinds
}

fn asked(action: ConfirmedAction) -> Harness {
    let mut h = Harness::in_memory();
    h.app.confirmation = Some(Confirmation {
        title: "¿Hacerlo?".into(),
        reasons: vec!["No se puede deshacer.".into()],
        sql: None,
        accept_label: ACCEPT,
        action,
    });
    h
}

fn idle(h: &mut Harness, frames: usize) {
    for _ in 0..frames {
        h.frame(Vec::new(), NONE);
    }
}

fn button(at: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: NONE,
    }
}

/// What somebody who has not seen the question could be doing. None of it answers.
fn do_what_was_on_its_way(h: &mut Harness, accept: Pos2) {
    // A stall just as it appears, and all that was pressed during it.
    h.time += 0.7;
    let events = vec![
        Event::PointerMoved(accept),
        button(accept, true),
        button(accept, false),
    ];
    h.frame(events, NONE);
    for key in [Key::Tab, Key::ArrowRight, Key::ArrowLeft] {
        h.key(NONE, key);
        h.key(NONE, Key::Space);
        h.key(NONE, Key::Enter);
    }
    // A click that began before it had settled.
    h.frame(vec![button(accept, true)], NONE);
    idle(h, 45);
    h.frame(vec![button(accept, false)], NONE);
    assert!(h.app.confirmation.is_some(), "somebody has answered");
}

fn focus(h: &mut Harness, accept: Pos2) {
    for _ in 0..10 {
        let focused = h.ctx.memory(|m| m.focused());
        let response = focused.and_then(|id| h.ctx.read_response(id));
        if response.is_some_and(|r| r.rect.contains(accept)) {
            return;
        }
        h.key(NONE, Key::Tab);
    }
    panic!("Tab never gets to the button that accepts");
}

#[test]
fn no_kind_is_answered_by_what_was_on_its_way() {
    for (index, kind) in kinds().into_iter().enumerate() {
        let name = format!("kind {index}");
        let mut other = asked(kinds().remove(index));
        idle(&mut other, 60);
        let accept = place(&mut other, ACCEPT);

        let mut h = asked(kind);
        idle(&mut h, 2);
        do_what_was_on_its_way(&mut h, accept);
        assert!(!h.app.close_confirmed, "{name}");
        // The keyboard is where nothing happens, and a reflex Enter says no.
        idle(&mut h, 60);
        h.key(NONE, Key::Enter);
        assert!(h.app.confirmation.is_none(), "{name}");
        assert!(!h.app.close_confirmed, "{name}");
        assert!(h.app.agents.busy.is_none(), "{name}");

        // On purpose, it can be accepted with the keyboard alone.
        focus(&mut other, accept);
        other.key(NONE, Key::Space);
        assert!(other.app.confirmation.is_none(), "{name}");
    }
}

/// Asks for a permission, and tells where the button that gives it is.
fn permission(tag: &str, level: AgentAccess, label: &str) -> (Panel, Uuid, Pos2) {
    let mut config = ConnectionConfig::sqlite_memory("ventas");
    config.database = "ventas.db".into();
    config.color_tag = Some(tag.into());
    let mut panel = Panel::open(&[&config]);
    panel.h.app.request_agent_access(config.id, level);
    panel.h.pause(1.0);
    let accept = panel.place(label);
    panel.h.key(NONE, Key::Escape);
    assert!(panel.h.app.confirmation.is_none());
    panel.h.app.request_agent_access(config.id, level);
    idle(&mut panel.h, 2);
    (panel, config.id, accept)
}

#[test]
fn a_permission_for_agents_is_only_given_on_purpose() {
    for (tag, level, label) in [
        ("prod", AgentAccess::Read, "Permitir la lectura"),
        ("dev", AgentAccess::Write, "Permitir proponer cambios"),
    ] {
        let (mut panel, id, accept) = permission(tag, level, label);
        do_what_was_on_its_way(&mut panel.h, accept);
        assert!(panel.h.app.agents.busy.is_none(), "nothing was asked for");
        let saved = panel.store.agent_grant(id).unwrap().level;
        assert_eq!(saved, AgentAccess::None, "{label}");

        idle(&mut panel.h, 60);
        focus(&mut panel.h, accept);
        panel.h.key(NONE, Key::Space);
        panel.wait_for_grant(id, level);
    }
}

#[test]
fn the_file_of_an_application_only_changes_on_purpose() {
    let mut panel = Panel::open(&[]);
    let file = panel.home().join(".claude.json");
    std::fs::create_dir_all(panel.home()).unwrap();
    std::fs::write(&file, "{}\n").unwrap();
    let read = || std::fs::read_to_string(&file).unwrap();
    panel.click("Aplicaciones");
    let known = |app: &crate::app::DbCraftApp| app.agents.apps.is_some();
    panel.h.wait_for("aplicaciones", known);
    let is_asked = |app: &crate::app::DbCraftApp| app.confirmation.is_some();
    panel.click("Conectar");
    panel.h.wait_for("pregunta", is_asked);
    panel.h.pause(1.0);
    let accept = panel.place("Conectar");
    panel.h.key(NONE, Key::Escape);

    panel.click("Conectar");
    panel.h.wait_for("pregunta", is_asked);
    idle(&mut panel.h, 2);
    do_what_was_on_its_way(&mut panel.h, accept);
    assert_eq!(read(), "{}\n");
    idle(&mut panel.h, 60);
    focus(&mut panel.h, accept);
    panel.h.key(NONE, Key::Space);
    let done = |app: &crate::app::DbCraftApp| app.agents.busy.is_none();
    panel.h.wait_for("escribir", done);
    panel
        .h
        .wait_for("escribir", |_| read().contains("dbcraft-mcp"));
}
