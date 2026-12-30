//! Every question accepts only what was pressed for it. The one about SSH servers has its own
//! tests, and so does the one about changes of agents.

use std::sync::Arc;

use dbcraft_core::{DbValue, ObjectKind, ObjectPath};
use dbcraft_storage::{AppStore, MemorySecretStore};
use egui::{Event, Key, Modifiers, PointerButton, Pos2};

use super::design_flow_tests::{file, plan};
use super::held_input_tests::place;
use super::tests::{Harness, TempDir};
use crate::state::{Confirmation, ConfirmedAction, CopyState, DiagramView, DiscardPrompt};
use crate::state::{RefreshPrompt, RunScope};

const NONE: Modifiers = Modifiers::NONE;

struct Case {
    h: Harness,
    accept: &'static str,
    is_open: fn(&Harness) -> bool,
    is_accepted: fn(&mut Harness) -> bool,
    _dir: TempDir,
}

fn confirmation() -> Case {
    let mut h = Harness::in_memory();
    h.app.confirmation = Some(Confirmation {
        title: "¿Cerrar?".to_string(),
        reasons: Vec::new(),
        sql: None,
        accept_label: "Sí",
        action: ConfirmedAction::CloseApp,
    });
    Case {
        h,
        accept: "Sí",
        is_open: |h| h.app.confirmation.is_some(),
        is_accepted: |h| h.app.close_confirmed,
        _dir: TempDir::new(),
    }
}

fn refresh() -> Case {
    let dir = TempDir::new();
    let (mut h, _) = file(&dir);
    plan(&mut h, DiagramView::All);
    let prompt = RefreshPrompt { conflicts: vec![] };
    h.app.diagram.as_mut().unwrap().refresh_prompt = Some(prompt);
    Case {
        h,
        accept: "Descartar y actualizar",
        is_open: |h| h.app.diagram.as_ref().unwrap().refresh_prompt.is_some(),
        is_accepted: |h| h.app.diagram.as_ref().unwrap().reading.is_some(),
        _dir: dir,
    }
}

fn discard() -> Case {
    // Only a store with a file has who discards them.
    let dir = TempDir::new();
    let vault = Arc::new(MemorySecretStore::new());
    let mut h = Harness::new(AppStore::open_at_path(&dir.0.join("db.sqlite"), vault).unwrap());
    h.wait_for("restauración", |app| app.autosave.restored);
    h.app.discard_prompt = Some(DiscardPrompt {
        consoles: 2,
        copy: CopyState::NotAsked,
    });
    Case {
        h,
        accept: "Descartar 2 consolas",
        is_open: |h| h.app.discard_prompt.is_some(),
        is_accepted: |h| {
            if h.app.discard_prompt.is_some() {
                return false;
            }
            // Consoles are saved after it by the same thread: then its answer has arrived too.
            h.write("SELECT 'otra'");
            h.app.knows_what_is_saved();
            h.wait_for("guardado", |app| app.autosave.unanswered == 0);
            {
                let mut all = h.app.messages.entries().iter();
                all.any(|m| m.text.contains("escart") || m.text.contains("borrado nada"))
            }
        },
        _dir: dir,
    }
}

fn edited_rows() -> Case {
    let mut h = Harness::in_memory();
    h.connect();
    for sql in [
        "CREATE TABLE t (id INTEGER PRIMARY KEY, n TEXT)",
        "INSERT INTO t VALUES (1, 'uno')",
    ] {
        h.write(sql);
        h.app.run_active_tab(RunScope::Current);
        h.wait_for("terminar", |app| app.tabs.iter().all(|t| !t.is_running()));
    }
    let table = ObjectPath::new(ObjectKind::Table, vec!["t".to_string()]);
    h.app.open_table_preview(table);
    h.wait_for("filas", |app| {
        let tab = app.active_tab().unwrap();
        !tab.is_running() && tab.last_result.is_some()
    });
    let tab = &mut h.app.tabs[h.app.active_tab_idx];
    let original = vec![DbValue::Int(1), DbValue::Text("uno".into())];
    tab.changes.keep_original(0, original);
    tab.changes.stage_update(0, 1, DbValue::Text("dos".into()));
    tab.show_diff_modal = true;
    Case {
        h,
        accept: "Descartar cambios",
        is_open: |h| h.app.active_tab().unwrap().show_diff_modal,
        is_accepted: |h| h.app.active_tab().unwrap().changes.is_empty(),
        _dir: TempDir::new(),
    }
}

const CASES: [fn() -> Case; 4] = [confirmation, refresh, discard, edited_rows];

impl Case {
    fn idle(&mut self, frames: usize) {
        for _ in 0..frames {
            self.h.frame(Vec::new(), NONE);
        }
    }

