//! Drives the whole app without a window: real frames, keyboard, background threads and SQLite.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use dbcraft_core::{
    ConnectionConfig, DbValue, DriverRegistry, EngineKind, ExecutionOutcome, RowPool,
};
use dbcraft_postgres::PostgresDriver;
use dbcraft_sqlite::SqliteDriver;
use dbcraft_storage::{AppStore, MemorySecretStore};
use eframe::App;
use egui::{
    Event, Key, Modifiers, OutputCommand, PointerButton, Pos2, Rect, Shape, Vec2, ViewportEvent,
    ViewportId,
};
use uuid::Uuid;

use super::DbCraftApp;
use crate::app::editing::editor_id;
use crate::state::large_text::LARGE_TEXT_BYTES;
use crate::state::text_edit::Edited;
use crate::state::write_reading::LONGEST_FRAME;
use crate::state::{ParameterKind, RunScope};
use crate::test_frames::{draw_app, with_modifiers};
use crate::theme::sql_highlight::highlight_sql;

pub(super) struct Harness {
    pub ctx: egui::Context,
    pub app: DbCraftApp,
    pub screen: Vec2,
    pub time: f64,
}

impl Harness {
    pub fn new(store: AppStore) -> Self {
        Self::with_context(crate::test_frames::context(), store)
    }

    pub fn with_context(ctx: egui::Context, store: AppStore) -> Self {
        let mut registry = DriverRegistry::new();
        registry.register(SqliteDriver::new());
        registry.register(PostgresDriver::new());
        Self::build(ctx, store, registry)
    }

    pub fn with_drivers(store: AppStore, registry: DriverRegistry) -> Self {
        Self::build(crate::test_frames::context(), store, registry)
    }

    fn build(ctx: egui::Context, store: AppStore, registry: DriverRegistry) -> Self {
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let app = DbCraftApp::new(&cc, registry, Ok(store), RowPool::new(usize::MAX, None));
        let mut harness = Self {
            ctx,
            app,
            screen: Vec2::new(1280.0, 800.0),
            time: 0.0,
        };
        harness.frame(Vec::new(), Modifiers::NONE);
        harness
    }

    pub fn in_memory() -> Self {
        Self::new(AppStore::open_in_memory().unwrap())
    }

    pub fn frame(&mut self, events: Vec<Event>, modifiers: Modifiers) -> egui::FullOutput {
        self.frame_with(egui::RawInput {
            events: with_modifiers(modifiers, events),
            ..egui::RawInput::default()
        })
    }

    pub fn frame_with(&mut self, input: egui::RawInput) -> egui::FullOutput {
        self.time += 1.0 / 60.0;
        let mut input = egui::RawInput {
            screen_rect: input
                .screen_rect
                .or_else(|| Some(Rect::from_min_size(Pos2::ZERO, self.screen))),
            time: Some(self.time),
            focused: true,
            ..input
        };
        self.app.raw_input_hook(&self.ctx, &mut input);
        draw_app(&self.ctx, &mut self.app, input)
    }

