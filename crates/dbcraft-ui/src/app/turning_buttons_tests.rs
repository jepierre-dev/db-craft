//! Buttons that take turns in the same place, and questions that replace others: what was meant
//! for the one that has gone never reaches the one that comes.

use dbcraft_core::domain::schema::MigrationError;
use dbcraft_core::ConnectionConfig;
use egui::{Key, Modifiers, Vec2};

use super::design_flow_tests::{editing, file, plan, review, APPLY};
use super::diagram_flow_tests::run;
use super::held_input_tests::{click, place};
use super::tests::{Harness, TempDir};
use crate::runtime::DesignEvent;
use crate::state::{Applying, Confirmation, ConfirmedAction, DiagramView, RefreshPrompt};

const NONE: Modifiers = Modifiers::NONE;
const KEYS: [Key; 2] = [Key::Enter, Key::Space];
const STOP: &str = "Interrumpir";
/// Of nobody.
const WORK: u64 = 9_999;

/// What the keyboard would press.
fn focused(h: &mut Harness) -> Option<String> {
    h.ctx.enable_accesskit();
    let output = h.frame(Vec::new(), NONE);
    let tree = output.platform_output.accesskit_update.unwrap();
    let node = tree.nodes.iter().find(|(id, _)| *id == tree.focus);
    node.and_then(|(_, n)| n.label().map(str::to_string))
}

fn tab_to(h: &mut Harness, label: &str) {
    for _ in 0..120 {
        if focused(h).as_deref() == Some(label) {
            return;
        }
        h.key(NONE, Key::Tab);
    }
    panic!("Tab never gets to {label}");
}

/// A plan being applied, until `free`. The real work is taken away: waiting for a console, it would
/// end by itself after 5 seconds, sooner than a slow machine gets to the button.
fn applying(dir: &TempDir, screen: Vec2) -> Harness {
    let (mut h, _) = file(dir);
    h.screen = screen;
    plan(&mut h, DiagramView::All);
    run(&mut h, "BEGIN");
    run(&mut h, "INSERT INTO items VALUES (999, 'x')");
    h.app.diagram.as_mut().unwrap().visible = true;
    tab_to(&mut h, APPLY);
    h.key(NONE, Key::Enter);
    let real = editing(&h).applying.as_ref().unwrap().work_id;
    h.app.interrupt_design();
    applying_now(&mut h).work_id = WORK;
    applying_now(&mut h).interrupted = false;
    h.wait_for("el final del trabajo de verdad", |app| {
        app.messages
            .entries()
            .iter()
            .any(|m| m.text.contains("No se aplicó el diseño"))
    });
    assert_ne!(real, WORK);
    h.app.messages = Default::default();
    h.frame(Vec::new(), NONE);
    h
}

fn applying_now(h: &mut Harness) -> &mut Applying {
    let diagram = h.app.diagram.as_mut().unwrap();
    let editing = diagram.editing.as_mut().unwrap();
    editing.applying.as_mut().unwrap()
}

/// The plan has ended without being applied, and now nothing is in its way.
fn free(h: &mut Harness) {
    h.app.finish_design_work(DesignEvent::Applied {
        work_id: WORK,
        result: Box::new(Err(MigrationError::Failed {
            step: None,
            reason: "La base está ocupada".to_string(),
            state: "No se cambió nada".to_string(),
            backups: Vec::new(),
        })),
    });
    assert!(review(h).failure.is_some());
    run(h, "ROLLBACK");
    h.app.diagram.as_mut().unwrap().visible = true;
}

fn nothing_applied(h: &mut Harness) {
    h.frame(Vec::new(), NONE);
    assert!(editing(h).applying.is_none(), "it is being applied again");
    assert!(editing(h).outcome.is_none());
}

#[test]
fn a_key_meant_to_interrupt_never_applies_the_plan() {
    for key in KEYS {
        // Interrupted, and pressed again; or it ends by itself just before the first press.
        for presses in [1, 0] {
            let dir = TempDir::new();
            let mut h = applying(&dir, Vec2::new(1280.0, 800.0));
            tab_to(&mut h, STOP);
            for _ in 0..presses {
                h.key(NONE, key);
                assert!(applying_now(&mut h).interrupted);
            }
            free(&mut h);
            for _ in 0..3 {
                h.key(NONE, key);
                nothing_applied(&mut h);
            }
        }
    }
}

