//! A diagram next to consoles with work in progress, with real databases.

use std::path::Path;
use std::time::Instant;

use dbcraft_core::{
    ConnectionConfig, DriverRegistry, ExecutionOutcome, ObjectKind, ObjectPath, TxState,
};
use dbcraft_storage::{AppStore, MemorySecretStore};
use egui::{Key, Modifiers, ViewportEvent, ViewportId, ViewportInfo};

use super::endless_read_tests::EndlessRead;
use super::tests::{Harness, TempDir};
use super::DbCraftApp;
use crate::state::DiagramView;

const SHIFT: Modifiers = Modifiers {
    shift: true,
    ..Modifiers::COMMAND
};

pub(super) fn run(h: &mut Harness, sql: &str) {
    let id = h.app.active_tab().unwrap().id;
    h.app.start_statements(id, vec![sql.to_string()], None);
    settle(h);
    assert_eq!(h.app.active_tab().unwrap().last_error, None, "{sql}");
}

pub(super) fn settle(h: &mut Harness) {
    h.wait_for("terminar", |app| {
        let tab = app.active_tab().unwrap();
        tab.run.is_none() && tab.view.paging.request.is_none()
    });
}

pub(super) fn rows_read(h: &Harness) -> usize {
    match &h.app.active_tab().unwrap().last_result {
        Some(ExecutionOutcome::Rows(rs)) => rs.rows.len(),
        _ => panic!("rows on screen"),
    }
}

fn tx(h: &Harness) -> TxState {
    h.app.active_tab().unwrap().tx_state
}

pub(super) fn wait_for_diagram(h: &mut Harness) {
    h.wait_for("leer el diagrama", |app| {
        app.diagram.as_ref().unwrap().reading.is_none()
    });
}

/// Names of the tables in the diagram once it has been read.
fn read_diagram(h: &mut Harness) -> Vec<String> {
    if h.app.diagram.is_some() {
        h.app.refresh_diagram();
    } else {
        let ctx = h.ctx.clone();
        h.app.show_diagram(&ctx, DiagramView::All);
    }
    wait_for_diagram(h);
    let diagram = h.app.diagram.as_ref().unwrap();
    assert_eq!(diagram.error, None);
    let source = diagram.source.as_ref().unwrap();
    source.keys.iter().map(|k| k.name.clone()).collect()
}

fn in_front(h: &Harness) -> bool {
    h.app.diagram_in_front()
}

pub(super) fn connect(h: &mut Harness, config: ConnectionConfig) {
    h.app.connect_to_saved(config);
    h.wait_for("conexión", |app| {
        app.active_connection.is_some() && app.connecting.is_none()
    });
    h.app.max_rows = 100;
}

/// Reads the diagram with a result half read, and goes on with the result.
pub(super) fn check_open_read(h: &mut Harness, table: &str) {
    run(h, &format!("SELECT * FROM {table} ORDER BY id"));
    assert_eq!(rows_read(h), 100);
    let names = read_diagram(h);
    assert!(
        names.iter().any(|n| table.ends_with(n.as_str())),
        "{names:?}"
    );
    h.app.show_consoles();
    h.app.read_more(false);
    settle(h);
    let tab = h.app.active_tab().unwrap();
    assert_eq!(tab.last_error, None);
    assert_eq!(rows_read(h), 200);
    let Some(ExecutionOutcome::Rows(rs)) = &tab.last_result else {
        unreachable!()
    };
    let expected = dbcraft_core::DbValue::Int(200);
    assert_eq!(rs.rows.value(199, 0), Some(expected), "no row is skipped");
}

pub(super) fn fill(table: &str) -> String {
    format!(
        "INSERT INTO {table} WITH RECURSIVE n(i) AS \
         (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 250) SELECT i, 'x' FROM n"
    )
}