    /// Texts of a new frame, with the center of each one.
    pub fn texts(&mut self) -> Vec<(String, Pos2)> {
        fn collect(shape: &Shape, found: &mut Vec<(String, Pos2)>) {
            match shape {
                Shape::Text(text) => {
                    let center = text.visual_bounding_rect().center();
                    found.push((text.galley.text().to_string(), center));
                }
                Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, found)),
                _ => {}
            }
        }
        // The first one lays out what is new and the second one paints it.
        self.frame(Vec::new(), Modifiers::NONE);
        let output = self.frame(Vec::new(), Modifiers::NONE);
        let mut found = Vec::new();
        let shapes = output.shapes.iter();
        shapes.for_each(|s| collect(&s.shape, &mut found));
        found
    }

    pub fn sees(&mut self, text: &str) -> bool {
        self.texts().iter().any(|(t, _)| t.contains(text))
    }

    /// Where the last control with exactly this text is: a dialog is painted after the rest.
    pub fn place(&mut self, text: &str) -> Pos2 {
        let texts = self.texts();
        let found = texts.iter().rfind(|(t, _)| t == text);
        found
            .unwrap_or_else(|| panic!("no «{text}» in {texts:?}"))
            .1
    }

    pub fn click_at(&mut self, pos: Pos2) -> Vec<OutputCommand> {
        self.frame(vec![Event::PointerMoved(pos)], Modifiers::NONE);
        let mut commands = Vec::new();
        for pressed in [true, false] {
            let event = Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            let output = self.frame(vec![event], Modifiers::NONE);
            commands.extend(output.platform_output.commands);
        }
        commands
    }

    pub fn click(&mut self, text: &str) -> Vec<OutputCommand> {
        // Two different clicks, not a double one.
        self.pause(1.0);
        let pos = self.place(text);
        self.click_at(pos)
    }

    /// As when the user closes the window. The answer is in the commands of the output.
    pub fn close_window(&mut self) -> egui::FullOutput {
        let mut input = egui::RawInput::default();
        let viewport = input.viewports.entry(ViewportId::ROOT).or_default();
        viewport.events.push(ViewportEvent::Close);
        self.frame_with(input)
    }

    /// Whether the dialog with that name was drawn in the last frame.
    pub fn is_visible(&self, dialog: &str) -> bool {
        let id = egui::Id::unique(dialog);
        let layers = self.ctx.memory(|m| m.areas().visible_layer_ids());
        layers.iter().any(|layer| layer.id == id)
    }

    /// Presses a key and lets it go.
    pub fn key(&mut self, modifiers: Modifiers, key: Key) {
        let events = vec![
            key_event(key, modifiers, true),
            key_event(key, modifiers, false),
        ];
        self.frame(events, modifiers);
    }

    /// Presses a key without letting it go. Again, it is what the system sends while it is held.
    pub fn press(&mut self, modifiers: Modifiers, key: Key) {
        self.frame(vec![key_event(key, modifiers, true)], modifiers);
    }

    pub fn release(&mut self, key: Key) {
        self.frame(
            vec![key_event(key, Modifiers::NONE, false)],
            Modifiers::NONE,
        );
    }

    /// Lets time pass, for what depends on the clock of the interface.
    pub fn pause(&mut self, seconds: f64) {
        // What is asked and what is read only count the time of their frames.
        let mut left = seconds;
        while left > LONGEST_FRAME && self.app.question_open() {
            // The frame adds its own.
            self.time += LONGEST_FRAME - 1.0 / 60.0;
            left -= LONGEST_FRAME;
            self.frame(Vec::new(), Modifiers::NONE);
        }
        self.time += left;
        self.frame(Vec::new(), Modifiers::NONE);
    }

    pub fn type_text(&mut self, text: &str) {
        for c in text.chars() {
            self.frame(vec![Event::Text(c.to_string())], Modifiers::NONE);
        }
    }

    /// Leaves the text in the active console with the cursor at the end of it.
    pub fn write(&mut self, sql: &str) {
        let tab = &mut self.app.tabs[self.app.active_tab_idx];
        tab.sql = sql.to_string();
        tab.touch();
        let end = sql.len();
        self.app.select_in_active_tab(end..end);
        self.app.focus_editor = true;
        self.frame(Vec::new(), Modifiers::NONE);
        self.frame(Vec::new(), Modifiers::NONE);
    }

    pub fn sql(&self) -> &str {
        &self.app.active_tab().unwrap().sql
    }

    /// Draws frames until the background work gives the expected result.
    pub fn wait_for(&mut self, what: &str, done: impl Fn(&DbCraftApp) -> bool) {
        let start = Instant::now();
        while !done(&self.app) {
            assert!(start.elapsed() < Duration::from_secs(20), "{what}");
            std::thread::sleep(Duration::from_millis(5));
            self.frame(Vec::new(), Modifiers::NONE);
        }
    }

    pub fn connect(&mut self) {
        self.app
            .connect_to_saved(ConnectionConfig::sqlite_memory("memoria"));
        self.wait_for("conexión", |app| app.active_connection.is_some());
    }

    pub fn first_cell(&self) -> Option<DbValue> {
        match self.app.active_tab()?.last_result.as_ref()? {
            ExecutionOutcome::Rows(rs) => rs.rows.value(0, 0),
            ExecutionOutcome::Affected { .. } => None,
        }
    }
}

