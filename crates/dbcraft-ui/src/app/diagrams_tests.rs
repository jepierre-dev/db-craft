use std::time::{Duration, Instant};

use dbcraft_core::{ConnectionConfig, DriverRegistry, EngineKind, RowPool, ServerInfo};
use dbcraft_diagram::sample;
use dbcraft_storage::AppStore;

use super::*;
use crate::app::ActiveConnection;

/// The app connected to a database that only answers what each test makes it answer.
fn app() -> (DbCraftApp, egui::Context) {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let store = AppStore::open_in_memory();
    let pool = RowPool::new(usize::MAX, None);
    let mut app = DbCraftApp::new(&cc, DriverRegistry::new(), store, pool);
    let config = ConnectionConfig::sqlite_memory("Tienda");
    app.save_connection_entry(&config);
    connect(&mut app, config, 1);
    (app, ctx)
}

fn connect(app: &mut DbCraftApp, config: ConnectionConfig, epoch: Epoch) {
    let info = ServerInfo {
        engine: EngineKind::Sqlite,
        version: String::new(),
        database: "tienda.sqlite".into(),
    };
    app.active_connection = Some(ActiveConnection {
        lost: false,
        epoch,
        config,
        info,
    });
}

fn database() -> DiagramSource {
    let mut source = DiagramSource::from_graph(sample::workshop());
    for (i, key) in source.keys.iter_mut().enumerate() {
        key.id = format!("c:{i}");
    }
    source
}

fn reading(app: &DbCraftApp) -> u64 {
    app.diagram.as_ref().unwrap().reading.unwrap()
}

fn answer(app: &mut DbCraftApp, epoch: Epoch, source: DiagramSource) {
    let read_id = reading(app);
    app.finish_diagram_read(epoch, read_id, Ok(source));
}

/// Waits for the arrangement, which is made on another thread.
fn arranged(app: &mut DbCraftApp) -> &mut DiagramState {
    let start = Instant::now();
    let diagram = app.diagram.as_mut().unwrap();
    while diagram.is_arranging() {
        assert!(start.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(1));
        diagram.poll();
    }
    diagram
}

fn corner(app: &mut DbCraftApp, table: usize) -> Point {
    arranged(app).scene.as_ref().unwrap().table_rects()[table].min
}

fn move_table(app: &mut DbCraftApp, table: usize, corner: Point) {
    let scene = arranged(app).scene.as_mut().unwrap();
    scene.move_table(table, corner);
    app.save_diagram_position(table);
}

#[test]
fn an_answer_from_the_previous_connection_is_ignored() {
    let (mut app, ctx) = app();
    app.show_diagram(&ctx, DiagramView::All);
    let late = reading(&app);
    // The connection changes: the wait for the first read is over.
    app.abandon_diagram_read();
    assert!(app.diagram.is_none());
    connect(&mut app, ConnectionConfig::sqlite_memory("Otra"), 2);
    app.show_diagram(&ctx, DiagramView::All);
    app.finish_diagram_read(1, late, Ok(database()));
    let diagram = app.diagram.as_ref().unwrap();
    assert!(diagram.source.is_none() && diagram.reading.is_some());
}

#[test]
fn the_right_read_with_another_epoch_is_ignored_too() {
    let (mut app, ctx) = app();
    app.show_diagram(&ctx, DiagramView::All);
    answer(&mut app, 99, database());
    assert!(app.diagram.as_ref().unwrap().source.is_none());
    answer(&mut app, 1, database());
    assert!(arranged(&mut app).scene.is_some());
}

#[test]
fn asking_again_discards_the_first_answer() {
    let (mut app, ctx) = app();
    app.show_diagram(&ctx, DiagramView::All);
    let first = reading(&app);
    app.refresh_diagram();
    app.finish_diagram_read(1, first, Ok(database()));
    assert!(app.diagram.as_ref().unwrap().source.is_none());
}