#[test]
fn in_memory_a_diagram_respects_the_open_read_and_the_transaction_it_shares() {
    let mut h = Harness::in_memory();
    connect(&mut h, ConnectionConfig::sqlite_memory("m"));
    run(
        &mut h,
        "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT)",
    );
    run(&mut h, &fill("items"));
    check_open_read(&mut h, "items");

    // The same session: what is not confirmed is seen, and it is still not confirmed.
    run(&mut h, "BEGIN");
    run(&mut h, "CREATE TABLE borrador (id INTEGER)");
    run(&mut h, "SELECT * FROM items ORDER BY id");
    assert!(read_diagram(&mut h).contains(&"borrador".to_string()));
    h.app.read_more(false);
    settle(&mut h);
    assert_eq!((rows_read(&h), tx(&h)), (200, TxState::InTransaction));
    run(&mut h, "ROLLBACK");
    assert_eq!(read_diagram(&mut h), ["items"]);
}

#[test]
fn a_diagram_of_a_file_leaves_reads_and_transactions_of_consoles_alone() {
    let dir = TempDir::new();
    let mut h = Harness::in_memory();
    let file = dir.0.join("datos.db");
    connect(
        &mut h,
        ConnectionConfig::sqlite_file("f", file.to_string_lossy()),
    );
    run(
        &mut h,
        "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT)",
    );
    run(&mut h, &fill("items"));
    check_open_read(&mut h, "items");

    run(&mut h, "BEGIN");
    run(&mut h, "CREATE TABLE borrador (id INTEGER)");
    // Another session: it shows what everybody can see.
    assert_eq!(read_diagram(&mut h), ["items"]);
    assert_eq!(tx(&h), TxState::InTransaction);
    run(&mut h, "COMMIT");
    assert_eq!(read_diagram(&mut h).len(), 2);
}

#[test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
fn postgres_diagrams_leave_reads_and_transactions_of_consoles_alone() {
    let _turn = crate::app::postgres_turn::Turn::take();
    let mut h = Harness::in_memory();
    let url = std::env::var("DBCRAFT_TEST_PG_URL").expect("DBCRAFT_TEST_PG_URL");
    let mut config = ConnectionConfig::postgres("pg", "", 5432, "", "", None);
    config.url = Some(url);
    connect(&mut h, config);
    let schema = format!("dbc_test_{}", uuid::Uuid::new_v4().simple());
    run(&mut h, &format!("CREATE SCHEMA {schema}"));
    let table = format!("{schema}.items");
    run(
        &mut h,
        &format!("CREATE TABLE {table} (id int PRIMARY KEY, name text)"),
    );
    run(
        &mut h,
        &format!("CREATE VIEW {schema}.vista AS SELECT id FROM {table}"),
    );
    run(&mut h, &fill(&table));
    check_open_read(&mut h, &table);

    run(&mut h, "BEGIN");
    run(&mut h, &format!("CREATE TABLE {schema}.borrador (id int)"));
    assert!(!read_diagram(&mut h).contains(&"borrador".to_string()));
    assert_eq!(tx(&h), TxState::InTransaction);
    // A table that the console is changing is locked, and the view needs it.
    run(&mut h, &format!("ALTER TABLE {table} ADD COLUMN extra int"));
    // Nobody has confirmed anything, so there is no need to read it again.
    assert!(!read_diagram(&mut h).contains(&"borrador".to_string()));
    let said = |h: &Harness| h.app.messages.entries().back().unwrap().text.clone();
    assert!(!said(&h).contains("transacción sin terminar"));
    h.app.open_new_tab();
    run(&mut h, &format!("CREATE TABLE {schema}.otra (id int)"));
    h.app.activate_tab(0);
    h.app.refresh_diagram();
    wait_for_diagram(&mut h);
    let explanation = said(&h);
    assert!(
        explanation.contains("transacción sin terminar"),
        "{explanation}"
    );
    assert_eq!(tx(&h), TxState::InTransaction);
    run(&mut h, "COMMIT");
    assert!(read_diagram(&mut h).contains(&"borrador".to_string()));
}

