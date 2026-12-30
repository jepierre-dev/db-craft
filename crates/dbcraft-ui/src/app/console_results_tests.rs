//! Where the consoles meet the results: both on the same window, keyboard and database file.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use dbcraft_core::{
    ConnectionConfig, DbValue, ExecutionOutcome, ObjectKind, ObjectPath, ResultSet, TableQuery,
    TxState,
};
use dbcraft_storage::{AppStore, MemorySecretStore, SecretStore, StorageError};
use egui::{
    Event, Key, Modifiers, OutputCommand, PointerButton, Pos2, ViewportCommand, ViewportEvent,
    ViewportId,
};

use super::tests::{key_event, Harness, TempDir};
use crate::app::editing::editor_id;
use crate::state::{CellPos, ConfirmedAction, ParameterKind, QueryTab, RunScope};

const ROWS: usize = 500;

fn rows(h: &Harness) -> &ResultSet {
    match &h.app.active_tab().unwrap().last_result {
        Some(ExecutionOutcome::Rows(rs)) => rs,
        _ => panic!("no rows"),
    }
}

fn tab(h: &mut Harness) -> &mut QueryTab {
    &mut h.app.tabs[h.app.active_tab_idx]
}

fn settle(h: &mut Harness) {
    h.wait_for("terminar", |app| {
        let tab = app.active_tab().unwrap();
        tab.run.is_none() && tab.view.paging.request.is_none()
    });
    assert_eq!(h.app.active_tab().unwrap().last_error, None);
}

fn run(h: &mut Harness, sql: &str) {
    h.write(sql);
    h.app.run_active_tab(RunScope::All);
    if h.app.confirmation.is_some() {
        let action = h.app.confirmation.take().unwrap().action;
        let ctx = h.ctx.clone();
        h.app.run_confirmed(action, &ctx);
    }
    settle(h);
}

/// A console listing a table by pages of 100 rows.
fn listing(store: AppStore, dir: &TempDir) -> Harness {
    let mut h = Harness::new(store);
    let file = dir.0.join("datos.db");
    let config = ConnectionConfig::sqlite_file("datos", file.to_string_lossy());
    h.app.connect_now(config);
    h.wait_for("conexión", |app| app.active_connection.is_some());
    h.wait_for("restauración", |app| {
        app.autosave.restored || app.autosave.saver.is_none()
    });
    run(
        &mut h,
        "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT)",
    );
    run(
        &mut h,
        &format!(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {ROWS}) \
             INSERT INTO items SELECT i, 'visible-' || (i % 5) FROM n"
        ),
    );
    h.app.max_rows = 100;
    let path = ObjectPath::new(ObjectKind::Table, vec!["items".to_string()]);
    h.app.open_table_preview(path);
    settle(&mut h);
    h
}

fn in_memory(dir: &TempDir) -> Harness {
    listing(AppStore::open_in_memory().unwrap(), dir)
}

fn filter(h: &mut Harness, filter: &str) {
    let query = TableQuery {
        filter: filter.to_string(),
        ..h.app.active_tab().unwrap().view.query.clone()
    };
    h.app.request_table_query(query);
}

fn answer(h: &mut Harness, value: &str) {
    let prompt = h.app.parameter_prompt.as_mut().expect("asks for the value");
    prompt.fields[0].1.text = value.to_string();
    h.app.accept_parameters();
    settle(h);
}

fn sort(h: &mut Harness, column: &str) {
    let mut query = h.app.active_tab().unwrap().view.query.clone();
    query.cycle_sort(column, false);
    h.app.request_table_query(query);
}

