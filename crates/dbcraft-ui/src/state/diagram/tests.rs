use std::sync::mpsc;

use dbcraft_diagram::{sample, DiagramGraph};

use super::*;

const SIZE: Point = Point::new(1_000.0, 700.0);

/// A diagram and the channel that says when an arrangement ends.
fn state(view: DiagramView) -> (DiagramState, Receiver<()>) {
    let (sender, receiver) = mpsc::sync_channel(8);
    let wake = Arc::new(move || {
        let _ = sender.send(());
    });
    (DiagramState::new("tienda", view, wake), receiver)
}

fn place(x: f32, y: f32) -> Place {
    Place {
        corner: Point::new(x, y),
        size: None,
        gives_way: false,
    }
}

fn finish(state: &mut DiagramState, done: &Receiver<()>) {
    done.recv().unwrap();
    state.poll();
}

fn ready() -> (DiagramState, Receiver<()>) {
    let (mut state, done) = state(DiagramView::All);
    assert!(state.receive(DiagramSource::from_graph(sample::workshop())));
    state.draw(Vec::new(), false);
    finish(&mut state, &done);
    (state, done)
}

fn names(state: &DiagramState) -> Vec<&str> {
    let tables = &state.scene.as_ref().unwrap().graph().tables;
    tables.iter().map(|t| t.name.as_str()).collect()
}

fn rect(state: &DiagramState, name: &str) -> dbcraft_diagram::Rect {
    let i = names(state).iter().position(|n| *n == name).unwrap();
    state.scene.as_ref().unwrap().table_rects()[i]
}

#[test]
fn the_arrangement_arrives_from_another_thread() {
    let (state, _) = ready();
    assert!(state.scene.is_some() && state.error.is_none() && !state.is_arranging());
    assert!(state.fit_pending);
}

#[test]
fn a_trip_ends_exactly_at_its_destination() {
    let (mut state, _) = ready();
    state.go_to(3, SIZE, 10.0);
    assert!(state.advance_flight(10.1, SIZE));
    assert!(!state.advance_flight(11.0, SIZE));
    let rect = state.scene.as_ref().unwrap().table_rects()[3];
    let center = state.camera.visible(SIZE).center();
    assert!((center.x - rect.center().x).abs() < 0.01);
    assert!((center.y - rect.center().y).abs() < 0.01);
    assert_eq!(state.selected, Some(3));
}

#[test]
fn search_puts_first_the_names_that_start_with_it() {
    let (mut state, _) = ready();
    let found = |state: &DiagramState| -> Vec<String> {
        let found = state.matches().into_iter();
        found.map(|i| state.key(i).unwrap().name.clone()).collect()
    };
    state.search = " PEDIDO".into();
    assert_eq!(found(&state), ["pedidos", "lineas_pedido"]);
    state.search = "almacen.l".into();
    assert_eq!(found(&state), ["lotes"]);
    state.search = "  ".into();
    assert!(found(&state).is_empty());
}

#[test]
fn saved_positions_are_used_by_identity_and_then_by_name() {
    let mut source = DiagramSource::from_graph(sample::workshop());
    for (i, key) in source.keys.iter_mut().enumerate() {
        key.id = format!("c:{i}");
    }
    let (renamed, recreated) = (source.keys[1].clone(), source.keys[2].clone());
    let saved = vec![
        (
            TableKey {
                name: "nombre_anterior".into(),
                ..renamed.clone()
            },
            place(-1_000.0, 5.0),
        ),
        (
            TableKey {
                id: "c:otra".into(),
                ..recreated.clone()
            },
            place(-2_000.0, 6.0),
        ),
    ];
    let (mut state, done) = state(DiagramView::All);
    state.receive(source);
    state.draw(saved, false);
    finish(&mut state, &done);
    assert_eq!(rect(&state, &renamed.name).min, Point::new(-1_000.0, 5.0));
    assert_eq!(rect(&state, &recreated.name).min, Point::new(-2_000.0, 6.0));
}

#[test]
fn refreshing_keeps_positions_camera_and_selection() {
    let (mut state, done) = ready();
    state.fit_pending = false;
    let scene = state.scene.as_mut().unwrap();
    scene.move_table(5, Point::new(4_000.0, 4_000.0));
    let selected = names(&state)[5].to_string();
    let (other, camera) = (names(&state)[6].to_string(), state.camera);
    let old = rect(&state, &other);
    state.selected = Some(5);

    // The database lost its first table and gained one.
    let mut graph = sample::workshop();
    let keep: Vec<usize> = (1..graph.tables.len()).collect();
    graph = graph.subset(&keep);
    graph.tables.push(dbcraft_diagram::Table {
        name: "recien_creada".into(),
        ..Default::default()
    });
    assert!(state.receive(DiagramSource::from_graph(graph)));
    state.draw_in_place();
    finish(&mut state, &done);

    assert_eq!(rect(&state, &selected).min, Point::new(4_000.0, 4_000.0));
    assert_eq!(rect(&state, &other), old);
    assert!(names(&state).contains(&"recien_creada"));
    assert_eq!(names(&state)[state.selected.unwrap()], selected);
    assert_eq!(state.camera, camera);
    assert!(!state.fit_pending);
}

#[test]
fn many_tables_are_not_drawn_until_the_user_says_so() {
    let many = MANY_TABLES + 1;
    let (mut state, done) = state(DiagramView::All);
    state.receive(DiagramSource::from_graph(sample::synthetic(many, many)));
    state.draw(Vec::new(), false);
    assert_eq!(state.too_many, Some(many));
    assert!(!state.is_arranging() && state.scene.is_none());
    state.draw(Vec::new(), true);
    finish(&mut state, &done);
    assert_eq!(state.too_many, None);
    assert_eq!(names(&state).len(), many);
}

#[test]
fn exactly_the_limit_is_drawn_without_asking() {
    let (mut state, _done) = state(DiagramView::All);
    let graph = sample::synthetic(MANY_TABLES, MANY_TABLES);
    state.receive(DiagramSource::from_graph(graph));
    state.draw(Vec::new(), false);
    assert!(state.is_arranging());
}

#[test]
fn a_view_about_a_table_that_is_not_drawn_becomes_its_schema() {
    let (mut state, _done) = state(DiagramView::around("ventas", "una_vista"));
    assert!(!state.receive(DiagramSource::from_graph(sample::workshop())));
    assert_eq!(state.view, DiagramView::Schema("ventas".into()));
}

#[test]
fn the_schema_is_written_only_when_there_are_several() {
    let (mut state, done) = ready();
    let schemas = |state: &DiagramState| {
        let tables = &state.scene.as_ref().unwrap().graph().tables;
        tables.iter().filter(|t| !t.schema.is_empty()).count()
    };
    assert_eq!(schemas(&state), names(&state).len());
    state.view = DiagramView::Schema("ventas".into());
    state.draw(Vec::new(), false);
    finish(&mut state, &done);
    assert!(!names(&state).is_empty());
    assert_eq!(schemas(&state), 0);
}

#[test]
fn an_empty_database_is_drawn_empty() {
    let (mut state, done) = state(DiagramView::All);
    state.receive(DiagramSource::from_graph(DiagramGraph::default()));
    state.draw(Vec::new(), false);
    finish(&mut state, &done);
    assert!(names(&state).is_empty() && state.error.is_none());
}