#[test]
fn shortcuts_act_on_what_is_in_front() {
    let mut h = Harness::in_memory();
    let ctx = h.ctx.clone();
    h.write("SELECT 1");
    h.app.open_new_tab();
    h.write("SELECT 2");
    h.app.show_sample_diagram(&ctx);
    let start = Instant::now();
    while h.app.diagram.as_ref().unwrap().scene.is_none() {
        assert!(start.elapsed().as_secs() < 20);
        h.frame(Vec::new(), Modifiers::NONE);
    }

    // Searching is for the tables, and what is typed does not reach the console behind.
    h.key(Modifiers::COMMAND, Key::F);
    h.frame(Vec::new(), Modifiers::NONE);
    h.type_text("pie");
    assert!(!h.app.find.open);
    assert_eq!(h.app.diagram.as_ref().unwrap().search, "pie");
    assert_eq!(h.sql(), "SELECT 2");
    h.key(Modifiers::NONE, Key::Escape);

    // What is asked for from the explorer has to be seen.
    connect(&mut h, ConnectionConfig::sqlite_memory("m"));
    h.app.diagram.as_mut().unwrap().visible = true;
    let table = ObjectPath::new(ObjectKind::Table, vec!["items".to_string()]);
    h.app.inspect_table(table);
    assert!(!in_front(&h));
    h.app.diagram.as_mut().unwrap().visible = true;

    // Nothing is saved: the dialog to choose a file would hang this test.
    h.key(Modifiers::COMMAND, Key::S);
    h.key(SHIFT, Key::S);
    assert!(in_front(&h));

    h.key(Modifiers::CTRL | Modifiers::COMMAND, Key::Tab);
    assert!(!in_front(&h) && h.app.diagram.is_some());
    assert_eq!(h.sql(), "SELECT 2", "back to the same console");
    h.frame(Vec::new(), Modifiers::NONE);
    h.key(Modifiers::COMMAND, Key::F);
    assert!(h.app.find.open, "now it searches in the console");

    // Closing a console, or the diagram, only closes that.
    h.app.diagram.as_mut().unwrap().visible = true;
    let first = h.app.tabs[0].id;
    h.app.close_tab(first);
    assert!(in_front(&h) && h.app.tabs.len() == 1);
    h.key(SHIFT, Key::T);
    assert!(!in_front(&h));
    assert_eq!(h.sql(), "SELECT 1");
    h.app.diagram.as_mut().unwrap().visible = true;
    h.key(Modifiers::COMMAND, Key::W);
    assert!(h.app.diagram.is_none() && h.app.tabs.len() == 2);
    assert!(h.app.closed_tabs.is_empty(), "a diagram is not a console");
}

#[test]
fn diagrams_are_not_saved_as_consoles() {
    let dir = TempDir::new();
    let vault = std::sync::Arc::new(MemorySecretStore::new());
    let open = |path: &Path| AppStore::open_at_path(path, vault.clone()).unwrap();
    let path = dir.0.join("db.sqlite");
    let mut h = Harness::new(open(&path));
    h.wait_for("restauración", |app| app.autosave.restored);
    h.write("SELECT 'guardada'");
    let ctx = h.ctx.clone();
    h.app.show_sample_diagram(&ctx);
    h.wait_for("autoguardado", |app| app.autosave.sent.len() == 1);
    h.app.save_consoles_and_finish();
    drop(h);

    let mut h = Harness::new(open(&path));
    h.wait_for("restauración", |app| app.autosave.restored);
    assert_eq!((h.app.tabs.len(), h.sql()), (1, "SELECT 'guardada'"));
    assert!(h.app.diagram.is_none());
}

pub(super) fn ask_to_close(h: &mut Harness) -> bool {
    let info = ViewportInfo {
        events: vec![ViewportEvent::Close],
        ..ViewportInfo::default()
    };
    let output = h.frame_with(egui::RawInput {
        viewports: [(ViewportId::ROOT, info)].into_iter().collect(),
        ..egui::RawInput::default()
    });
    let commands = &output.viewport_output[&ViewportId::ROOT].commands;
    commands.contains(&egui::ViewportCommand::CancelClose)
}