    fn button(&mut self, pos: Pos2, pressed: bool) {
        let button = PointerButton::Primary;
        let event = Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: NONE,
        };
        self.h.frame(vec![Event::PointerMoved(pos), event], NONE);
    }

    /// Moves the keyboard with Tab to the button that accepts.
    fn focus(&mut self) {
        let at = place(&mut self.h, self.accept);
        for _ in 0..20 {
            let id = self.h.ctx.memory(|m| m.focused());
            let button = id.and_then(|id| self.h.ctx.read_response(id));
            if button.is_some_and(|b| b.rect.contains(at)) {
                return;
            }
            self.h.key(NONE, Key::Tab);
        }
        panic!("Tab never gets to «{}»", self.accept);
    }
}

#[test]
fn keys_on_their_way_accept_no_question() {
    for case in CASES {
        for key in [Key::Tab, Key::ArrowLeft, Key::ArrowRight] {
            for times in 1..=4 {
                let mut case = case();
                case.idle(3);
                for _ in 0..times {
                    case.h.key(NONE, key);
                    case.idle(1);
                }
                case.idle(40);
                case.h.key(NONE, Key::Space);
                let accepted = (case.is_accepted)(&mut case.h);
                assert!(!accepted, "«{}»: {key:?} x{times}", case.accept);
            }
        }
    }
}

#[test]
fn a_click_has_to_begin_when_the_question_has_settled() {
    for new in CASES {
        let mut other = new();
        other.idle(60);
        let at = place(&mut other.h, other.accept);
        for (down, counts) in [(5, false), (30, false), (60, true)] {
            let mut case = new();
            case.idle(down);
            case.button(at, true);
            case.idle(40);
            assert!((case.is_open)(&case.h));
            case.button(at, false);
            let accepted = (case.is_accepted)(&mut case.h);
            assert_eq!(accepted, counts, "«{}», down at {down}", case.accept);
        }
    }
}

#[test]
fn every_question_can_be_accepted_with_the_keyboard_alone() {
    for case in CASES {
        for key in [Key::Space, Key::Enter] {
            let mut case = case();
            case.idle(60);
            case.focus();
            case.h.key(NONE, key);
            assert!((case.is_accepted)(&mut case.h), "«{}» {key:?}", case.accept);
        }
    }
}

#[test]
fn escape_says_no_at_once_and_the_next_key_is_not_lost() {
    let mut case = confirmation();
    case.h.write("SELECT ");
    case.idle(3);
    case.h.key(NONE, Key::Escape);
    assert!(!(case.is_open)(&case.h) && !(case.is_accepted)(&mut case.h));
    case.h.app.focus_editor = true;
    case.idle(1);
    case.h.type_text("1");
    assert_eq!(case.h.sql(), "SELECT 1");
}

/// Everything that was done while the app was stalled arrives together in the next frame.
#[test]
fn what_is_pressed_during_a_stall_accepts_nothing() {
    for new in CASES {
        let mut other = new();
        other.idle(60);
        let at = place(&mut other.h, other.accept);
        for (seen, stall) in [(1, 0.62), (2, 0.62), (2, 5.0), (10, 5.0)] {
            let mut case = new();
            case.idle(seen);
            case.h.time += stall;
            let button = |pressed| Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed,
                modifiers: NONE,
            };
            let click = vec![Event::PointerMoved(at), button(true), button(false)];
            case.h.frame(click, NONE);
            case.idle(1);
            let accepted = (case.is_accepted)(&mut case.h);
            assert!(!accepted, "«{}»: click, {seen}, {stall}", case.accept);
            for key in [Key::Tab, Key::ArrowLeft, Key::ArrowRight] {
                for last in [Key::Space, Key::Enter] {
                    let mut case = new();
                    case.idle(seen);
                    case.h.time += stall;
                    case.h.key(NONE, key);
                    case.idle(1);
                    case.h.key(NONE, last);
                    let accepted = (case.is_accepted)(&mut case.h);
                    let name = case.accept;
                    assert!(!accepted, "«{name}»: {key:?} {last:?}, {seen}, {stall}");
                }
            }
        }
    }
}

/// egui only draws when something happens: the question has to ask for the frames it needs.
#[test]
fn a_question_settles_by_itself_without_touching_anything() {
    for new in CASES {
        let mut case = new();
        let mut waited = 0.0;
        loop {
            let output = case.h.frame(Vec::new(), NONE);
            let delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            if delay > std::time::Duration::from_secs(1) || waited > 3.0 {
                break;
            }
            let delay = delay.as_secs_f64().max(1.0 / 60.0);
            case.h.time += delay - 1.0 / 60.0;
            waited += delay;
        }
        assert!(waited >= 0.5, "«{}» rests after {waited}", case.accept);
        // Much later, the first thing that is done counts.
        case.h.time += 30.0;
        case.focus();
        case.h.key(NONE, Key::Space);
        assert!((case.is_accepted)(&mut case.h), "«{}»", case.accept);
    }
}
