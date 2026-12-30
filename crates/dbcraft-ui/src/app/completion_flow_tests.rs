//! The completion as the user meets it: real frames and keys, background work and SQLite.

use std::time::{Duration, Instant};

use dbcraft_core::{ConnectionConfig, ObjectKind, ObjectPath};
use egui::{Event, ImeEvent, Key, Modifiers, PointerButton, Pos2};

use super::tests::{key_event, Harness};
use crate::app::editing::{editor_id, filter_id};
use crate::state::{RunScope, SchemaWatch};
use crate::views::completion_popup::POPUP;

const NONE: Modifiers = Modifiers::NONE;
/// As it arrives anywhere but on a Mac.
const CTRL: Modifiers = Modifiers {
    ctrl: true,
    command: true,
    ..Modifiers::NONE
};

/// Connected to a shop, with its schema already read.
pub(super) fn shop() -> Harness {
    let mut h = Harness::in_memory();
    h.connect();
    h.write(
        "CREATE TABLE orders (id INTEGER PRIMARY KEY, order_date TEXT, total REAL);\n\
         CREATE TABLE order_lines (order_id INTEGER REFERENCES orders(id), amount REAL);",
    );
    h.app.run_active_tab(RunScope::All);
    h.wait_for("tablas", |app| {
        let knows = |w: &SchemaWatch| w.index.get().model().tables.len() == 2;
        !app.tabs[0].is_running() && app.schema_watch.as_ref().is_some_and(knows)
    });
    h.write("");
    h
}

impl Harness {
    pub(super) fn labels(&self) -> Vec<&str> {
        let list = self.app.completion.list.as_ref();
        list.map_or(Vec::new(), |l| {
            l.found.items.iter().map(|i| i.label.as_str()).collect()
        })
    }

    pub(super) fn wait_for_list(&mut self) {
        self.wait_for("lista", |app| app.completion.is_open());
        self.frame(Vec::new(), NONE);
    }

