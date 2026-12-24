//! The whole program, without a window, against real databases.
use std::path::{Path, PathBuf};
use std::time::Instant;

use dbcraft_core::{
    build_diff_sql, ConnectionConfig, DbValue, DriverRegistry, ExportFormat, InsertTarget,
    ObjectKind, ObjectPath, RowPool, SortDirection, SpillStorage,
};
use dbcraft_postgres::PostgresDriver;
use dbcraft_sqlite::SqliteDriver;
use dbcraft_storage::{AppStore, SpillDir};
use eframe::App;

use super::*;
use crate::state::CellPos;

struct Program {
    ctx: egui::Context,
    app: DbCraftApp,
    pool: std::sync::Arc<RowPool>,
}

impl Program {
    fn new(memory: usize, spill: &Path) -> Self {
        Self::with_storage(memory, Box::new(SpillDir::open(spill.to_path_buf())))
    }

    pub fn with_storage(memory: usize, storage: Box<dyn SpillStorage>) -> Self {
        let ctx = egui::Context::default();
        let mut registry = DriverRegistry::new();
        registry.register(SqliteDriver::new());
        registry.register(PostgresDriver::new());
        let pool = RowPool::new(memory, Some(storage));
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let store = AppStore::open_in_memory();
        let app = DbCraftApp::new(&cc, registry, store, std::sync::Arc::clone(&pool));
        Self { ctx, app, pool }
    }

    fn frame(&mut self) {
        self.frame_with(Vec::new());
    }

    /// Shows a frame and returns every text painted in it.
    fn frame_with(&mut self, events: Vec<egui::Event>) -> Vec<String> {
        let mut frame = eframe::Frame::_new_kittest();
        let modifiers = events.iter().find_map(|event| match event {
            egui::Event::Key { modifiers, .. } => Some(*modifiers),
            _ => None,
        });
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            modifiers: modifiers.unwrap_or_default(),
            events,
            ..egui::RawInput::default()
        };
        let app = &mut self.app;
        let output = self.ctx.run(input, |ctx| app.update(ctx, &mut frame));
        let mut texts = Vec::new();
        for clipped in &output.shapes {
            collect_texts(&clipped.shape, &mut texts);
        }
        texts
    }

    fn wait(&mut self, what: &str, done: impl Fn(&DbCraftApp) -> bool) {
        let start = Instant::now();
        while !done(&self.app) {
            assert!(start.elapsed().as_secs() < 20, "nunca ocurrió: {what}");
            self.frame();
            std::thread::sleep(Duration::from_millis(3));
        }
        self.frame();
    }

    fn connect(&mut self, config: ConnectionConfig) {
        self.app.connect_now(config);
        self.wait("conectar", |app| app.active_connection.is_some());
    }

    fn tab(&self) -> &QueryTab {
        self.app.active_tab().unwrap()
    }

    fn tab_mut(&mut self) -> &mut QueryTab {
        let idx = self.app.active_tab_idx;
        &mut self.app.tabs[idx]
    }

    fn rows(&self) -> &ResultSet {
        rows(&self.app).expect("rows on screen")
    }

    fn settle(&mut self) {
        self.wait("terminar", |app| {
            let tab = app.active_tab().unwrap();
            tab.run.is_none() && tab.view.paging.request.is_none()
        });
    }

    fn run(&mut self, sql: &str) {
        let id = self.tab().id;
        self.app.start_statements(id, vec![sql.to_string()], None);
        self.settle();
        assert_eq!(self.tab().last_error, None, "{sql}");
    }

    fn filter(&mut self, filter: &str) {
        let query = TableQuery {
            filter: filter.to_string(),
            ..self.tab().view.query.clone()
        };
        self.app.request_table_query(query);
        self.settle();
    }
}

fn collect_texts(shape: &egui::Shape, texts: &mut Vec<String>) {
    match shape {
        egui::Shape::Text(text) => texts.push(text.galley.text().to_string()),
        egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| collect_texts(s, texts)),
        _ => {}
    }
}

