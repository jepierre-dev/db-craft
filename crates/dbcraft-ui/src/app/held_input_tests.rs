//! A key that is held and a double click give one order, whatever is on screen by then.

use std::time::{Duration, Instant};

use dbcraft_core::{DbValue, ObjectKind, ObjectPath};
use egui::{Event, Key, Modifiers, PointerButton, Pos2, Shape};

use super::tests::{key_event, Harness};
use crate::app::editing::editor_id;
use crate::state::RunScope;

const CTRL: Modifiers = Modifiers::COMMAND;
const NONE: Modifiers = Modifiers::NONE;
const SHIFT: Modifiers = Modifiers {
    shift: true,
    ..Modifiers::COMMAND
};

/// Connected, with a table that counts how many times something has run.
fn counting() -> Harness {
    let mut h = Harness::in_memory();
    h.connect();
    run(&mut h, "CREATE TABLE marcas (n int)");
    h
}

fn run(h: &mut Harness, sql: &str) {
    h.write(sql);
    h.app.run_active_tab(RunScope::Current);
    settle(h);
    assert_eq!(h.app.active_tab().unwrap().last_error, None, "{sql}");
}

fn settle(h: &mut Harness) {
    h.wait_for("terminar", |app| app.tabs.iter().all(|t| !t.is_running()));
    h.frame(Vec::new(), NONE);
}

/// The same, almost without time going by for the interface however busy the computer is: for what
/// has to happen within a double click.
fn settle_at_once(h: &mut Harness) {
    let start = Instant::now();
    while h.app.tabs.iter().any(|t| t.is_running()) {
        assert!(start.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(5));
        // Each frame adds this much.
        h.time -= 1.0 / 60.0 - 1e-6;
        h.frame(Vec::new(), NONE);
    }
}

fn marks(h: &mut Harness) -> i64 {
    run(h, "SELECT count(*) FROM marcas");
    match h.first_cell() {
        Some(DbValue::Int(n)) => n,
        other => panic!("{other:?}"),
    }
}

/// How many times something has run and ended. The number of the next run also goes up when the
/// structure is read again for the suggestions, which happens on its own.
fn runs(h: &Harness) -> usize {
    h.app.history.len()
}

/// Goes on holding a key, letting whatever it did end before each repetition.
fn hold(h: &mut Harness, modifiers: Modifiers, key: Key) {
    for _ in 0..5 {
        h.press(modifiers, key);
        settle(h);
    }
}

/// Where a text is painted.
pub(super) fn place(h: &mut Harness, text: &str) -> Pos2 {
    fn find(shape: &Shape, text: &str) -> Option<Pos2> {
        match shape {
            Shape::Text(t) if t.galley.text() == text => Some(t.visual_bounding_rect().center()),
            Shape::Vec(shapes) => shapes.iter().find_map(|s| find(s, text)),
            _ => None,
        }
    }
    h.frame(Vec::new(), NONE);
    let output = h.frame(Vec::new(), NONE);
    let mut shapes = output.shapes.iter().rev();
    let found = shapes.find_map(|clipped| find(&clipped.shape, text));
    found.unwrap_or_else(|| panic!("«{text}» is not on screen"))
}

pub(super) fn click(h: &mut Harness, pos: Pos2) {
    h.frame(vec![Event::PointerMoved(pos)], NONE);
    for pressed in [true, false] {
        let event = Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: NONE,
        };
        h.frame(vec![event], NONE);
    }
}

#[test]
fn holding_ctrl_enter_runs_once_even_if_it_ends_meanwhile() {
    for modifiers in [CTRL, SHIFT] {
        let mut h = counting();
        h.write("INSERT INTO marcas VALUES (1)");
        hold(&mut h, modifiers, Key::Enter);
        h.release(Key::Enter);
        // Pressed again, it does run again.
        h.key(modifiers, Key::Enter);
        settle(&mut h);
        assert_eq!(marks(&mut h), 2);
    }
}

#[test]
fn a_window_that_flashes_does_not_forget_a_held_key() {
    let mut h = counting();
    h.write("INSERT INTO marcas VALUES (1)");
    h.press(CTRL, Key::Enter);
    for focused in [false, true, false] {
        h.pause(0.5);
        h.frame(vec![Event::WindowFocused(focused)], NONE);
        hold(&mut h, CTRL, Key::Enter);
    }
    h.release(Key::Enter);
    assert_eq!(marks(&mut h), 1);
}

