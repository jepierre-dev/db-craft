//! The completion as the user meets it: real frames and keys, background work and SQLite.

use std::time::Duration;

use dbcraft_core::{ObjectKind, ObjectPath};
use egui::{Event, ImeEvent, Key, Modifiers, PointerButton, Pos2};

use super::tests::Harness;
use crate::app::editing::{editor_id, filter_id};
use crate::state::{RunScope, SchemaWatch};
use crate::views::completion_popup::POPUP;

const NONE: Modifiers = Modifiers::NONE;
const CTRL: Modifiers = Modifiers::COMMAND;

/// Connected to a shop, with its schema already read.
fn shop() -> Harness {
    let mut h = Harness::in_memory();
    h.connect();
    h.write(
        "CREATE TABLE orders (id INTEGER PRIMARY KEY, order_date TEXT, total REAL);\n\
         CREATE TABLE order_lines (order_id INTEGER REFERENCES orders(id), amount REAL);",
    );
    h.app.run_active_tab(RunScope::All);
    h.wait_for("tablas", |app| {
        let knows = |w: &SchemaWatch| w.schema.slot.get().model().tables.len() == 2;
        !app.tabs[0].is_running() && app.schema_watch.as_ref().is_some_and(knows)
    });
    h.write("");
    h
}

impl Harness {
    fn labels(&self) -> Vec<&str> {
        let list = self.app.completion.list.as_ref();
        list.map_or(Vec::new(), |l| {
            l.found.items.iter().map(|i| i.label.as_str()).collect()
        })
    }

    fn wait_for_list(&mut self) {
        self.wait_for("lista", |app| app.completion.is_open());
        self.frame(Vec::new(), NONE);
    }

    /// Long enough for a list to have opened if it was going to.
    fn no_list(&mut self) {
        for _ in 0..30 {
            std::thread::sleep(Duration::from_millis(5));
            self.frame(Vec::new(), NONE);
        }
        assert_eq!(self.labels(), Vec::<&str>::new());
    }

    /// Waits until nothing is on its way, so the list is that of the text.
    fn settle(&mut self) {
        for _ in 0..30 {
            std::thread::sleep(Duration::from_millis(5));
            self.frame(Vec::new(), NONE);
        }
    }

    fn has_keyboard(&self) -> bool {
        let id = editor_id(self.app.active_tab().unwrap().id);
        self.ctx.memory(|m| m.has_focus(id))
    }
}

fn press(key: Key) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: NONE,
    }
}

#[test]
fn typing_opens_the_list_and_tab_accepts_in_one_undo_step() {
    let mut h = shop();
    h.write("SELECT * FROM ");
    h.type_text("ord");
    h.wait_for_list();
    assert!(h.is_visible(POPUP));
    assert_eq!(h.labels()[..2], ["order_lines", "orders"]);
    h.key(NONE, Key::ArrowDown);
    h.key(NONE, Key::Tab);
    assert_eq!(h.sql(), "SELECT * FROM orders");
    assert!(h.has_keyboard());
    h.no_list();
    h.key(CTRL, Key::Z);
    assert_eq!(h.sql(), "SELECT * FROM ord");
    h.key(CTRL, Key::Y);
    assert_eq!(h.sql(), "SELECT * FROM orders");
    h.type_text(" x");
    assert_eq!(h.sql(), "SELECT * FROM orders x", "the cursor is after it");
}

#[test]
fn keys_are_only_taken_while_the_list_is_open() {
    let mut h = shop();
    h.write("a");
    h.key(NONE, Key::Enter);
    h.key(NONE, Key::Tab);
    assert_eq!(h.sql(), "a\n\t");
    h.write("SELECT * FROM ");
    h.type_text("o");
    h.wait_for_list();
    h.key(NONE, Key::Escape);
    assert!(!h.app.completion.is_open());
    assert!(h.has_keyboard(), "Escape only closes the list");
    h.type_text("r");
    h.no_list();
    h.key(NONE, Key::Enter);
    assert_eq!(h.sql(), "SELECT * FROM or\n");
}