fn rows(app: &DbCraftApp) -> Option<&ResultSet> {
    match &app.active_tab()?.last_result {
        Some(ExecutionOutcome::Rows(rs)) => Some(rs),
        _ => None,
    }
}

/// Folder of a test, deleted at the end.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("dbcraft-flow-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn sqlite(folder: &Folder, rows: usize) -> (Program, ObjectPath) {
    let mut program = Program::new(usize::MAX, &folder.0.join("spill"));
    let file = folder.0.join("datos.db");
    program.connect(ConnectionConfig::sqlite_file("x", file.to_string_lossy()));
    program.run("CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT)");
    program.run(&format!(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {rows}) \
         INSERT INTO items SELECT i, 'item ' || i FROM n"
    ));
    let path = ObjectPath::new(ObjectKind::Table, vec!["items".to_string()]);
    program.app.max_rows = 100;
    program.app.open_table_preview(path.clone());
    program.settle();
    (program, path)
}

fn check_reading(program: &mut Program, total: usize) {
    assert_eq!(program.rows().rows.len(), 100, "only the first page");
    assert!(program.rows().truncated);
    program.app.read_more(false);
    program.settle();
    assert_eq!(program.rows().rows.len(), 200);
    program.app.read_more(true);
    program.wait("leer todo", |app| rows(app).is_some_and(|rs| !rs.truncated));
    let rs = program.rows();
    assert_eq!(rs.rows.len(), total);
    let last = DbValue::Int(total as i64);
    assert_eq!(rs.rows.value(total - 1, 0), Some(last));
}

/// Edits a cell while the read of the rest is still open.
fn check_editing(program: &mut Program, table: &ObjectPath) {
    assert!(program.rows().more.is_some());
    let original = program.rows().rows.row(1).unwrap();
    let changes = &mut program.tab_mut().changes;
    changes.keep_original(1, original);
    changes.stage_update(1, 1, DbValue::Text("editado".to_string()));
    let tab = program.tab();
    let engine = program.app.active_engine();
    let sql = build_diff_sql(
        table,
        &program.rows().columns,
        |row| tab.changes.original(row).cloned(),
        &tab.changes,
        '"',
        engine,
    )
    .unwrap();
    assert!(sql[0].ends_with("WHERE \"id\" = 2;"), "{sql:?}");
    let id = tab.id;
    program.app.apply_row_edits(id, sql);
    program.wait("aplicar", |app| {
        let tab = app.active_tab().unwrap();
        tab.run.is_none() && tab.pending_changes() == 0
    });
    program.settle();
    program.filter("id = 2");
    let edited = DbValue::Text("editado".to_string());
    assert_eq!(program.rows().rows.value(0, 1), Some(edited));
    program.filter("");
}

#[test]
fn a_table_is_read_by_pages_and_recorded_once_in_the_history() {
    let folder = Folder::new();
    let (mut program, _) = sqlite(&folder, 25_000);
    let before = program.app.history.len();
    check_reading(&mut program, 25_000);
    assert_eq!(program.app.history.len(), before, "pages are not queries");
    assert_eq!(program.app.history[0].sql, "SELECT * FROM \"items\"");
    assert_eq!(program.app.history[0].row_count, Some(100));
}

#[test]
fn rows_can_be_edited_while_there_is_more_to_read() {
    let folder = Folder::new();
    let (mut program, table) = sqlite(&folder, 500);
    check_editing(&mut program, &table);
    let history = &program.app.history;
    assert!(history
        .iter()
        .any(|h| h.sql.starts_with("UPDATE") && h.success));
}

