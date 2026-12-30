use std::time::{Duration, Instant};

use dbcraft_core::services::MigrationGuard;
use dbcraft_core::{ConnectionConfig, DriverRegistry, EngineKind, RowPool, ServerInfo};
use dbcraft_diagram::sample;
use dbcraft_storage::AppStore;

use super::*;
use crate::app::ActiveConnection;

/// The app connected to a database that only answers what each test makes it answer.
pub fn app() -> (DbCraftApp, egui::Context) {
    let ctx = crate::test_frames::context();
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
        guard: MigrationGuard::open(&config),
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

pub fn answer(app: &mut DbCraftApp, epoch: Epoch, source: DiagramSource) {
    let read_id = reading(app);
    app.finish_diagram_read(epoch, read_id, Ok(DiagramRead::Changed(source)));
}

/// Waits for the arrangement, which is made on another thread.
pub fn arranged(app: &mut DbCraftApp) -> &mut DiagramState {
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
    app.finish_diagram_read(1, late, Ok(DiagramRead::Changed(database())));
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
    app.finish_diagram_read(1, first, Ok(DiagramRead::Changed(database())));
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
    let diagram = app.diagram.as_ref().unwrap();
    assert!(diagram.reading.is_none());
    // It is said for as long as what is drawn is the old one, and going back to it loses nothing.
    assert!(diagram.error.as_ref().unwrap().contains("se cayó"));
    assert!(app.has_open_diagram(&DiagramView::All));
    app.refresh_diagram();
    answer(&mut app, 1, database());
    assert_eq!(app.diagram.as_ref().unwrap().error, None);

    app.refresh_diagram();
    let read_id = reading(&app);
    app.finish_diagram_read(1, read_id, Err("se cayó".into()));
    app.refresh_diagram();
    let read_id = reading(&app);
    app.finish_diagram_read(1, read_id, Ok(DiagramRead::Unchanged));
    assert_eq!(app.diagram.as_ref().unwrap().error, None);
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

/// The first table twice as tall.
fn grown() -> DiagramSource {
    let mut source = database();
    let columns = source.graph.tables[0].columns.clone();
    source.graph.tables[0].columns.extend(columns);
    source
}

fn reopen(app: &mut DbCraftApp, ctx: &egui::Context, source: DiagramSource) {
    app.close_diagram();
    app.show_diagram(ctx, DiagramView::All);
    answer(app, 1, source);
}

fn rect(app: &mut DbCraftApp, table: usize) -> Rect {
    arranged(app).scene.as_ref().unwrap().table_rects()[table]
}

fn overlaps(app: &mut DbCraftApp) -> usize {
    let rects = arranged(app).scene.as_ref().unwrap().table_rects().to_vec();
    let over = |i: usize| rects[..i].iter().filter(|r| r.overlaps(&rects[i])).count();
    (0..rects.len()).map(over).sum()
}

fn saved(app: &mut DbCraftApp, id: &str) -> DiagramPosition {
    let all = app.with_positions(|store, id, view| store.diagram_positions(id, view));
    let mut all = all.unwrap().into_iter();
    all.find(|p| p.object_id == id).unwrap()
}

/// Leaves the second table right under the first one, both by hand. Returns their corners.
fn one_under_the_other(app: &mut DbCraftApp) -> (Point, Point) {
    let first = rect(app, 0);
    move_table(app, 0, first.min);
    let below = Point::new(first.min.x, first.max.y + 10.0);
    move_table(app, 1, below);
    (first.min, below)
}

#[test]
fn making_room_for_a_table_that_grows_is_told_and_does_not_change_what_the_user_saved() {
    // While the diagram is open, and with the app closed.
    for is_open in [true, false] {
        let (mut app, ctx) = app();
        app.show_diagram(&ctx, DiagramView::All);
        answer(&mut app, 1, database());
        let (first, below) = one_under_the_other(&mut app);
        let before = (saved(&mut app, "c:0"), saved(&mut app, "c:1"));
        if is_open {
            app.refresh_diagram();
            answer(&mut app, 1, grown());
        } else {
            reopen(&mut app, &ctx, grown());
        }
        assert_eq!((corner(&mut app, 0), overlaps(&mut app)), (first, 0));
        assert_ne!(corner(&mut app, 1), below);
        let warning = app.diagram.as_ref().unwrap().warning.clone().unwrap();
        assert!(warning.contains(&database().keys[1].name), "{warning}");

        // Not even by drawing it.
        crate::test_frames::draw(&ctx, egui::RawInput::default(), |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let p = crate::theme::Palette::dark();
                crate::views::diagram::render_diagram_view(&mut app, ui, &p);
            });
        });
        let after = (saved(&mut app, "c:0"), saved(&mut app, "c:1"));
        assert_eq!(after, before);
        // Without the reason to be somewhere else, it is back where the user left it.
        reopen(&mut app, &ctx, database());
        assert_eq!(corner(&mut app, 1), below);
        assert_eq!(app.diagram.as_ref().unwrap().warning, None);
    }
}