#[test]
fn control_enter_runs_and_does_not_accept() {
    let mut h = shop();
    h.write("SELECT * FROM ord");
    h.key(CTRL, Key::Space);
    h.wait_for_list();
    h.key(CTRL, Key::Enter);
    assert!(!h.app.completion.is_open());
    h.wait_for("error", |app| app.tabs[0].last_error.is_some());
    assert_eq!(h.sql(), "SELECT * FROM ord");
}

#[test]
fn enter_right_after_a_letter_waits_for_the_list_of_that_text() {
    let mut h = shop();
    h.write("SELECT * FROM ");
    h.type_text("o");
    h.wait_for_list();
    // In the same frame, as after a slow one.
    let events = vec![Event::Text("r".into()), press(Key::Enter)];
    h.frame(events, NONE);
    h.settle();
    assert_eq!(h.sql(), "SELECT * FROM order_lines");

    // With nothing to accept, the key does what it always does.
    h.write("SELECT * FROM ");
    h.type_text("o");
    h.wait_for_list();
    h.frame(vec![Event::Text("zz".into()), press(Key::Enter)], NONE);
    h.settle();
    assert_eq!(h.sql(), "SELECT * FROM ozz\n");

    // And what is typed after it stays after it.
    h.write("SELECT * FROM ");
    h.type_text("o");
    h.wait_for_list();
    h.frame(vec![Event::Text("zz".into()), press(Key::Enter)], NONE);
    h.type_text("x");
    h.settle();
    assert_eq!(h.sql(), "SELECT * FROM ozz\nx");
}

#[test]
fn arrows_held_down_repeat() {
    let mut h = shop();
    h.write("");
    h.key(CTRL, Key::Space);
    h.wait_for_list();
    for _ in 0..12 {
        let mut event = press(Key::ArrowDown);
        if let Event::Key { repeat, .. } = &mut event {
            *repeat = true;
        }
        h.frame(vec![event], NONE);
    }
    let list = h.app.completion.list.as_ref().unwrap();
    assert_eq!(list.selected, Some(12));
}

#[test]
fn a_character_halfway_neither_opens_nor_accepts() {
    let mut h = shop();
    h.write("SELECT * FROM ");
    h.type_text("o");
    h.wait_for_list();
    // The dead key of an accent, and then the letter with it.
    h.frame(vec![press(Key::Quote)], NONE);
    assert!(!h.app.completion.is_open());
    h.no_list();
    h.frame(vec![press(Key::A), Event::Text("á".into())], NONE);
    assert_eq!(h.sql(), "SELECT * FROM oá");

    h.write("SELECT * FROM ");
    h.type_text("o");
    h.wait_for_list();
    let ime = |event| vec![Event::Ime(event)];
    h.frame(ime(ImeEvent::Enabled), NONE);
    h.frame(ime(ImeEvent::Preedit("r".into())), NONE);
    h.no_list();
    h.frame(ime(ImeEvent::Commit("rd".into())), NONE);
    h.wait_for_list();
    assert_eq!(h.sql(), "SELECT * FROM ord");
}

#[test]
fn whatever_moves_the_cursor_away_closes_it() {
    let mut h = shop();
    let open = |h: &mut Harness| {
        h.write("SELECT * FROM ");
        h.type_text("o");
        h.wait_for_list();
    };
    for key in [Key::ArrowLeft, Key::Home] {
        open(&mut h);
        h.key(NONE, key);
        assert!(!h.app.completion.is_open(), "{key:?}");
    }
    open(&mut h);
    h.key(CTRL, Key::Z);
    assert!(!h.app.completion.is_open());
    open(&mut h);
    h.frame(vec![Event::Paste("rders".into())], NONE);
    h.no_list();
    open(&mut h);
    h.app.open_new_tab();
    h.no_list();
    open(&mut h);
    h.app.open_command_palette();
    h.no_list();
    h.key(NONE, Key::Escape);
}

#[test]
fn the_find_bar_goes_first() {
    let mut h = shop();
    h.write("SELECT * FROM ");
    h.type_text("o");
    h.wait_for_list();
    h.key(CTRL, Key::F);
    h.frame(Vec::new(), NONE);
    assert!(h.app.find.open && !h.app.completion.is_open());
    h.type_text("or");
    h.no_list();
    // Writing again with the bar open: Escape closes the bar.
    let end = h.sql().len();
    h.app.select_in_active_tab(end..end);
    h.app.focus_active_editor();
    h.frame(Vec::new(), NONE);
    h.type_text("r");
    h.wait_for_list();
    h.key(NONE, Key::Escape);
    assert!(!h.app.find.open);
}