#[test]
fn sorting_and_filtering_happen_in_the_server_and_respect_the_draft() {
    let folder = Folder::new();
    let (mut program, _) = sqlite(&folder, 500);
    let mut query = TableQuery::default();
    query.cycle_sort("id", false);
    query.cycle_sort("id", false);
    assert_eq!(query.direction("id"), Some(SortDirection::Descending));
    program.app.request_table_query(query);
    program.settle();
    assert_eq!(program.rows().rows.value(0, 0), Some(DbValue::Int(500)));
    assert!(program.tab().sql.contains("ORDER BY \"id\" DESC"));
    assert!(program.tab().source_table.is_some(), "still editable");

    program.filter("id <= 3");
    assert_eq!(program.rows().rows.len(), 3);
    assert_eq!(program.rows().rows.value(0, 0), Some(DbValue::Int(3)));

    // Neither a second statement nor a wrong column changes anything, and it can be fixed.
    let runs = program.app.history.len();
    program.filter("1 = 1; DELETE FROM items");
    assert_eq!(program.app.history.len(), runs, "it must not even run");
    program.filter("no_existe = 1");
    assert!(program.tab().last_error.is_some());
    program.filter("id = 7");
    assert_eq!(program.tab().last_error, None);
    assert_eq!(program.rows().rows.len(), 1);

    // With a draft it asks first.
    let changes = &mut program.tab_mut().changes;
    changes.stage_update(0, 1, DbValue::Null);
    program.filter("id = 8");
    let confirmation = program.app.confirmation.take().expect("a warning");
    assert!(confirmation.reasons[0].contains("se perderán"));
    assert_eq!(program.rows().rows.value(0, 0), Some(DbValue::Int(7)));
    let ctx = program.ctx.clone();
    program.app.run_confirmed(confirmation.action, &ctx);
    program.settle();
    assert_eq!(program.rows().rows.value(0, 0), Some(DbValue::Int(8)));
}

/// Names in the folder while a result is on disk. Unix removes the name as soon as the file is
/// open. The folder itself only exists once something has been written there.
const VISIBLE_FILES: usize = if cfg!(unix) { 0 } else { 1 };

#[test]
fn a_result_larger_than_the_memory_is_exported_and_added_whole() {
    let folder = Folder::new();
    let spill = folder.0.join("spill");
    let mut program = Program::new(100_000, &spill);
    program.connect(ConnectionConfig::sqlite_memory("x"));
    program.run(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 30000) \
         SELECT i, 'texto ' || i AS t FROM n",
    );
    program.app.read_more(true);
    program.wait("leer todo", |app| rows(app).is_some_and(|rs| !rs.truncated));
    assert!(program.pool.memory_used() <= 100_000);
    assert_eq!(std::fs::read_dir(&spill).unwrap().count(), VISIBLE_FILES);

    let last = CellPos {
        row: 29_999,
        col: 0,
    };
    let tab = program.tab_mut();
    tab.selected_cell = Some(CellPos { row: 0, col: 0 });
    tab.view.anchor = Some(last);
    program.wait("sumar", |app| {
        app.active_tab().unwrap().view.summary.ready.is_some()
    });
    let (_, summary) = program.tab().view.summary.ready.as_ref().unwrap();
    let summary = summary.as_ref().unwrap();
    assert_eq!(summary.sum.as_deref(), Some("450015000"));
    assert_eq!(summary.average.as_deref(), Some("15000.5"));

    // The last row is only on disk: it is brought in the background.
    program.tab_mut().selected_cell = Some(last);
    let rows_count = program.rows().rows.len();
    let grid = &mut program.tab_mut().view.grid;
    grid.scroll_to(0.0, f64::MAX, rows_count);
    program.wait("traer del disco", |app| {
        rows(app).unwrap().rows.view(29_999).is_some()
    });

    let path = folder.0.join("salida.csv");
    program.app.worker.send(UiCommand::ExportResult {
        result: program.rows().clone(),
        format: ExportFormat::Csv,
        target: InsertTarget {
            table: "t".to_string(),
            quote: '"',
            engine: dbcraft_core::EngineKind::Sqlite,
        },
        path: path.clone(),
    });
    let expected = 30_001;
    let start = Instant::now();
    let lines = || std::fs::read_to_string(&path).map_or(0, |text| text.lines().count());
    while lines() != expected {
        assert!(start.elapsed().as_secs() < 20, "{} lines", lines());
        std::thread::sleep(Duration::from_millis(20));
    }

    // Replacing the result deletes the file with its rows.
    program.run("SELECT 1");
    program.wait("borrar el temporal", |_| {
        std::fs::read_dir(&spill).unwrap().count() == 0
    });
}