#[test]
fn a_filter_with_parameters_keeps_its_value_while_sorting_and_paging() {
    let dir = TempDir::new();
    let mut h = in_memory(&dir);
    h.app.max_rows = 30;
    filter(&mut h, "name = :nombre");
    assert!(h.app.active_tab().unwrap().run.is_none(), "asks before");
    answer(&mut h, "visible-3");
    assert_eq!(h.sql(), "SELECT * FROM \"items\" WHERE (name = :nombre);");
    assert_eq!(rows(&h).rows.len(), 30);

    // Another console uses the same name: this one goes on with its own value.
    let entry = h.app.parameter_memory.get_mut("nombre").unwrap();
    entry.text = "visible-1".to_string();
    sort(&mut h, "id");
    sort(&mut h, "id");
    assert!(h.app.parameter_prompt.is_none(), "it is already known");
    settle(&mut h);
    sort(&mut h, "id");
    settle(&mut h);
    assert_eq!(rows(&h).rows.value(0, 0), Some(DbValue::Int(498)));
    assert!(h.sql().ends_with("(name = :nombre) ORDER BY \"id\" DESC;"));
    h.app.read_more(true);
    h.wait_for("leer todo", |app| {
        let result = &app.active_tab().unwrap().last_result;
        matches!(result, Some(ExecutionOutcome::Rows(rs)) if !rs.truncated)
    });
    assert_eq!(rows(&h).rows.len(), ROWS / 5);
    assert_eq!(rows(&h).rows.value(99, 0), Some(DbValue::Int(3)));

    // From the editor it is the same query, so it can still be edited and sorted.
    h.app.focus_editor = true;
    h.frame(Vec::new(), Modifiers::NONE);
    h.key(Modifiers::COMMAND, Key::Enter);
    answer(&mut h, "visible-4");
    let tab = h.app.active_tab().unwrap();
    assert!(tab.view.from_table && tab.source_table.is_some());
    assert_eq!(rows(&h).rows.value(0, 0), Some(DbValue::Int(499)));

    // The same filter again is the way to change the value, and other filters need none.
    filter(&mut h, "name = :nombre");
    answer(&mut h, "it's nobody");
    assert!(rows(&h).rows.is_empty());
    filter(&mut h, "id = 7");
    settle(&mut h);
    assert!(h.app.parameter_prompt.is_none());
    assert_eq!(rows(&h).rows.value(0, 0), Some(DbValue::Int(7)));
    assert_eq!(h.app.active_tab().unwrap().view.values, HashMap::new());
}

#[test]
fn reading_again_and_applying_edits_use_the_values_already_given() {
    let dir = TempDir::new();
    let mut h = in_memory(&dir);
    filter(&mut h, "id > :desde");
    h.app.parameter_prompt.as_mut().unwrap().fields[0].1.kind = ParameterKind::Number;
    answer(&mut h, "100");
    h.app.close_read();
    h.app.run_result_again();
    assert!(h.app.parameter_prompt.is_none());
    settle(&mut h);
    assert_eq!(rows(&h).rows.value(0, 0), Some(DbValue::Int(101)));

    let id = h.app.active_tab().unwrap().id;
    let update = "UPDATE items SET name = 'nuevo' WHERE id = 101;".to_string();
    h.app.apply_row_edits(id, vec![update]);
    h.wait_for("aplicar y releer", |app| {
        let tab = app.active_tab().unwrap();
        let result = &tab.last_result;
        matches!(result, Some(ExecutionOutcome::Rows(rs))
            if rs.rows.value(0, 1) == Some(DbValue::Text("nuevo".to_string())))
    });
    assert!(h.app.parameter_prompt.is_none());
}

#[test]
fn a_reopened_console_keeps_its_transaction_and_its_place() {
    let dir = TempDir::new();
    let mut h = in_memory(&dir);
    h.app.open_new_tab();
    run(&mut h, "SELECT id, random() FROM items");
    assert!(rows(&h).more.is_some());
    h.key(Modifiers::COMMAND, Key::W);
    h.key(Modifiers::COMMAND | Modifiers::SHIFT, Key::T);
    assert_eq!(h.sql(), "SELECT id, random() FROM items");

    run(&mut h, "BEGIN");
    run(&mut h, "DELETE FROM items WHERE id > 250");
    run(&mut h, "SELECT id FROM items");
    assert_eq!(h.app.active_tab().unwrap().tx_state, TxState::InTransaction);
    h.app.read_more(false);
    settle(&mut h);
    assert_eq!(rows(&h).rows.len(), 200);
    run(&mut h, "ROLLBACK");
    run(&mut h, "SELECT count(*) FROM items");
    assert_eq!(h.first_cell(), Some(DbValue::Int(ROWS as i64)));
}