#[test]
fn a_click_meant_to_interrupt_never_applies_the_plan() {
    for screen in [Vec2::new(1280.0, 800.0), Vec2::new(860.0, 540.0)] {
        let dir = TempDir::new();
        let mut h = applying(&dir, screen);
        let stop = place(&mut h, STOP);
        free(&mut h);
        h.pause(1.0);
        click(&mut h, stop);
        nothing_applied(&mut h);
        // Neither is it under the pointer of who has just pressed the other one.
        let apply = place(&mut h, APPLY);
        assert!(apply.distance(stop) > 100.0, "{apply:?} {stop:?}");
    }
}

fn question(title: &str, action: ConfirmedAction) -> Confirmation {
    Confirmation {
        title: title.to_string(),
        reasons: Vec::new(),
        sql: None,
        accept_label: "Sí",
        action,
    }
}

#[test]
fn a_question_that_replaces_another_starts_at_the_safe_answer() {
    for key in KEYS {
        // The same question again is a new one too.
        for title in ["Otra", "Una"] {
            let mut h = Harness::in_memory();
            h.app.confirmation = Some(question("Una", ConfirmedAction::CloseApp));
            h.frame(Vec::new(), NONE);
            h.pause(1.0);
            tab_to(&mut h, "Sí");
            h.app.cancel_confirmation();
            h.app.confirmation = Some(question(title, ConfirmedAction::CloseApp));
            h.key(NONE, key);
            assert!(!h.app.close_confirmed, "{key:?} {title}");
            assert_eq!(focused(&mut h).as_deref(), Some("Cancelar"));
            h.pause(1.0);
            h.key(NONE, key);
            assert!(h.app.confirmation.is_none() && !h.app.close_confirmed);
        }
    }
}

#[test]
fn refreshing_a_design_with_changes_starts_at_the_answer_that_does_nothing() {
    for (conflicts, safe) in [
        (vec![], "Cancelar"),
        (vec!["x".into()], "Seguir con mi diseño"),
    ] {
        let dir = TempDir::new();
        let (mut h, _) = file(&dir);
        plan(&mut h, DiagramView::All);
        let diagram = h.app.diagram.as_mut().unwrap();
        diagram.refresh_prompt = Some(RefreshPrompt { conflicts });
        h.frame(Vec::new(), NONE);
        assert_eq!(focused(&mut h).as_deref(), Some(safe));
        h.pause(1.0);
        h.key(NONE, Key::Enter);
        let diagram = h.app.diagram.as_ref().unwrap();
        assert!(diagram.refresh_prompt.is_none() && diagram.reading.is_none());
        assert!(editing(&h).design.has_changes());
    }
}

#[test]
fn cancelling_the_test_of_a_connection_twice_does_not_test_it_again() {
    for key in KEYS {
        let mut h = Harness::in_memory();
        let config = ConnectionConfig::postgres("x", "h.invalid", 5432, "a", "b", None);
        h.app.conn_form.open_edit(&config);
        h.app.conn_form.test_id = Some(uuid::Uuid::new_v4());
        tab_to(&mut h, "Cancelar prueba");
        for _ in 0..3 {
            h.key(NONE, key);
            assert!(h.app.conn_form.test_id.is_none(), "{key:?}");
        }
    }
}

#[test]
fn cancelling_the_reading_of_a_diagram_twice_does_not_read_it_again() {
    for key in KEYS {
        let dir = TempDir::new();
        let (mut h, _) = file(&dir);
        super::design_flow_tests::open_diagram(&mut h, DiagramView::All);
        h.app.diagram.as_mut().unwrap().reading = Some(9_999);
        tab_to(&mut h, "Cancelar");
        for _ in 0..3 {
            h.key(NONE, key);
            assert!(h.app.diagram.as_ref().unwrap().reading.is_none(), "{key:?}");
        }
    }
}

#[test]
fn a_switch_pressed_with_the_keyboard_keeps_it() {
    let mut h = Harness::in_memory();
    let before = h.app.theme_mode;
    let tip = ["Cambiar a tema claro", "Cambiar a tema oscuro"];
    let start = if before.is_dark() { 0 } else { 1 };
    tab_to(&mut h, tip[start]);
    h.key(NONE, Key::Enter);
    assert!(h.app.theme_mode != before);
    assert_eq!(focused(&mut h).as_deref(), Some(tip[1 - start]));
}