#[test]
fn closing_the_program_with_an_open_read_is_quick_and_leaves_no_rows_on_disk() {
    // A computer with a lot to do can make any of them slow, but waiting for the read to end by
    // itself would do it with all of them.
    let mut times = (0..10)
        .filter_map(|_| time_to_close_with_an_open_read())
        .take(3);
    let quick = times.any(|time| time < Duration::from_secs(1));
    assert!(quick, "closing waits for the read");
}

/// `None` if the computer was so slow that the read, which cannot be repeated, ended by itself
/// before closing.
fn time_to_close_with_an_open_read() -> Option<Duration> {
    let folder = Folder::new();
    let spill = folder.0.join("spill");
    let mut program = Program::new(1_000, &spill);
    program.connect(ConnectionConfig::sqlite_memory("x"));
    program.run(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 90000) \
         SELECT i, 'texto ' || i AS t, random() FROM n",
    );
    program.app.max_rows = 20_000;
    program.app.read_more(false);
    program.settle();
    program.rows().more.as_ref()?;
    let files = || std::fs::read_dir(&spill).unwrap().count();
    assert_eq!(files(), VISIBLE_FILES);
    let start = Instant::now();
    drop(program);
    let time = start.elapsed();
    // The thread of SQLite, which nobody waits for, has the file until it ends.
    while files() > 0 {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "rows left on disk"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    Some(time)
}

fn postgres() -> (Program, Folder, ObjectPath) {
    let url = std::env::var("DBCRAFT_TEST_PG_URL").expect("DBCRAFT_TEST_PG_URL is not set");
    let mut config = ConnectionConfig::postgres("live", "", 0, "", "", None);
    config.url = Some(url);
    config.move_url_password_to_secret();
    let folder = Folder::new();
    let mut program = Program::new(usize::MAX, &folder.0.join("spill"));
    program.connect(config);
    let name = format!("dbc_test_{}", Uuid::new_v4().simple());
    program.run(&format!(
        "CREATE TABLE {name} (id int PRIMARY KEY, name text)"
    ));
    program.run(&format!(
        "INSERT INTO {name} SELECT g, 'item ' || g FROM generate_series(1, 25000) g"
    ));
    let path = ObjectPath::new(ObjectKind::Table, vec!["public".to_string(), name]);
    program.app.max_rows = 100;
    program.app.open_table_preview(path.clone());
    program.settle();
    (program, folder, path)
}

#[test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
fn postgres_tables_are_read_edited_and_never_left_locked() {
    let _turn = crate::app::postgres_turn::Turn::take();
    let (mut program, _folder, table) = postgres();
    assert_eq!(program.tab().tx_state, TxState::Idle);
    // Reading goes first: PostgreSQL moves an updated row to the end of the table.
    check_reading(&mut program, 25_000);
    program.run(&format!("SELECT * FROM {}", table.quoted('"')));
    check_editing(&mut program, &table);

    program.filter("id > 10");
    assert!(program.rows().more.is_some());
    program.app.close_read();
    program.frame();
    assert!(program.rows().more.is_none());
    assert!(program.tab().view.paging.stopped.is_some());

    // With the table locked by this very console, asking the explorer about it must not wait
    // for a COMMIT that the user could no longer send.
    let name = table.quoted('"');
    program.run("BEGIN");
    program.run(&format!(
        "ALTER TABLE {name} ADD COLUMN extra int DEFAULT 1"
    ));
    let (_, listing) = program.tab().preview.clone().expect("a table");
    program.run(&listing);
    assert_eq!(program.rows().columns.len(), 3);
    assert_eq!(program.tab().tx_state, TxState::InTransaction);
    program.run("ROLLBACK");
}