#[test]
fn a_click_on_a_row_accepts_it_and_keeps_writing() {
    let mut h = shop();
    h.write("SELECT * FROM ");
    h.type_text("ord");
    h.wait_for_list();
    let area = h.app.completion.area.unwrap();
    let at = Pos2::new(area.left() + 60.0, area.top() + 4.0 + 22.0 + 11.0);
    let button = |pressed| Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: NONE,
    };
    h.frame(vec![Event::PointerMoved(at)], NONE);
    h.frame(vec![button(true)], NONE);
    assert!(h.app.completion.is_open());
    h.frame(vec![button(false)], NONE);
    h.frame(Vec::new(), NONE);
    assert_eq!(h.sql(), "SELECT * FROM orders");
    h.type_text(";");
    assert_eq!(h.sql(), "SELECT * FROM orders;");
}

#[test]
fn an_alias_goes_on_with_its_columns() {
    let mut h = shop();
    h.write("SELECT  FROM orders zed");
    h.app.select_in_active_tab(7..7);
    h.frame(Vec::new(), NONE);
    h.type_text("ze");
    h.wait_for_list();
    h.key(NONE, Key::Tab);
    assert_eq!(h.sql(), "SELECT zed. FROM orders zed");
    h.wait_for_list();
    assert!(h.labels().contains(&"order_date"), "{:?}", h.labels());
}

#[test]
fn the_preference_is_remembered_and_leaves_control_space() {
    let mut h = shop();
    h.app.toggle_automatic_completion();
    let stored = h.app.store.as_ref().unwrap();
    let value = stored.get_setting(super::completion::AUTOMATIC).unwrap();
    assert_eq!(value.as_deref(), Some("false"));
    h.write("SELECT * FROM ");
    h.type_text("ord");
    h.no_list();
    h.key(CTRL, Key::Space);
    h.wait_for_list();
    assert_eq!(h.sql(), "SELECT * FROM ord", "no space is written");
}

#[test]
fn the_filter_of_a_result_proposes_the_columns_of_its_table() {
    let mut h = shop();
    let path = ObjectPath::new(ObjectKind::Table, vec!["main".into(), "orders".into()]);
    h.app.open_table_preview(path);
    h.wait_for("tabla", |app| {
        app.active_tab().unwrap().last_result.is_some()
    });
    let tab = h.app.active_tab().unwrap().id;
    h.frame(Vec::new(), NONE);
    h.ctx.memory_mut(|m| m.request_focus(filter_id(tab)));
    h.frame(Vec::new(), NONE);
    h.type_text("ord");
    h.wait_for_list();
    assert_eq!(h.labels()[0], "order_date");
    h.key(NONE, Key::Enter);
    let draft = |h: &Harness| h.app.active_tab().unwrap().view.filter_draft.clone();
    assert_eq!(draft(&h), "order_date");
    assert!(!h.app.active_tab().unwrap().is_running(), "not applied yet");
    h.type_text(" is null");
    h.key(NONE, Key::Escape);
    h.ctx.memory_mut(|m| m.request_focus(filter_id(tab)));
    h.frame(Vec::new(), NONE);
    h.key(NONE, Key::Enter);
    h.wait_for("filtro", |app| {
        app.active_tab().unwrap().view.query.filter == "order_date is null"
    });
}

#[test]
fn it_goes_on_with_the_last_schema_after_disconnecting() {
    let mut h = shop();
    h.app.disconnect_now();
    h.wait_for("desconexión", |app| app.active_connection.is_none());
    h.write("SELECT * FROM ");
    h.type_text("ord");
    h.wait_for_list();
    assert!(h.labels().contains(&"orders"));
    let id = h.app.schema_watch.as_ref().unwrap().connection;
    h.app.delete_connection_now(id);
    assert!(h.app.schema_watch.is_none());
}
