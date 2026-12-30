//! A held key or a double click over the plan of a design: a loss is accepted once, and the
//! database changes once.

use dbcraft_core::AgentAccess;
use dbcraft_design::Edit;
use egui::{Key, Modifiers, Pos2};

use super::design_flow_tests::{
    column, editing, end_of_apply, file, open_diagram, plan, review, APPLY,
};
use super::diagram_flow_tests::{run, wait_for_diagram};
use super::held_input_tests::{click, place};
use super::tests::{Harness, TempDir};
use crate::state::{Confirmation, ConfirmedAction, DiagramView, ScriptCopy};

const NONE: Modifiers = Modifiers::NONE;
const KEYS: [Key; 2] = [Key::Enter, Key::Space];

/// Reaches what is at `pos` with the Tab key.
fn choose(h: &mut Harness, pos: Pos2) {
    for _ in 0..120 {
        let focused = h.ctx.memory(|m| m.focused());
        let response = focused.and_then(|id| h.ctx.read_response(id));
        if response.is_some_and(|r| r.rect.contains(pos)) {
            return;
        }
        h.key(NONE, Key::Tab);
        h.frame(Vec::new(), NONE);
    }
    panic!("Tab never gets there");
}

/// Goes on holding a key, letting whatever it did end before each repetition.
fn hold(h: &mut Harness, key: Key) {
    for _ in 0..5 {
        h.press(NONE, key);
        h.frame(Vec::new(), NONE);
        end_of_apply(h);
    }
}

/// Two clicks as fast as a double one, with time in between for what the first one does.
fn double_click(h: &mut Harness, pos: Pos2) {
    h.pause(1.0);
    for _ in 0..2 {
        click(h, pos);
        end_of_apply(h);
    }
}

fn accepted(h: &Harness) -> usize {
    review(h).accepted.len()
}

/// Times that a plan has been applied, or that it was tried in vain.
fn attempts(h: &Harness) -> usize {
    let ends = ["Los cambios del diagrama", "No se aplicó el diseño"];
    let texts = h.app.messages.entries().iter().map(|m| &m.text);
    texts
        .filter(|t| ends.iter().any(|end| t.starts_with(end)))
        .count()
}

const LOSS: &str = "250 valores no nulos";

/// Where the box of the only loss is.
fn loss(h: &mut Harness) -> Pos2 {
    let plan = review(h).plan().unwrap();
    let text = format!("{}: {LOSS}", plan.destructive[0].description);
    place(h, &text)
}

fn planned(dir: &TempDir) -> Harness {
    let (mut h, _) = file(dir);
    plan(&mut h, DiagramView::All);
    h
}

fn forget_acceptance(h: &mut Harness) {
    let editing = h.app.diagram.as_mut().unwrap().editing.as_mut().unwrap();
    editing.review.as_mut().unwrap().accepted.clear();
}

#[test]
fn a_loss_is_accepted_once_however_long_the_key_is_held_or_with_a_double_click() {
    let dir = TempDir::new();
    let mut h = planned(&dir);
    let pos = loss(&mut h);
    for key in KEYS {
        forget_acceptance(&mut h);
        choose(&mut h, pos);
        for expected in [1, 0] {
            hold(&mut h, key);
            assert_eq!(accepted(&h), expected, "{key:?}");
            h.release(key);
        }
    }
    for expected in [1, 0] {
        double_click(&mut h, pos);
        assert_eq!(accepted(&h), expected);
    }
}

#[test]
fn the_key_that_accepts_the_loss_does_not_apply_the_plan() {
    for key in KEYS {
        let dir = TempDir::new();
        let mut h = planned(&dir);
        forget_acceptance(&mut h);
        let pos = loss(&mut h);
        choose(&mut h, pos);
        hold(&mut h, key);
        let apply = place(&mut h, APPLY);
        choose(&mut h, apply);
        hold(&mut h, key);
        assert_eq!((accepted(&h), attempts(&h)), (1, 0), "{key:?}");
        assert!(editing(&h).outcome.is_none());
    }
}

#[test]
fn a_plan_is_applied_once_and_its_result_stays_in_view() {
    for how in [Some(Key::Enter), Some(Key::Space), None] {
        let dir = TempDir::new();
        let mut h = planned(&dir);
        let apply = place(&mut h, APPLY);
        match how {
            Some(key) => {
                choose(&mut h, apply);
                hold(&mut h, key);
            }
            None => double_click(&mut h, apply),
        }
        assert_eq!(attempts(&h), 1, "{how:?}");
        assert!(editing(&h).outcome.is_some(), "{how:?}");
    }
}