pub(super) fn key_event(key: Key, modifiers: Modifiers, pressed: bool) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed,
        // As the window sends it: whoever receives it has to find out.
        repeat: false,
        modifiers,
    }
}

pub(super) struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("dbcraft-app-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        // The threads of the window may still be closing the database.
        for _ in 0..100 {
            if std::fs::remove_dir_all(&self.0).is_ok() || !self.0.exists() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}

#[test]
fn typing_pairs_quotes_and_undo_returns_to_the_start() {
    let mut h = Harness::in_memory();
    h.write("SELECT ");
    h.type_text("count('a')");
    assert_eq!(h.sql(), "SELECT count('a')");
    h.key(Modifiers::COMMAND, Key::D);
    assert_eq!(h.sql(), "SELECT count('a')\nSELECT count('a')");
    h.key(Modifiers::ALT | Modifiers::SHIFT, Key::ArrowUp);
    h.key(Modifiers::COMMAND, Key::Slash);
    assert_eq!(h.sql(), "-- SELECT count('a')\nSELECT count('a')");
    for _ in 0..40 {
        h.key(Modifiers::COMMAND, Key::Z);
    }
    assert!("SELECT ".starts_with(h.sql()) || h.sql().contains("Bienvenido"));
}

#[test]
fn searching_selects_and_replacing_all_is_one_undo_step() {
    let mut h = Harness::in_memory();
    h.write("uno dos uno");
    h.key(Modifiers::COMMAND, Key::R);
    h.frame(Vec::new(), Modifiers::NONE);
    h.type_text("uno");
    assert_eq!(h.app.find.matches().len(), 2);
    h.key(Modifiers::NONE, Key::Enter);
    assert!(h
        .app
        .find
        .current(&h.app.active_tab().unwrap().selection)
        .is_some());
    assert_eq!(h.sql(), "uno dos uno", "Enter must not reach the editor");

    h.app.find.replacement = "x".to_string();
    let edited = h.app.find.replace_all(h.sql());
    h.app.edit_active_tab(edited);
    h.key(Modifiers::NONE, Key::Escape);
    h.frame(Vec::new(), Modifiers::NONE);
    assert!(!h.app.find.open);
    assert_eq!(h.sql(), "x dos x");
    h.key(Modifiers::COMMAND, Key::Z);
    assert_eq!(h.sql(), "uno dos uno");
}

#[test]
fn what_the_engine_does_not_take_for_a_comment_is_asked_about() {
    let mut h = Harness::in_memory();
    h.connect();
    for sql in [
        "WITH x AS (SELECT 1) /* /* */ DELETE FROM t -- */",
        "WITH [a'b] AS (SELECT 1) DELETE FROM t --'",
        "SELECT 1 /* /* */; DROP TABLE t -- */",
    ] {
        h.write(sql);
        h.app.run_active_tab(RunScope::All);
        assert!(h.app.confirmation.take().is_some(), "{sql}");
        assert!(!h.app.tabs[0].is_running());
    }
    // For SQLite a carriage return does not end the comment.
    h.write("SELECT 1 -- a\r; DROP TABLE t");
    h.app.run_active_tab(RunScope::All);
    assert!(h.app.confirmation.is_none());
}

#[test]
fn parameters_are_asked_and_the_risk_is_assessed_over_the_final_sql() {
    let mut h = Harness::in_memory();
    h.connect();
    h.write("SELECT :valor || '::x' AS v");
    h.key(Modifiers::COMMAND, Key::Enter);
    let prompt = h.app.parameter_prompt.as_mut().expect("asks for the value");
    prompt.fields[0].1.text = "it's :otro".to_string();
    h.frame(Vec::new(), Modifiers::NONE);
    h.key(Modifiers::NONE, Key::Enter);
    h.wait_for("resultado", |app| app.tabs[0].last_result.is_some());
    assert_eq!(
        h.first_cell(),
        Some(DbValue::Text("it's :otro::x".to_string()))
    );

    h.write("UPDATE t SET a = :valor");
    h.app.run_active_tab(RunScope::Current);
    let prompt = h.app.parameter_prompt.as_mut().unwrap();
    assert_eq!(prompt.fields[0].1.text, "it's :otro", "remembered");
    prompt.fields[0].1.kind = ParameterKind::Number;
    h.app.accept_parameters();
    let prompt = h.app.parameter_prompt.as_mut().expect("not a number");
    prompt.fields[0].1.text = "-5".to_string();
    h.app.accept_parameters();
    let confirmation = h.app.confirmation.as_ref().expect("UPDATE without WHERE");
    assert_eq!(confirmation.sql.as_deref(), Some("UPDATE t SET a = (-5);"));
    assert!(!h.app.tabs[0].is_running());
}

#[test]
fn consoles_come_back_after_a_kill_without_connecting_or_running() {
    let dir = TempDir::new();
    let vault = Arc::new(MemorySecretStore::new());
    let open = || AppStore::open_at_path(&dir.0.join("db.sqlite"), vault.clone()).unwrap();

    let mut h = Harness::new(open());
    h.connect();
    h.wait_for("restauración", |app| app.autosave.restored);
    h.write("CREATE TABLE no_debe_ejecutarse (a int);");
    h.app.open_new_tab();
    h.write("SELECT 'segunda ñ'");
    h.wait_for("autoguardado", |app| {
        app.autosave.sent.len() == 2 && app.autosave.debounce.remaining(Instant::now()).is_none()
    });
    std::thread::sleep(Duration::from_millis(300));
    // Never dropped: no exit code runs, as when the process is killed.
    std::mem::forget(h);

    let mut h = Harness::new(open());
    h.wait_for("restauración", |app| app.tabs.len() == 2);
    assert_eq!(h.sql(), "SELECT 'segunda ñ'");
    assert_eq!(
        h.app.tabs[0].sql,
        "CREATE TABLE no_debe_ejecutarse (a int);"
    );
    assert_eq!(h.app.active_tab().unwrap().cursor, h.sql().len());
    assert!(h.app.active_connection.is_none() && h.app.connecting.is_none());
    assert!(h
        .app
        .tabs
        .iter()
        .all(|t| !t.is_running() && t.connection_id.is_some()));
    h.app.open_new_tab();
    assert_eq!(h.app.active_tab().unwrap().title, "Consola 3");
}

#[test]
fn what_is_typed_before_restoring_is_kept() {
    let dir = TempDir::new();
    let vault = Arc::new(MemorySecretStore::new());
    let open = || AppStore::open_at_path(&dir.0.join("db.sqlite"), vault.clone()).unwrap();
    let mut h = Harness::new(open());
    h.wait_for("restauración", |app| app.autosave.restored);
    h.write("SELECT 'vieja'");
    h.app.save_consoles_and_finish();

    let mut h = Harness::new(open());
    if !h.app.autosave.restored {
        h.app.tabs[0].sql = "SELECT 'nueva'".to_string();
        h.app.tabs[0].touch();
        h.wait_for("restauración", |app| app.autosave.restored);
        assert_eq!(h.app.tabs.len(), 2);
        assert_eq!(h.sql(), "SELECT 'nueva'");
    }
}

#[test]
fn a_closed_console_can_be_reopened() {
    let mut h = Harness::in_memory();
    h.app.open_new_tab();
    h.write("SELECT 'no me pierdas'");
    h.key(Modifiers::COMMAND, Key::W);
    assert_eq!(h.app.tabs.len(), 1);
    h.key(Modifiers::COMMAND | Modifiers::SHIFT, Key::T);
    assert_eq!(h.sql(), "SELECT 'no me pierdas'");
}

#[test]
fn a_large_text_goes_plain_but_runs_the_statement_of_the_cursor() {
    let mut h = Harness::in_memory();
    h.connect();
    let filler = "SELECT 'relleno';\n".repeat(LARGE_TEXT_BYTES / 18 + 1);
    let sql = format!("{filler}SELECT 'la del cursor';\n{filler}");
    h.write(&sql);
    assert!(h.app.tabs[0].large);
    let at = filler.len() + 10;
    h.app.select_in_active_tab(at..at);
    h.key(Modifiers::COMMAND, Key::Enter);
    h.wait_for("resultado", |app| app.tabs[0].last_result.is_some());
    let expected = DbValue::Text("la del cursor".to_string());
    assert_eq!(h.first_cell(), Some(expected));

    // Going back to a short text brings the colors back, and can be undone.
    let edited = Edited::splice(&sql, 0..sql.len(), "SELECT 1");
    h.app.edit_active_tab(Some(edited));
    h.frame(Vec::new(), Modifiers::NONE);
    assert!(!h.app.tabs[0].large);
    h.key(Modifiers::COMMAND, Key::Z);
    assert!(h.sql() == sql && h.app.tabs[0].large);
}

#[test]
fn undoing_across_a_change_of_limit_can_be_redone() {
    let mut h = Harness::in_memory();
    h.write("SELECT 1");
    let big = "-- 0123456789\n".repeat(80_000);
    h.app
        .edit_active_tab(Some(Edited::splice("SELECT 1", 0..8, &big)));
    // Several frames: each one may change the limit.
    for _ in 0..2 {
        h.frame(Vec::new(), Modifiers::NONE);
    }
    h.key(Modifiers::COMMAND, Key::Z);
    h.frame(Vec::new(), Modifiers::NONE);
    assert_eq!(h.sql(), "SELECT 1");
    h.key(Modifiers::COMMAND, Key::Y);
    h.frame(Vec::new(), Modifiers::NONE);
    assert!(h.sql() == big, "redone");
    h.key(Modifiers::COMMAND, Key::Z);
    assert_eq!(h.sql(), "SELECT 1");
}

#[test]
fn unreadable_consoles_are_only_discarded_after_asking() {
    let dir = TempDir::new();
    let vault = Arc::new(MemorySecretStore::new());
    let open = |vault: Arc<MemorySecretStore>| {
        Harness::new(AppStore::open_at_path(&dir.0.join("db.sqlite"), vault).unwrap())
    };
    let mut h = open(vault);
    h.wait_for("restauración", |app| app.autosave.restored);
    h.app.ask_to_discard_consoles();
    assert!(h.app.discard_prompt.is_none(), "nothing to discard");
    h.write("SELECT 'perdida'");
    h.app.save_consoles_and_finish();

    // An empty vault that answers: the key is lost.
    let vault = Arc::new(MemorySecretStore::new());
    let mut h = open(vault.clone());
    h.wait_for("restauración", |app| app.autosave.restored);
    assert_eq!(h.app.discardable_consoles(), 1);
    // Without a key, what has a password cannot be saved.
    h.write("ALTER ROLE app PASSWORD 'hunter2-hunter2'");
    h.wait_for("aviso", |app| !app.text_lost_on_exit().is_empty());

    h.app.ask_to_discard_consoles();
    h.frame(Vec::new(), Modifiers::NONE);
    h.key(Modifiers::NONE, Key::Escape);
    assert!(h.app.discard_prompt.is_none());
    assert_eq!(h.app.discardable_consoles(), 1, "Escape means no");

    h.app.ask_to_discard_consoles();
    h.frame(Vec::new(), Modifiers::NONE);
    assert_eq!(h.app.discard_prompt.as_ref().unwrap().consoles, 1);
    h.app.discard_consoles();
    h.wait_for("descarte", |app| app.discardable_consoles() == 0);
    h.wait_for("guardado", |app| app.text_lost_on_exit().is_empty());
    h.app.save_consoles_and_finish();

    let mut h = open(vault);
    h.wait_for("restauración", |app| app.autosave.restored);
    assert_eq!(h.sql(), "ALTER ROLE app PASSWORD 'hunter2-hunter2'");
    assert_eq!((h.app.tabs.len(), h.app.discardable_consoles()), (1, 0));
}

/// Frame times of the editor with long scripts, for docs and decisions, not for CI:
/// `cargo test --release -p dbcraft-ui frame_times -- --ignored --nocapture`
#[test]
#[ignore = "measurement"]
fn frame_times_with_long_scripts() {
    crate::full_speed::ask_for_full_speed();
    println!("| Líneas | KB | Cuadro en reposo | Cuadro al escribir | Triangular | Resaltar | Sentencia actual |");
    println!("|---|---|---|---|---|---|---|");
    for lines in [1_000, 2_000, 3_000, 5_000, 10_000, 50_000] {
        let mut h = Harness::in_memory();
        let sql: String = (0..lines)
            .map(|i| match i % 5 {
                0 => "SELECT id, nombre, total * 1.21 AS con_iva -- importe\n".to_string(),
                1 => "FROM ventas.pedidos p\n".to_string(),
                2 => format!("WHERE cliente_id = {i} AND estado <> 'anulado'\n"),
                3 => "ORDER BY fecha DESC;\n".to_string(),
                _ => "\n".to_string(),
            })
            .collect();
        h.write(&sql);
        // The cursor stays in the middle, where people work.
        let middle = sql[..sql.len() / 2].rfind('\n').unwrap();
        h.app.select_in_active_tab(middle..middle);
        for _ in 0..3 {
            h.frame(Vec::new(), Modifiers::NONE);
        }
        assert!(h.ctx.memory(|m| m.has_focus(editor_id(h.app.tabs[0].id))));

        let samples = if lines > 10_000 { 15 } else { 40 };
        let (mut idle, mut typing, mut tessellation) = (Vec::new(), Vec::new(), Vec::new());
        for _ in 0..samples {
            let start = Instant::now();
            let output = h.frame(Vec::new(), Modifiers::NONE);
            idle.push(start.elapsed());
            let start = Instant::now();
            let _ = h.ctx.tessellate(output.shapes, output.pixels_per_point);
            tessellation.push(start.elapsed());
            let start = Instant::now();
            h.frame(vec![Event::Text("a".to_string())], Modifiers::NONE);
            typing.push(start.elapsed());
        }
        let median = |times: &mut Vec<Duration>| {
            times.sort();
            times[times.len() / 2].as_secs_f64() * 1000.0
        };
        // Our own share of every frame, apart from what egui does.
        let palette = h.app.palette();
        let (mut highlight, mut statement) = (Vec::new(), Vec::new());
        for _ in 0..samples {
            let tab = &h.app.tabs[0];
            let start = Instant::now();
            let font = egui::FontId::monospace(14.0);
            let _ = highlight_sql(&tab.sql, font, &palette, 1_000.0);
            highlight.push(start.elapsed());
            let start = Instant::now();
            let _ = tab.current_statement(EngineKind::Sqlite);
            statement.push(start.elapsed());
        }
        println!(
            "| {lines} | {} | {:.1} ms | {:.1} ms | {:.1} ms | {:.1} ms | {:.1} ms |",
            sql.len() / 1024,
            median(&mut idle),
            median(&mut typing),
            median(&mut tessellation),
            median(&mut highlight),
            median(&mut statement)
        );
    }
}