pub(super) fn answer(h: &mut Harness) {
    let confirmation = h.app.confirmation.take().expect("a question");
    let ctx = h.ctx.clone();
    h.app.run_confirmed(confirmation.action, &ctx);
}

fn reading(app: &DbCraftApp) -> bool {
    app.diagram.as_ref().is_some_and(|d| d.reading.is_some())
}

/// The app shows it, and the database is at it.
fn wait_until_reading(h: &mut Harness, engine: &EndlessRead) {
    h.wait_for("la lectura", |app| reading(app) && engine.is_reading());
}

#[test]
fn leaving_with_a_diagram_reading_asks_once_and_only_about_the_console() {
    let engine = EndlessRead::default();
    let mut registry = DriverRegistry::new();
    registry.register(engine.clone());
    let mut h = Harness::with_drivers(AppStore::open_in_memory().unwrap(), registry);
    // Files, so that consoles do not share the session that reads.
    let folder = TempDir::new();
    let file = |name: &str| {
        let path = folder.0.join(format!("{name}.db"));
        std::fs::write(&path, "").unwrap();
        ConnectionConfig::sqlite_file(name, path.to_string_lossy())
    };
    connect(&mut h, file("uno"));
    let ctx = h.ctx.clone();

    // Only a diagram: nothing is lost, so nothing is asked.
    h.app.show_diagram(&ctx, DiagramView::All);
    wait_until_reading(&mut h, &engine);
    h.app.request_disconnect();
    assert!(h.app.confirmation.is_none());
    h.wait_for("desconectar", |app| app.active_connection.is_none());
    // An empty database can be read before it disconnects: a finished diagram stays.
    assert!(!reading(&h.app));

    connect(&mut h, file("uno"));
    run(&mut h, "BEGIN");
    h.app.show_diagram(&ctx, DiagramView::All);
    wait_until_reading(&mut h, &engine);
    h.app.connect_to_saved(file("dos"));
    let question = h.app.confirmation.as_ref().expect("a question");
    assert_eq!(question.reasons.len(), 1, "{:?}", question.reasons);
    assert!(question.reasons[0].contains("transacción"));
    answer(&mut h);
    h.wait_for("la otra conexión", |app| {
        let active = app.active_connection.as_ref();
        active.is_some_and(|c| c.config.name == "dos") && app.confirmation.is_none()
    });
    assert!(!reading(&h.app));

    run(&mut h, "BEGIN");
    h.app.show_diagram(&ctx, DiagramView::All);
    wait_until_reading(&mut h, &engine);
    assert!(ask_to_close(&mut h));
    let question = h.app.confirmation.as_ref().expect("a question");
    assert_eq!(question.reasons.len(), 1, "{:?}", question.reasons);
    answer(&mut h);
    assert!(!ask_to_close(&mut h), "the second time it closes");
    assert!(h.app.confirmation.is_none());
}

/// Every accessible button on screen: its name, whether it is enabled and its place.
fn buttons(h: &mut Harness, width: f32) -> Vec<(String, bool, egui::Rect)> {
    h.ctx.enable_accesskit();
    let input = || egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(width, 800.0),
        )),
        ..egui::RawInput::default()
    };
    h.frame_with(input());
    let output = h.frame_with(input());
    let update = output.platform_output.accesskit_update.unwrap();
    let nodes = update.nodes.iter();
    nodes
        .filter(|(_, node)| node.role() == egui::accesskit::Role::Button)
        .filter_map(|(_, node)| {
            let (name, b) = (node.label()?.to_string(), node.bounds()?);
            let rect = egui::Rect::from_min_max(
                egui::pos2(b.x0 as f32, b.y0 as f32),
                egui::pos2(b.x1 as f32, b.y1 as f32),
            );
            Some((name, !node.is_disabled(), rect))
        })
        .collect()
}