#[test]
fn a_plan_that_fails_is_not_tried_again_by_a_held_key_nor_stopped_by_a_double_click() {
    for how in [Some(Key::Enter), Some(Key::Space), None] {
        let dir = TempDir::new();
        let mut h = planned(&dir);
        run(&mut h, "BEGIN");
        run(&mut h, "INSERT INTO items VALUES (999, 'x')");
        let diagram = h.app.diagram.as_mut().unwrap();
        diagram.visible = true;
        let apply = place(&mut h, APPLY);
        match how {
            Some(key) => {
                choose(&mut h, apply);
                hold(&mut h, key);
            }
            None => {
                h.pause(1.0);
                click(&mut h, apply);
                assert!(editing(&h).applying.is_some());
                // Now the button to stop it is there.
                click(&mut h, apply);
                let applying = editing(&h).applying.as_ref();
                assert!(applying.is_none_or(|a| !a.interrupted));
                end_of_apply(&mut h);
            }
        }
        assert_eq!(attempts(&h), 1, "{how:?}");
        let failure = review(&h).failure.as_ref().unwrap();
        assert!(failure.hint.is_some(), "{how:?}: the console in the way");
    }
}

#[test]
fn the_button_of_the_explorer_draws_from_memory_before_the_database_answers() {
    let dir = TempDir::new();
    let (mut h, _) = file(&dir);
    open_diagram(&mut h, DiagramView::All);
    h.app.close_diagram();
    // Nobody else can read the file until this ends.
    run(&mut h, "BEGIN EXCLUSIVE");
    let button = place(&mut h, "Diagrama");
    double_click_explorer(&mut h, button);
    h.wait_for("dibujar", |app| {
        let diagram = app.diagram.as_ref().unwrap();
        diagram.scene.is_some()
    });
    let diagram = h.app.diagram.as_ref().unwrap();
    assert!(diagram.reading.is_some() && diagram.read_at.is_some());
    assert_eq!(diagram.source.as_ref().unwrap().keys.len(), 1);
    run(&mut h, "ROLLBACK");
    wait_for_diagram(&mut h);
    assert_eq!(h.app.diagram.as_ref().unwrap().error, None);
}

fn double_click_explorer(h: &mut Harness, pos: Pos2) {
    h.pause(1.0);
    click(h, pos);
    let reading = h.app.diagram.as_ref().unwrap().reading;
    assert!(reading.is_some());
    click(h, pos);
    assert_eq!(h.app.diagram.as_ref().unwrap().reading, reading);
}

#[test]
fn going_back_to_a_design_with_changes_asks_nothing_and_loses_nothing() {
    let dir = TempDir::new();
    let (mut h, _) = file(&dir);
    open_diagram(&mut h, DiagramView::All);
    h.app.start_design();
    let drop = Edit::DropColumn(column(&h, "items", "name"));
    h.app.diagram.as_mut().unwrap().edit(&drop).unwrap();
    h.app.show_consoles();
    let button = place(&mut h, "Diagrama");
    h.pause(1.0);
    click(&mut h, button);
    assert!(h.app.confirmation.is_none() && h.app.diagram_in_front());
    assert!(editing(&h).design.has_changes());
}

#[test]
fn a_saved_script_only_answers_questions_about_the_diagram() {
    let dir = TempDir::new();
    let (mut h, _) = file(&dir);
    open_diagram(&mut h, DiagramView::All);
    h.app.start_design();
    let drop = Edit::DropColumn(column(&h, "items", "name"));
    h.app.diagram.as_mut().unwrap().edit(&drop).unwrap();
    let question = |action| Confirmation {
        title: "¿Seguro?".to_string(),
        reasons: Vec::new(),
        sql: None,
        accept_label: "Sí",
        action,
    };
    // Letting agents read has nothing to do with it, however the script ended.
    h.app.confirmation = Some(question(ConfirmedAction::AllowAgentRead {
        shown: Box::new(crate::state::write_review::samples::target()),
        group: None,
        level_shown: AgentAccess::None,
        current: AgentAccess::None,
    }));
    h.app.diagram.as_mut().unwrap().script = ScriptCopy::Saved;
    h.frame(Vec::new(), NONE);
    h.frame(Vec::new(), NONE);
    assert!(h.app.confirmation.is_some());
    place(&mut h, "Mantener sin acceso");
    h.key(NONE, Key::Escape);
    assert!(h.app.confirmation.is_none() && editing(&h).design.has_changes());

    // Saying no, or another question, forgets the script that was on its way.
    h.app.confirmation = Some(question(ConfirmedAction::CloseDiagram));
    h.app.diagram.as_mut().unwrap().script = ScriptCopy::Saving;
    h.app.cancel_confirmation();
    let script = &h.app.diagram.as_ref().unwrap().script;
    assert_eq!(*script, ScriptCopy::NotAsked);
}