#[test]
fn a_table_that_made_room_is_saved_when_the_user_moves_it() {
    let (mut app, ctx) = app();
    app.show_diagram(&ctx, DiagramView::All);
    answer(&mut app, 1, database());
    one_under_the_other(&mut app);
    reopen(&mut app, &ctx, grown());
    let chosen = Point::new(-3_210.0, 45.0);
    move_table(&mut app, 1, chosen);
    reopen(&mut app, &ctx, grown());
    assert_eq!((corner(&mut app, 1), overlaps(&mut app)), (chosen, 0));
    assert_eq!(app.diagram.as_ref().unwrap().warning, None);
}

#[test]
fn moving_the_table_that_grew_does_not_lose_the_place_of_the_one_that_made_room() {
    let (mut app, ctx) = app();
    app.show_diagram(&ctx, DiagramView::All);
    answer(&mut app, 1, database());
    let (first, below) = one_under_the_other(&mut app);
    reopen(&mut app, &ctx, grown());
    // A little, still over the place of the other one.
    let near = Point::new(first.x + 5.0, first.y);
    move_table(&mut app, 0, near);
    let kept = saved(&mut app, "c:1");
    assert_eq!(Point::new(kept.x, kept.y), below);
    reopen(&mut app, &ctx, grown());
    assert_eq!((corner(&mut app, 0), overlaps(&mut app)), (near, 0));
    // And away from it.
    move_table(&mut app, 0, Point::new(-3_210.0, 45.0));
    reopen(&mut app, &ctx, grown());
    assert_eq!(corner(&mut app, 1), below);
}

#[test]
fn a_table_with_another_identity_keeps_the_place_that_the_user_gave_it() {
    let (mut app, ctx) = app();
    app.show_diagram(&ctx, DiagramView::All);
    answer(&mut app, 1, database());
    let (_, below) = one_under_the_other(&mut app);
    reopen(&mut app, &ctx, grown());
    let (was, rect) = (database().keys[1].clone(), rect(&mut app, 1));
    let key = TableKey {
        id: "c:nueva".into(),
        name: "renombrada".into(),
        ..was.clone()
    };
    app.keep_places(vec![KeptPlace { was, key, rect }]);
    let kept = saved(&mut app, "c:nueva");
    assert_eq!((kept.x, kept.y), (below.x, below.y));
    assert_eq!(kept.table, "renombrada");
    let all = app.with_positions(|store, id, view| store.diagram_positions(id, view));
    assert_eq!(all.unwrap().len(), 2, "the old name has no place any more");
}

#[test]
fn a_table_that_comes_back_does_not_land_on_the_one_that_took_its_place() {
    let (mut app, ctx) = app();
    app.show_diagram(&ctx, DiagramView::All);
    answer(&mut app, 1, database());
    let place = Point::new(-3_210.0, 45.0);
    move_table(&mut app, 0, place);

    // The table goes away, and another one is left where it was.
    let mut without = database();
    let kept: Vec<usize> = (1..without.graph.tables.len()).collect();
    without.graph = without.graph.subset(&kept);
    without.keys.remove(0);
    app.refresh_diagram();
    answer(&mut app, 1, without);
    let near = Point::new(place.x + 20.0, place.y + 10.0);
    move_table(&mut app, 0, near);

    app.refresh_diagram();
    answer(&mut app, 1, database());
    assert_eq!((corner(&mut app, 1), overlaps(&mut app)), (near, 0));
    reopen(&mut app, &ctx, database());
    assert_eq!((corner(&mut app, 1), overlaps(&mut app)), (near, 0));
}

#[test]
fn what_the_user_leaves_one_over_the_other_opens_like_that() {
    let (mut app, ctx) = app();
    app.show_diagram(&ctx, DiagramView::All);
    answer(&mut app, 1, database());
    let place = Point::new(-3_210.0, 45.0);
    move_table(&mut app, 0, place);
    // It grows with free room under it, and then another one is left over the new part.
    app.refresh_diagram();
    answer(&mut app, 1, grown());
    let bottom = rect(&mut app, 0).max.y - 20.0;
    let over = Point::new(place.x + 30.0, bottom);
    move_table(&mut app, 1, over);
    reopen(&mut app, &ctx, grown());
    assert_eq!((corner(&mut app, 0), corner(&mut app, 1)), (place, over));
    assert_eq!(app.diagram.as_ref().unwrap().warning, None);
}

#[test]
fn a_failed_refresh_is_said_whatever_is_done_with_the_old_drawing() {
    let (mut app, ctx) = app();
    app.show_diagram(&ctx, DiagramView::All);
    answer(&mut app, 1, database());
    app.refresh_diagram();
    let read_id = reading(&app);
    app.finish_diagram_read(1, read_id, Err("se cayó".into()));
    let has_failed = |app: &DbCraftApp| app.diagram.as_ref().unwrap().error.is_some();

    app.rearrange_diagram();
    assert!(has_failed(&app));
    let schema = arranged(&mut app).key(0).unwrap().schema.clone();
    app.set_diagram_view(DiagramView::Schema(schema));
    assert!(has_failed(&app));
    app.refresh_diagram();
    app.abandon_diagram_read();
    assert!(has_failed(&app));

    app.refresh_diagram();
    answer(&mut app, 1, database());
    assert!(!has_failed(&app));
}