#[test]
fn moved_tables_are_where_they_were_left_when_the_diagram_is_opened_again() {
    let (mut app, ctx) = app();
    app.show_diagram(&ctx, DiagramView::All);
    answer(&mut app, 1, database());
    let place = Point::new(-3_210.0, 45.5);
    let other = corner(&mut app, 3);
    move_table(&mut app, 2, place);

    app.close_diagram();
    app.show_diagram(&ctx, DiagramView::All);
    answer(&mut app, 1, database());
    assert_eq!(corner(&mut app, 2), place);
    assert_eq!(corner(&mut app, 3), other);
}

#[test]
fn each_view_keeps_its_own_positions() {
    let (mut app, ctx) = app();
    app.show_diagram(&ctx, DiagramView::All);
    answer(&mut app, 1, database());
    let place = Point::new(-3_210.0, 45.5);
    move_table(&mut app, 0, place);
    let schema = arranged(&mut app).key(0).unwrap().schema.clone();
    app.set_diagram_view(DiagramView::Schema(schema));
    let table = arranged(&mut app);
    let first = (0..).find(|&i| table.key(i).unwrap().id == "c:0").unwrap();
    assert_ne!(corner(&mut app, first), place);
    app.set_diagram_view(DiagramView::All);
    assert_eq!(corner(&mut app, 0), place);
}

#[test]
fn rearranging_forgets_what_was_moved() {
    let (mut app, ctx) = app();
    app.show_diagram(&ctx, DiagramView::All);
    answer(&mut app, 1, database());
    let automatic = corner(&mut app, 2);
    move_table(&mut app, 2, Point::new(-3_210.0, 45.5));
    app.rearrange_diagram();
    assert_eq!(corner(&mut app, 2), automatic);
    app.set_diagram_view(DiagramView::All);
    assert_eq!(corner(&mut app, 2), automatic);
}

#[test]
fn refreshing_keeps_even_what_was_not_saved_and_an_error_keeps_the_drawing() {
    let (mut app, ctx) = app();
    app.show_diagram(&ctx, DiagramView::All);
    answer(&mut app, 1, database());
    let place = Point::new(-3_210.0, 45.5);
    let scene = arranged(&mut app).scene.as_mut().unwrap();
    scene.move_table(2, place);
    app.refresh_diagram();
    answer(&mut app, 1, database());
    assert_eq!(corner(&mut app, 2), place);

    app.refresh_diagram();
    let read_id = reading(&app);
    app.finish_diagram_read(1, read_id, Err("se cayó".into()));
    assert_eq!(corner(&mut app, 2), place);
    assert!(app.diagram.as_ref().unwrap().reading.is_none());
}

#[test]
fn a_diagram_of_another_connection_cannot_be_refreshed() {
    let (mut app, ctx) = app();
    app.show_diagram(&ctx, DiagramView::All);
    answer(&mut app, 1, database());
    connect(&mut app, ConnectionConfig::sqlite_memory("Otra"), 2);
    assert!(!app.can_refresh_diagram());
    app.refresh_diagram();
    assert!(app.diagram.as_ref().unwrap().reading.is_none());
}

#[test]
fn hiding_the_minimap_is_remembered() {
    let (mut app, ctx) = app();
    app.show_sample_diagram(&ctx);
    assert!(app.diagram.as_ref().unwrap().minimap);
    app.toggle_minimap();
    app.show_sample_diagram(&ctx);
    assert!(!app.diagram.as_ref().unwrap().minimap);
}

#[test]
fn a_table_that_grows_respects_what_was_placed_by_hand_and_tells_if_it_cannot() {
    let (mut app, ctx) = app();
    app.show_diagram(&ctx, DiagramView::All);
    answer(&mut app, 1, database());
    let rects = arranged(&mut app).scene.as_ref().unwrap().table_rects();
    let below = Point::new(rects[0].min.x, rects[0].max.y + 10.0);
    let first = rects[0].min;
    move_table(&mut app, 0, first);
    move_table(&mut app, 1, below);

    let mut source = database();
    let columns = source.graph.tables[0].columns.clone();
    source.graph.tables[0].columns.extend(columns);
    app.refresh_diagram();
    answer(&mut app, 1, source);
    assert_eq!(corner(&mut app, 0), first);
    assert_eq!(corner(&mut app, 1), below);
    let warning = app.diagram.as_ref().unwrap().warning.as_ref().unwrap();
    assert!(warning.contains(&database().keys[1].name), "{warning}");
}