#[test]
fn a_held_ctrl_enter_accepts_no_dialog() {
    let mut h = counting();
    run(&mut h, "INSERT INTO marcas VALUES (1)");
    h.write("DELETE FROM marcas");
    hold(&mut h, CTRL, Key::Enter);
    assert!(h.app.confirmation.is_some());
    h.release(Key::Enter);
    h.pause(1.0);
    // Not even with Ctrl up and the dangerous button chosen.
    h.key(Modifiers::SHIFT, Key::Tab);
    h.frame(Vec::new(), NONE);
    h.key(NONE, Key::Enter);
    assert!(h.app.confirmation.is_none());
    settle(&mut h);
    assert_eq!(marks(&mut h), 0);

    h.write("INSERT INTO marcas VALUES (:n)");
    hold(&mut h, CTRL, Key::Enter);
    let prompt = h.app.parameter_prompt.as_mut().expect("asks for the value");
    prompt.fields[0].1.text = "7".to_string();
    hold(&mut h, NONE, Key::Enter);
    assert!(h.app.parameter_prompt.is_some());
    h.release(Key::Enter);
    // The same Enter that accepts goes on being held over the editor, and writes nothing.
    let sql = h.sql().to_string();
    h.app.focus_active_editor();
    hold(&mut h, NONE, Key::Enter);
    h.app.focus_active_editor();
    hold(&mut h, NONE, Key::Enter);
    assert!(h.app.parameter_prompt.is_none());
    assert_eq!(h.sql(), sql);
    assert_eq!(marks(&mut h), 1);
}

#[test]
fn held_shortcuts_act_once() {
    let mut h = counting();
    hold(&mut h, CTRL, Key::T);
    assert_eq!(h.app.tabs.len(), 2);
    h.release(Key::T);
    hold(&mut h, CTRL, Key::T);
    h.release(Key::T);
    assert_eq!(h.app.tabs.len(), 3);
    hold(&mut h, CTRL | Modifiers::CTRL, Key::Tab);
    assert_eq!(h.app.active_tab_idx, 0);
    h.release(Key::Tab);
    hold(&mut h, CTRL, Key::W);
    assert_eq!(h.app.tabs.len(), 2);
    h.release(Key::W);
    hold(&mut h, SHIFT, Key::T);
    assert_eq!(h.app.tabs.len(), 3);
    h.release(Key::T);
    hold(&mut h, CTRL, Key::K);
    assert!(h.app.command_palette_open, "it would open and close");
    h.release(Key::K);
    h.key(NONE, Key::Escape);

    h.write("uno");
    hold(&mut h, CTRL, Key::Slash);
    assert_eq!(h.sql(), "-- uno");
}

#[test]
fn holding_goes_on_writing_moving_searching_and_undoing() {
    let mut h = Harness::in_memory();
    h.write("a a a");
    hold(&mut h, NONE, Key::Enter);
    assert_eq!(h.sql(), "a a a\n\n\n\n\n");
    h.release(Key::Enter);
    hold(&mut h, NONE, Key::Backspace);
    assert_eq!(h.sql(), "a a a");
    h.release(Key::Backspace);
    hold(&mut h, NONE, Key::ArrowLeft);
    assert_eq!(h.app.active_tab().unwrap().selection, 0..0);
    h.release(Key::ArrowLeft);
    hold(&mut h, NONE, Key::Delete);
    assert_eq!(h.sql(), "");
    h.release(Key::Delete);
    for _ in 0..4 {
        let mut events = vec![key_event(Key::X, NONE, true)];
        events.push(Event::Text("x".to_string()));
        h.frame(events, NONE);
    }
    assert_eq!(h.sql(), "xxxx");
    h.release(Key::X);

    h.write("b\n");
    h.key(CTRL, Key::D);
    h.key(CTRL, Key::D);
    let edited = h.sql().to_string();
    h.press(CTRL, Key::Z);
    let once = h.sql().to_string();
    h.press(CTRL, Key::Z);
    assert!(edited != once && h.sql() != once, "undoes step by step");
    h.release(Key::Z);

    h.write("a a a");
    h.key(CTRL, Key::F);
    h.frame(Vec::new(), NONE);
    h.type_text("a");
    let mut seen = Vec::new();
    for _ in 0..3 {
        h.press(NONE, Key::Enter);
        seen.push(h.app.active_tab().unwrap().selection.start);
    }
    seen.sort_unstable();
    assert_eq!(seen, [0, 2, 4]);
}

#[test]
fn a_key_let_go_of_elsewhere_works_again() {
    let mut h = Harness::in_memory();
    // A system dialog takes the keyboard while the key is down.
    h.press(CTRL, Key::T);
    h.frame(vec![Event::WindowFocused(false)], NONE);
    h.pause(2.0);
    h.frame(vec![Event::WindowFocused(true)], NONE);
    h.press(CTRL, Key::T);
    assert_eq!(h.app.tabs.len(), 3);

    // Shift is let go of first, so the same key announces another sign.
    h.write("uno");
    for expected in ["-- uno", "uno"] {
        let physical = |key, pressed| Event::Key {
            key,
            physical_key: Some(Key::Num7),
            pressed,
            repeat: false,
            modifiers: CTRL,
        };
        h.frame(vec![physical(Key::Slash, true)], CTRL);
        h.frame(vec![physical(Key::Num7, false)], NONE);
        assert_eq!(h.sql(), expected);
    }
}