#[test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
fn postgres_a_commit_that_saves_nothing_is_not_shown_as_a_success() {
    let _turn = crate::app::postgres_turn::Turn::take();
    let (mut program, _folder, table) = postgres();
    let table = table.quoted('"');
    let console = program.tab().id;
    let start = |program: &mut Program, statements: &[&str]| {
        let statements = statements.iter().map(|s| s.to_string()).collect();
        program.app.start_statements(console, statements, None);
        program.settle();
    };
    let fail = |program: &mut Program| {
        program.run("BEGIN");
        program.run(&format!("DELETE FROM {table}"));
        start(program, &["SELECT 1 / 0"]);
        assert_eq!(program.tab().tx_state, TxState::FailedTransaction);
    };

    fail(&mut program);
    program.app.run_quick_sql("COMMIT");
    program.settle();
    let told = program.tab().last_error.clone().expect("not a success");
    assert!(told.contains("no se guardó nada"), "{told}");
    assert_eq!(program.tab().tx_state, TxState::Idle);
    let entry = &program.app.history[0];
    assert_eq!((entry.sql.as_str(), entry.row_count), ("COMMIT", None));
    assert_eq!(entry.error_message.as_deref(), Some(told.as_str()));

    // What comes next counted on those changes, and without a transaction it would be saved.
    fail(&mut program);
    let next = format!("DELETE FROM {table} WHERE id = 1");
    start(&mut program, &["COMMIT", &next]);
    let told = program.tab().last_error.clone().expect("not a success");
    assert!(told.contains("no se guardó nada"), "{told}");
    assert!(told.contains("La siguiente no se ejecutó"), "{told}");
    program.run(&format!("SELECT count(*) FROM {table}"));
    assert_eq!(program.rows().rows.value(0, 0), Some(DbValue::Int(25_000)));

    // Asked for, it is what the user wanted.
    fail(&mut program);
    program.run("ROLLBACK");
}

#[test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
fn postgres_forgets_the_reads_of_closed_consoles_and_programs() {
    let _turn = crate::app::postgres_turn::Turn::take();
    // Two programs at once: an open read would hold the table for a minute, and the other one
    // gives up much earlier.
    let (mut program, _folder, table) = postgres();
    let (mut other, _other_folder, _) = postgres();
    let table = table.quoted('"');
    other.run("SET lock_timeout = '5s'");

    let preview = program.app.active_tab_idx;
    program.app.open_new_tab();
    let console = program.app.active_tab_idx;
    program.run(&format!("SELECT * FROM {table}"));
    assert!(program.rows().more.is_some());
    // The console of the preview is reading too.
    program.app.activate_tab(preview);
    assert!(program.rows().more.is_some());
    program.app.close_read();
    let id = program.app.tabs[console].id;
    program.app.close_tab(id);
    program.frame();
    other.run(&format!("ALTER TABLE {table} ADD COLUMN extra int"));

    // Brought back, the console has a session of its own that lasts.
    program.app.reopen_closed_tab();
    program.run("BEGIN");
    program.run(&format!("DELETE FROM {table} WHERE id > 1000"));
    program.run(&format!("SELECT * FROM {table} ORDER BY id"));
    assert_eq!(program.tab().tx_state, TxState::InTransaction);
    program.app.read_more(false);
    program.settle();
    assert_eq!(program.rows().rows.len(), 200);
    drop(program);
}

#[test]
fn production_reads_are_released_sooner() {
    let folder = Folder::new();
    let (mut program, _) = sqlite(&folder, 1);
    assert_eq!(program.app.idle_read_limit(), Duration::from_secs(60));
    let connection = program.app.active_connection.as_mut().unwrap();
    connection.config.color_tag = Some("prod".to_string());
    assert_eq!(program.app.idle_read_limit(), Duration::from_secs(15));
}

#[path = "results_disk_tests.rs"]
mod disk;