/// Texts sent to the clipboard, giving time to what goes through the background.
fn copied(h: &mut Harness) -> Vec<String> {
    let mut texts = Vec::new();
    for round in 0..40 {
        let events = if round == 0 {
            // What Ctrl+C sends when pressed and when let go of.
            vec![Event::Copy, key_event(Key::C, Modifiers::COMMAND, false)]
        } else {
            Vec::new()
        };
        let output = h.frame(events, Modifiers::NONE);
        for command in output.platform_output.commands {
            if let OutputCommand::CopyText(text) = command {
                texts.push(text);
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    texts
}

fn click(h: &mut Harness, pos: Pos2) {
    h.frame(vec![Event::PointerMoved(pos)], Modifiers::NONE);
    for pressed in [true, false] {
        let event = Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        h.frame(vec![event], Modifiers::NONE);
    }
}

#[test]
fn shortcuts_go_to_whoever_has_the_focus() {
    let dir = TempDir::new();
    let mut h = in_memory(&dir);
    h.write("SELECT 'editor'");
    let focused = |h: &Harness| h.ctx.memory(|m| m.focused());
    let editor = Some(editor_id(h.app.active_tab().unwrap().id));

    // A cell is selected, but the keyboard belongs to the editor.
    let cell = Some(CellPos { row: 1, col: 1 });
    tab(&mut h).selected_cell = cell;
    assert_eq!(focused(&h), editor);
    h.key(Modifiers::COMMAND, Key::A);
    h.frame(Vec::new(), Modifiers::NONE);
    let tab = h.app.active_tab().unwrap();
    assert_eq!(tab.selection, 0..tab.sql.len());
    assert_eq!((tab.selected_cell, tab.view.anchor), (cell, None));
    assert_eq!(copied(&mut h), ["SELECT 'editor'"]);

    // Clicking on the table takes it away from the editor.
    h.app.select_in_active_tab(0..6);
    h.frame(Vec::new(), Modifiers::NONE);
    click(&mut h, Pos2::new(420.0, 600.0));
    assert_eq!(focused(&h), None);
    let clicked = h.app.active_tab().unwrap().selected_cell;
    let CellPos { row, col } = clicked.expect("a cell");
    let value = rows(&h).rows.value(row, col).unwrap().display_compact();
    assert_eq!(copied(&mut h), [value]);
    h.key(Modifiers::COMMAND, Key::A);
    let tab = h.app.active_tab().unwrap();
    assert_eq!(tab.selection, 0..6, "the text is as it was");
    assert!(tab.view.anchor.is_some());
    assert_eq!(h.sql(), "SELECT 'editor'");

    // Ctrl+F always looks in the text. Escape closes one thing at a time.
    h.key(Modifiers::COMMAND, Key::F);
    h.frame(Vec::new(), Modifiers::NONE);
    assert!(h.app.find.open && focused(&h).is_some());
    h.key(Modifiers::NONE, Key::Escape);
    assert!(!h.app.find.open);
    assert!(h.app.active_tab().unwrap().selected_cell.is_some());
    h.frame(Vec::new(), Modifiers::NONE);
    click(&mut h, Pos2::new(420.0, 600.0));
    h.key(Modifiers::NONE, Key::Escape);
    assert_eq!(h.app.active_tab().unwrap().selected_cell, None);
}

#[test]
fn only_one_dialog_is_shown_and_hears_the_keyboard() {
    let dir = TempDir::new();
    let mut h = in_memory(&dir);
    // A draft, a transaction and a question about to run something, all at the same time.
    tab(&mut h).changes.stage_update(0, 1, DbValue::Null);
    h.write("SELECT :valor");
    h.app.run_active_tab(RunScope::All);
    h.frame(Vec::new(), Modifiers::NONE);
    assert!(h.app.parameter_prompt.is_some());

    let close = |h: &mut Harness| {
        let mut input = egui::RawInput::default();
        let viewport = input.viewports.entry(ViewportId::ROOT).or_default();
        viewport.events.push(ViewportEvent::Close);
        h.frame_with(input);
    };
    close(&mut h);
    let confirmation = h.app.confirmation.as_ref().expect("asks once");
    assert!(matches!(confirmation.action, ConfirmedAction::CloseApp));
    // The draft of the table and the text that is not saved, in the same question.
    for reason in ["cambios sin aplicar (1)", "se perderá lo que has escrito"] {
        assert!(confirmation.reasons.iter().any(|r| r.contains(reason)));
    }
    h.frame(Vec::new(), Modifiers::NONE);
    assert!(h.is_visible("confirm_dialog") && !h.is_visible("parameter_dialog"));

    h.pause(1.0);
    // Enter lands on "Cancelar", not on running the query behind.
    h.key(Modifiers::NONE, Key::Enter);
    h.frame(Vec::new(), Modifiers::NONE);
    assert!(h.app.confirmation.is_none() && !tab(&mut h).is_running());
    assert!(h.app.parameter_prompt.is_some(), "back to what it was");
    assert!(h.is_visible("parameter_dialog"));

    close(&mut h);
    h.key(Modifiers::NONE, Key::Escape);
    assert!(h.app.confirmation.is_none() && h.app.parameter_prompt.is_some());
}

/// A credential store that is not there, so consoles are saved as they are.
struct NoVault;

impl SecretStore for NoVault {
    fn set_secret(&self, _: &str, _: &str) -> Result<(), StorageError> {
        Err(StorageError::Secret("no hay llavero".to_string()))
    }
    fn get_secret(&self, _: &str) -> Result<Option<String>, StorageError> {
        Err(StorageError::Secret("no hay llavero".to_string()))
    }
    fn delete_secret(&self, _: &str) -> Result<(), StorageError> {
        Err(StorageError::Secret("no hay llavero".to_string()))
    }
}

/// Everything the program left in its folder of local data.
fn saved_bytes(dir: &TempDir) -> String {
    let mut text = String::new();
    for file in std::fs::read_dir(dir.0.join("app")).unwrap() {
        let path = file.unwrap().path();
        // Windows refuses to read what SQLite has locked, for as long as it is writing.
        let start = Instant::now();
        let bytes = loop {
            match std::fs::read(&path) {
                Ok(bytes) => break bytes,
                Err(err) => assert!(start.elapsed().as_secs() < 5, "{err}"),
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        text.push_str(&String::from_utf8_lossy(&bytes));
    }
    text
}

#[test]
fn neither_results_nor_values_nor_secret_filters_are_saved_with_the_consoles() {
    let vaults: [Arc<dyn SecretStore>; 2] = [Arc::new(MemorySecretStore::new()), Arc::new(NoVault)];
    for (encrypted, vault) in [true, false].into_iter().zip(vaults) {
        let dir = TempDir::new();
        std::fs::create_dir(dir.0.join("app")).unwrap();
        let path = dir.0.join("app").join("db.sqlite");
        let mut h = listing(AppStore::open_at_path(&path, vault).unwrap(), &dir);
        // Typed, but never applied.
        tab(&mut h).view.filter_draft = "name = 'borrador-secreto'".to_string();
        filter(&mut h, "name <> :clave AND name <> :otra");
        let prompt = h.app.parameter_prompt.as_mut().unwrap();
        prompt.fields[1].1.text = "valor-dos".to_string();
        // The history is another thing: it keeps what runs, on purpose.
        h.app.store = None;
        answer(&mut h, "valor-uno");
        let template = "(name <> :clave AND name <> :otra)";
        assert!(h.sql().contains(template));
        saved(&mut h);
        let text = saved_bytes(&dir);
        for private in ["visible-3", "borrador-secreto", "valor-uno", "valor-dos"] {
            assert!(!text.contains(private), "{private}, encrypted: {encrypted}");
        }
        let lost = h.app.text_lost_on_exit();
        assert!(lost.is_empty(), "{lost:?}");
        assert_eq!(text.contains(template), !encrypted, "the console is saved");

        filter(&mut h, "password = 'hunter2-hunter2'");
        h.frame(Vec::new(), Modifiers::NONE);
        assert!(h.sql().contains("hunter2-hunter2"));
        saved(&mut h);
        assert!(!saved_bytes(&dir).contains("hunter2"));
        assert_eq!(h.app.text_lost_on_exit().is_empty(), encrypted);
    }
}

#[test]
fn closing_right_after_typing_a_password_that_cannot_be_saved_asks_first() {
    let commands = |out: &egui::FullOutput| -> Vec<ViewportCommand> {
        let ours = out.viewport_output.get(&ViewportId::ROOT);
        ours.map_or_else(Vec::new, |v| v.commands.clone())
    };
    let close = |h: &mut Harness| {
        let mut input = egui::RawInput::default();
        let viewport = input.viewports.entry(ViewportId::ROOT).or_default();
        viewport.events.push(ViewportEvent::Close);
        commands(&h.frame_with(input))
    };
    let vaults: [Arc<dyn SecretStore>; 2] = [Arc::new(MemorySecretStore::new()), Arc::new(NoVault)];
    for (encrypted, vault) in [true, false].into_iter().zip(vaults) {
        let dir = TempDir::new();
        let store = AppStore::open_at_path(&dir.0.join("db.sqlite"), vault).unwrap();
        let mut h = Harness::new(store);
        h.wait_for("restauración", |app| app.autosave.restored);
        h.write("ALTER ROLE app PASSWORD 'hunter2-hunter2'");
        assert!(
            close(&mut h).contains(&ViewportCommand::CancelClose),
            "it is not known yet"
        );
        assert!(h.app.confirmation.is_none());
        // The window asks to be closed again as soon as it knows.
        let start = Instant::now();
        while !commands(&h.frame(Vec::new(), Modifiers::NONE)).contains(&ViewportCommand::Close) {
            assert!(start.elapsed() < Duration::from_secs(20), "it never closes");
            std::thread::sleep(Duration::from_millis(5));
        }
        let kept_open = close(&mut h).contains(&ViewportCommand::CancelClose);
        assert_eq!(kept_open, !encrypted);
        assert_eq!(h.app.confirmation.is_some(), !encrypted);
    }
}

/// Waits until the background has written the consoles, or has said why it does not.
fn saved(h: &mut Harness) {
    h.wait_for("autoguardado", |app| {
        let debounce = app.autosave.debounce.remaining(Instant::now());
        let answered = app.autosave.unanswered == 0;
        app.autosave.sent.len() == app.tabs.len() && debounce.is_none() && answered
    });
    h.frame(Vec::new(), Modifiers::NONE);
}