#[test]
fn the_button_of_the_explorer_opens_the_diagram_and_goes_back_to_it() {
    let mut h = Harness::in_memory();
    let of_diagram = |h: &mut Harness| {
        let all = buttons(h, 1280.0);
        let found = all.into_iter().find(|(name, ..)| name == "Diagrama");
        found.expect("the button of the explorer")
    };
    assert!(!of_diagram(&mut h).1, "there is no connection");
    h.connect();
    run(&mut h, "CREATE TABLE clientes (id INTEGER PRIMARY KEY)");
    let (_, enabled, rect) = of_diagram(&mut h);
    assert!(enabled);

    let press = |h: &mut Harness| {
        let focus = |h: &Harness| {
            let id = h.ctx.memory(|m| m.focused())?;
            h.ctx.read_response(id).map(|r| r.rect)
        };
        h.ctx.memory_mut(|m| {
            if let Some(id) = m.focused() {
                m.surrender_focus(id);
            }
        });
        for _ in 0..80 {
            if focus(h).is_some_and(|r| r.contains(rect.center())) {
                h.key(Modifiers::NONE, Key::Space);
                return;
            }
            h.key(Modifiers::NONE, Key::Tab);
            h.frame(Vec::new(), Modifiers::NONE);
        }
        panic!("Tab never reaches the button");
    };
    press(&mut h);
    let reading = h.app.diagram.as_ref().unwrap().reading;
    assert!(reading.is_some());
    // Pressed again during the read, it does not start another one.
    let ctx = h.ctx.clone();
    h.app.show_consoles();
    h.app.show_diagram(&ctx, DiagramView::All);
    assert_eq!(h.app.diagram.as_ref().unwrap().reading, reading);
    assert!(h.app.diagram_in_front());
    wait_for_diagram(&mut h);

    h.app.show_consoles();
    h.frame(Vec::new(), Modifiers::NONE);
    press(&mut h);
    assert!(h.app.diagram_in_front());
    assert!(h.app.diagram.as_ref().unwrap().reading.is_none());
}

#[test]
fn the_buttons_of_the_explorer_fit_in_its_narrowest_width() {
    let mut h = Harness::in_memory();
    h.connect();
    // The narrowest window, and the explorer squeezed to its minimum by its edge.
    buttons(&mut h, 860.0);
    let edge = |x: f32, pressed: Option<bool>| {
        let pos = egui::pos2(x, 400.0);
        let mut events = vec![egui::Event::PointerMoved(pos)];
        events.extend(pressed.map(|pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }));
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(860.0, 800.0),
            )),
            events,
            ..egui::RawInput::default()
        }
    };
    let steps = [
        (310.0, None),
        (310.0, Some(true)),
        (100.0, None),
        (100.0, Some(false)),
    ];
    for (x, pressed) in steps {
        h.frame_with(edge(x, pressed));
    }
    let all = buttons(&mut h, 860.0);
    let row = |start: &str| {
        // The bar above has a button for new connections too.
        let mut found = all
            .iter()
            .filter(|(_, _, r)| (40.0..80.0).contains(&r.min.y) && r.max.x < 260.0);
        let found = found.find(|(name, ..)| name.starts_with(start));
        found.unwrap_or_else(|| panic!("{start}")).2
    };
    let diagram = row("Ver diagrama de la base");
    let (plus, refresh) = (row("Nueva conexión"), row("Refrescar esquema"));
    assert!(diagram.max.x <= plus.min.x && plus.max.x <= refresh.min.x);
    // The word "Explorador" and the margin of the panel.
    let title = 40.0 + 8.0 + 68.0;
    assert!(diagram.min.x >= title, "over the title: {diagram:?}");
    let edge = refresh.max.x - 40.0;
    assert!((180.0..=205.0).contains(&edge), "squeezed to 205: {edge}");
}