    /// Long enough for a list to have opened if it was going to.
    pub(super) fn no_list(&mut self) {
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

/// Something typed and a key right after, all in one frame.
fn then(text: &str, key: Key) -> Vec<Event> {
    vec![
        Event::Text(text.into()),
        key_event(key, NONE, true),
        key_event(key, NONE, false),
    ]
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
    h.frame(then("r", Key::Enter), NONE);
    h.settle();
    assert_eq!(h.sql(), "SELECT * FROM order_lines");

    // With nothing to accept, the key does what it always does.
    h.write("SELECT * FROM ");
    h.type_text("o");
    h.wait_for_list();
    h.frame(then("zz", Key::Enter), NONE);
    h.settle();
    assert_eq!(h.sql(), "SELECT * FROM ozz\n");

    // And what is typed after it stays after it.
    h.write("SELECT * FROM ");
    h.type_text("o");
    h.wait_for_list();
    h.frame(then("zz", Key::Enter), NONE);
    h.type_text("x");
    h.settle();
    assert_eq!(h.sql(), "SELECT * FROM ozz\nx");
}

#[test]
fn it_waits_for_the_editor_to_scroll_to_the_cursor() {
    let mut h = shop();
    let filler = "SELECT 1;\n".repeat(300);
    h.write(&format!("{filler}SELECT * FROM ;\n{filler}"));
    let at = filler.len() + "SELECT * FROM ".len();
    h.app.select_in_active_tab(at..at);
    h.type_text("ord");
    h.wait_for_list();
    // Not on screen yet, or just drawn: either way it ends up there.
    h.settle();
    assert!(h.is_visible(POPUP) && h.app.completion.area.is_some());
    h.key(NONE, Key::Tab);
    assert!(h.sql().contains("SELECT * FROM order_lines;"));
}

#[test]
fn arrows_held_down_repeat() {
    let mut h = shop();
    h.write("");
    h.key(CTRL, Key::Space);
    h.wait_for_list();
    for _ in 0..12 {
        h.press(NONE, Key::ArrowDown);
    }
    let list = h.app.completion.list.as_ref().unwrap();
    assert_eq!(list.selected, Some(12));
}

#[test]
fn a_key_held_after_accepting_does_nothing_more() {
    for key in [Key::Enter, Key::Tab] {
        let mut h = shop();
        h.write("SELECT * FROM ");
        h.type_text("ord");
        h.wait_for_list();
        for _ in 0..5 {
            h.press(NONE, key);
        }
        assert_eq!(h.sql(), "SELECT * FROM order_lines");
        h.release(key);
        h.key(NONE, key);
        let end = if key == Key::Enter { "\n" } else { "\t" };
        assert_eq!(h.sql(), format!("SELECT * FROM order_lines{end}"));
        // Without a list, it writes for as long as it is held.
        h.press(NONE, key);
        h.press(NONE, key);
        assert_eq!(
            h.sql(),
            format!("SELECT * FROM order_lines{}", end.repeat(3))
        );
    }
}

#[test]
fn a_character_halfway_neither_opens_nor_accepts() {
    let mut h = shop();
    h.write("SELECT * FROM ");
    h.type_text("o");
    h.wait_for_list();
    // The dead key of an accent, and then the letter with it.
    h.key(NONE, Key::Quote);
    assert!(!h.app.completion.is_open());
    h.no_list();
    let letter = vec![
        key_event(Key::A, NONE, true),
        Event::Text("á".into()),
        key_event(Key::A, NONE, false),
    ];
    h.frame(letter, NONE);
    assert_eq!(h.sql(), "SELECT * FROM oá");

    h.write("SELECT * FROM ");
    h.type_text("o");
    h.wait_for_list();
    let ime = |event| vec![Event::Ime(event)];
    let preedit = ImeEvent::Preedit {
        text: "r".into(),
        active_range_chars: None,
    };
    h.frame(ime(preedit), NONE);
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
    // A double click: the second one does not move the cursor behind the list.
    h.frame(vec![button(true)], NONE);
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
    h.wait_for("borrar", |app| !app.is_being_deleted(id));
    assert!(h.app.schema_watch.is_none());
}

#[test]
#[ignore = "needs DBCRAFT_TEST_PG_URL"]
fn postgres_proposes_from_the_search_path_of_each_console() {
    let _turn = crate::app::postgres_turn::Turn::take();
    let mut h = Harness::in_memory();
    let mut config = ConnectionConfig::postgres("live", "", 0, "", "", None);
    config.url = Some(std::env::var("DBCRAFT_TEST_PG_URL").expect("DBCRAFT_TEST_PG_URL"));
    config.move_url_password_to_secret();
    h.app.connect_to_saved(config);
    h.wait_for("conexión", |app| app.active_connection.is_some());
    let run = |h: &mut Harness, sql: &str| {
        h.write(sql);
        let id = h.app.active_tab().unwrap().id;
        h.app.start_statements(id, vec![sql.to_string()], None);
        h.wait_for(sql, |app| !app.active_tab().unwrap().is_running());
        assert_eq!(h.app.active_tab().unwrap().last_error, None, "{sql}");
    };
    let what_it_inserts = |h: &mut Harness| {
        h.settle();
        h.write("SELECT * FROM dbcraft_ui_th");
        h.key(CTRL, Key::Space);
        h.wait_for_list();
        let items = &h.app.completion.list.as_ref().unwrap().found.items;
        items[0].insert.clone()
    };
    run(&mut h, "CREATE SCHEMA dbc_test_ui");
    run(
        &mut h,
        "CREATE TABLE dbc_test_ui.dbcraft_ui_things (id int)",
    );
    h.wait_for("esquema", |app| {
        let index = app.schema_watch.as_ref().unwrap().index.get();
        let mut tables = index.model().tables.iter();
        tables.any(|t| t.name.name == "dbcraft_ui_things")
    });
    let qualified = "dbc_test_ui.dbcraft_ui_things";
    assert_eq!(what_it_inserts(&mut h), qualified);
    run(&mut h, "BEGIN");
    run(&mut h, "SET LOCAL search_path = dbc_test_ui");
    assert_eq!(what_it_inserts(&mut h), "dbcraft_ui_things");
    h.app.open_new_tab();
    assert_eq!(what_it_inserts(&mut h), qualified, "another session");
    h.app.activate_tab(0);
    run(&mut h, "ROLLBACK");
    assert_eq!(what_it_inserts(&mut h), qualified);

    // A failed transaction takes it back too, although its COMMIT is told as an error.
    run(&mut h, "BEGIN");
    run(&mut h, "SET search_path = dbc_test_ui");
    assert_eq!(what_it_inserts(&mut h), "dbcraft_ui_things");
    for sql in ["SELECT 1 / 0", "COMMIT"] {
        let id = h.app.active_tab().unwrap().id;
        h.app.start_statements(id, vec![sql.to_string()], None);
        h.wait_for(sql, |app| !app.active_tab().unwrap().is_running());
        assert!(h.app.active_tab().unwrap().last_error.is_some(), "{sql}");
    }
    assert_eq!(what_it_inserts(&mut h), qualified);
}

/// Time that writing takes from the interface with the suggestions off and on, for decisions and
/// not for CI: `cargo test --release -p dbcraft-ui cost_per_letter -- --ignored --nocapture`
#[test]
#[ignore = "measurement"]
fn cost_per_letter() {
    crate::full_speed::ask_for_full_speed();
    let letters = 16;
    let ms = |times: &mut Vec<Duration>| {
        times.sort();
        let at = |p: usize| times[(times.len() - 1) * p / 100].as_secs_f64() * 1000.0;
        format!("{:.2} / {:.2}", at(50), at(95))
    };
    println!("p50 / p95 en ms, {letters} letras a ritmo de persona");
    println!(
        "| KB | Sugerencias | Cuadro de la letra | Peor cuadro siguiente | Hasta ver la lista |"
    );
    println!("|---|---|---|---|---|");
    for kb in [2, 28, 90, 284, 1_400] {
        let mut h = shop();
        let line = "SELECT id, total FROM orders WHERE total > 10 -- importe\nORDER BY id;\n";
        let filler = line.repeat(kb * 1024 / 2 / line.len());
        for automatic in [false, true] {
            h.app.completion.automatic = automatic;
            let (mut typing, mut after, mut seen) = (Vec::new(), Vec::new(), Vec::new());
            for i in 0..letters {
                if i % 4 == 0 {
                    h.write(&format!("{filler}SELECT * FROM ;\n{filler}"));
                    let at = filler.len() + "SELECT * FROM ".len();
                    h.app.select_in_active_tab(at..at);
                    h.frame(Vec::new(), NONE);
                }
                let letter = ["o", "r", "d", "e"][i % 4];
                let start = Instant::now();
                h.frame(vec![Event::Text(letter.into())], NONE);
                typing.push(start.elapsed());
                let (mut worst, mut shown) = (Duration::ZERO, None);
                let typed = Instant::now();
                while typed.elapsed() < Duration::from_millis(130) || shown.is_none() == automatic {
                    assert!(typed.elapsed().as_secs() < 5, "{kb} KB, letra {i}");
                    let frame = Instant::now();
                    h.frame(Vec::new(), NONE);
                    worst = worst.max(frame.elapsed());
                    if shown.is_none() && h.app.completion.is_up_to_date() {
                        shown = Some(start.elapsed());
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                after.push(worst);
                seen.extend(shown);
            }
            let name = if automatic { "sí" } else { "no" };
            let seen = if automatic {
                ms(&mut seen)
            } else {
                "—".into()
            };
            let (typing, after) = (ms(&mut typing), ms(&mut after));
            println!("| {kb} | {name} | {typing} | {after} | {seen} |");
        }
    }
}