#[test]
fn a_letter_held_for_a_shortcut_is_not_written_when_ctrl_goes_up() {
    let mut h = Harness::in_memory();
    h.press(CTRL, Key::T);
    h.frame(Vec::new(), NONE);
    assert!(h.ctx.memory(|m| m.focused()) == Some(editor_id(h.app.active_tab().unwrap().id)));
    let before = h.sql().to_string();
    let events = vec![key_event(Key::T, NONE, true), Event::Text("t".to_string())];
    h.frame(events, NONE);
    assert_eq!(h.sql(), before);
}

#[test]
fn a_double_click_gives_one_order() {
    let mut h = counting();
    h.write("INSERT INTO marcas VALUES (1)");
    h.app.run_active_tab(RunScope::Current);
    settle(&mut h);
    h.write("DELETE FROM marcas");
    h.app.run_active_tab(RunScope::Current);
    // As if the first click had opened the dialog under the pointer.
    let accept = place(&mut h, "Ejecutar");
    h.pause(1.0);
    h.frame(
        vec![Event::PointerButton {
            pos: accept,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: NONE,
        }],
        NONE,
    );
    h.frame(vec![Event::PointerGone], NONE);
    click(&mut h, accept);
    assert!(h.app.confirmation.is_some(), "the second one is ignored");
    h.pause(1.0);
    click(&mut h, accept);
    assert!(h.app.confirmation.is_none());
    settle(&mut h);
    assert_eq!(marks(&mut h), 0);

    // The second click arrives when the statement has already ended.
    h.write("EXPLAIN SELECT 1");
    let explain = place(&mut h, "EXPLAIN");
    let first = runs(&h);
    h.pause(1.0);
    for _ in 0..2 {
        click(&mut h, explain);
        settle_at_once(&mut h);
    }
    assert_eq!(runs(&h), first + 1);
    h.pause(1.0);
    click(&mut h, explain);
    settle(&mut h);
    assert_eq!(runs(&h), first + 2);
}

#[test]
fn a_table_filters_marks_and_applies_once() {
    let mut h = counting();
    run(&mut h, "CREATE TABLE items (id INTEGER PRIMARY KEY, n int)");
    run(&mut h, "INSERT INTO items VALUES (1, 1), (2, 2)");
    let path = ObjectPath::new(ObjectKind::Table, vec!["items".to_string()]);
    h.app.open_table_preview(path);
    settle(&mut h);

    let hint = place(&mut h, "condición, y pulsa Enter");
    click(&mut h, hint);
    h.type_text("id > 0");
    let first = runs(&h);
    hold(&mut h, NONE, Key::Enter);
    h.release(Key::Enter);
    assert_eq!(runs(&h), first + 1);

    let cell = place(&mut h, "2");
    click(&mut h, cell);
    let pending = |h: &Harness| h.app.active_tab().unwrap().pending_changes();
    hold(&mut h, NONE, Key::Delete);
    assert_eq!(pending(&h), 1, "it would mark the row and take it away");
    h.release(Key::Delete);

    let review = place(&mut h, "Revisar cambios (1)");
    h.pause(1.0);
    click(&mut h, review);
    click(&mut h, review);
    let visible = |h: &Harness| h.app.active_tab().unwrap().show_diff_modal;
    assert!(visible(&h), "the second click does not close it");
    let apply = place(&mut h, "Aplicar cambios");
    let first = runs(&h);
    h.pause(1.0);
    click(&mut h, apply);
    settle(&mut h);
    click(&mut h, apply);
    settle(&mut h);
    assert!(!visible(&h));
    // The change, and at most the listing that is read again after it.
    assert!(runs(&h) <= first + 2);
    run(&mut h, "SELECT count(*) FROM items");
    assert_eq!(h.first_cell(), Some(DbValue::Int(1)));
}

#[test]
fn a_held_key_presses_a_focused_button_once() {
    for key in [Key::Enter, Key::Space] {
        let mut h = counting();
        h.write("SELECT 1");
        let explain = place(&mut h, "EXPLAIN");
        let editor = h.ctx.memory(|m| m.focused()).unwrap();
        h.ctx.memory_mut(|m| m.surrender_focus(editor));
        let chosen = |h: &Harness| {
            let focused = h.ctx.memory(|m| m.focused());
            let response = focused.and_then(|id| h.ctx.read_response(id));
            response.is_some_and(|r| r.rect.contains(explain))
        };
        for _ in 0..60 {
            if chosen(&h) {
                break;
            }
            h.key(NONE, Key::Tab);
            h.frame(Vec::new(), NONE);
        }
        assert!(chosen(&h), "Tab reaches the button");
        let first = runs(&h);
        hold(&mut h, NONE, key);
        assert_eq!(runs(&h), first + 1);
    }
}
