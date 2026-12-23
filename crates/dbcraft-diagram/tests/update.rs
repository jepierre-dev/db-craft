use dbcraft_diagram::{
    sample, Column, DiagramGraph, DiagramScene, Mark, Place, Point, Rect, Relation, Table,
};

/// A place from when the sizes were not written down.
fn at(corner: Point) -> Place {
    Place {
        corner,
        size: None,
        gives_way: false,
    }
}

fn same_tables(graph: &DiagramGraph) -> Vec<Option<usize>> {
    (0..graph.tables.len()).map(Some).collect()
}

fn table(name: &str) -> Table {
    Table {
        name: name.into(),
        columns: vec![Column {
            name: "id".into(),
            primary_key: true,
            ..Column::default()
        }],
        ..Table::default()
    }
}

fn relation(source: usize, target: usize) -> Relation {
    Relation {
        mark: Mark::Same,
        name: format!("{source}-{target}"),
        source,
        source_columns: vec![0],
        target,
        target_columns: vec![0],
    }
}

/// Every line must start and end on the border of its tables.
fn assert_attached(scene: &DiagramScene) {
    for (i, relation) in scene.graph().relations.iter().enumerate() {
        let route = scene.route(i);
        let rects = scene.table_rects();
        assert!(rects[relation.source].contains(route[0]), "{i}");
        assert!(
            rects[relation.target].contains(route[route.len() - 1]),
            "{i}"
        );
        assert!(route
            .windows(2)
            .all(|w| w[0].x == w[1].x || w[0].y == w[1].y));
    }
}

#[test]
fn saved_positions_are_restored_and_the_rest_keeps_the_automatic_place() {
    let graph = sample::workshop();
    let auto = DiagramScene::build(graph.clone());
    let mut saved = vec![None; graph.tables.len()];
    saved[2] = Some(at(Point::new(-900.0, 333.0)));
    let scene = DiagramScene::build_at(graph, &saved).scene;
    assert_eq!(scene.table_rects()[2].min, Point::new(-900.0, 333.0));
    for i in (0..saved.len()).filter(|&i| i != 2) {
        assert_eq!(scene.table_rects()[i], auto.table_rects()[i]);
    }
    assert_attached(&scene);
}

#[test]
fn a_saved_position_never_hides_another_table() {
    let graph = sample::workshop();
    let auto = DiagramScene::build(graph.clone());
    let mut saved = vec![None; graph.tables.len()];
    // Right on top of the third one.
    saved[2] = Some(at(auto.table_rects()[3].min));
    let scene = DiagramScene::build_at(graph, &saved).scene;
    let rects = scene.table_rects();
    assert_eq!(rects[2].min, auto.table_rects()[3].min);
    for (i, rect) in rects.iter().enumerate() {
        assert!(rects[..i].iter().all(|other| !other.overlaps(rect)), "{i}");
    }
    assert_attached(&scene);
}

#[test]
fn updating_without_changes_leaves_everything_as_it_was() {
    let mut scene = DiagramScene::build(sample::workshop());
    scene.move_table(4, Point::new(5_000.0, -700.0));
    scene.settle(4);
    let graph = scene.graph().clone();
    let updated = scene
        .updated(graph.clone(), &same_tables(&graph), &[], &[])
        .scene;
    assert_eq!(updated.table_rects(), scene.table_rects());
    for i in 0..graph.relations.len() {
        assert_eq!(updated.route(i), scene.route(i));
    }
}

#[test]
fn new_tables_take_free_room_and_nothing_else_moves() {
    let scene = DiagramScene::build(sample::synthetic(60, 90));
    let mut graph = scene.graph().clone();
    let mut previous = same_tables(&graph);
    // One related to an old table, one that hangs from the new one, and one alone.
    for (name, target) in [("n1", Some(7)), ("n2", Some(60)), ("n3", None)] {
        graph.tables.push(table(name));
        previous.push(None);
        if let Some(target) = target {
            graph
                .relations
                .push(relation(graph.tables.len() - 1, target));
        }
    }
    let updated = scene.updated(graph, &previous, &[], &[]).scene;
    let rects = updated.table_rects();
    assert_eq!(&rects[..60], scene.table_rects());
    for new in 60..63 {
        for other in (0..63).filter(|&i| i != new) {
            assert!(!rects[new].overlaps(&rects[other]), "{new} over {other}");
        }
    }
    let far = |a: Rect, b: Rect| (a.center().y - b.center().y).abs();
    assert!(far(rects[60], rects[7]) < 1_500.0, "far from what it uses");
    assert_attached(&updated);
}

#[test]
fn removed_and_reordered_tables_do_not_disturb_the_others() {
    let scene = DiagramScene::build(sample::workshop());
    let old = scene.graph().clone();
    // The same tables, without the first one and backwards.
    let keep: Vec<usize> = (1..old.tables.len()).collect();
    let mut graph = old.subset(&keep);
    graph.tables.reverse();
    let last = graph.tables.len() - 1;
    for relation in &mut graph.relations {
        relation.source = last - relation.source;
        relation.target = last - relation.target;
    }
    let previous: Vec<_> = (0..=last).map(|i| Some(last - i + 1)).collect();
    let updated = scene.updated(graph, &previous, &[], &[]).scene;
    for (i, old) in previous.iter().enumerate() {
        assert_eq!(updated.table_rects()[i], scene.table_rects()[old.unwrap()]);
    }
    assert_attached(&updated);
}

#[test]
fn a_table_with_more_columns_keeps_its_corner_and_its_lines() {
    let scene = DiagramScene::build(sample::workshop());
    let mut graph = scene.graph().clone();
    graph.tables[0].columns.insert(
        0,
        Column {
            name: "nueva".into(),
            ..Column::default()
        },
    );
    for relation in &mut graph.relations {
        if relation.source == 0 {
            relation.source_columns.iter_mut().for_each(|c| *c += 1);
        }
        if relation.target == 0 {
            relation.target_columns.iter_mut().for_each(|c| *c += 1);
        }
    }
    let previous = same_tables(&graph);
    let updated = scene.updated(graph, &previous, &[], &[]).scene;
    let (new, old) = (updated.table_rects()[0], scene.table_rects()[0]);
    assert_eq!(new.min, old.min);
    assert!(new.height() > old.height());
    assert_attached(&updated);
}

#[test]
fn updating_from_an_empty_diagram_places_everything() {
    let empty = DiagramScene::build(DiagramGraph::default());
    let graph = sample::workshop();
    let updated = empty
        .updated(graph.clone(), &vec![None; graph.tables.len()], &[], &[])
        .scene;
    let auto = DiagramScene::build(graph);
    assert_eq!(updated.table_rects(), auto.table_rects());
}

#[test]
fn many_new_tables_without_relations_do_not_make_a_column() {
    let scene = DiagramScene::build(sample::workshop());
    let mut graph = scene.graph().clone();
    let mut previous = same_tables(&graph);
    for i in 0..100 {
        graph.tables.push(table(&format!("suelta_{i}")));
        previous.push(None);
    }
    let updated = scene.updated(graph, &previous, &[], &[]).scene;
    let grown = updated.bounds().height() - scene.bounds().height();
    assert!(grown < 3_000.0, "{grown}");
    let rects = updated.table_rects();
    for new in scene.table_rects().len()..rects.len() {
        assert!((0..new).all(|other| !rects[new].overlaps(&rects[other])));
    }
}

#[test]
fn a_new_table_known_only_by_another_new_one_goes_next_to_it() {
    let scene = DiagramScene::build(sample::synthetic(60, 90));
    let mut graph = scene.graph().clone();
    let mut previous = same_tables(&graph);
    graph.tables.extend([table("seguros"), table("polizas")]);
    previous.extend([None, None]);
    graph.relations.extend([relation(61, 60), relation(61, 7)]);
    let updated = scene.updated(graph, &previous, &[], &[]).scene;
    let rects = updated.table_rects();
    let distance = (rects[60].center().y - rects[61].center().y).abs();
    assert!(distance < 1_500.0, "{distance}");
}

/// `table` with more columns, and where the scene says each one was.
fn grown(scene: &DiagramScene, table: usize, columns: usize) -> DiagramGraph {
    let mut graph = scene.graph().clone();
    let new = (0..columns).map(|i| Column {
        name: format!("nueva_{i}"),
        ..Column::default()
    });
    graph.tables[table].columns.extend(new);
    graph
}

fn overlapping(rects: &[Rect]) -> Vec<(usize, usize)> {
    let pairs = (0..rects.len()).flat_map(|a| (a + 1..rects.len()).map(move |b| (a, b)));
    pairs
        .filter(|&(a, b)| rects[a].overlaps(&rects[b]))
        .collect()
}

/// Three loose tables, one under the other.
fn column_of_tables(gap: f32) -> DiagramScene {
    let graph = DiagramGraph {
        tables: vec![table("a"), table("b"), table("c")],
        ..DiagramGraph::default()
    };
    let height = DiagramScene::build(graph.clone()).table_rects()[0].height();
    let corners: Vec<_> = (0..3)
        .map(|i| Some(at(Point::new(0.0, i as f32 * (height + gap)))))
        .collect();
    DiagramScene::build_at(graph, &corners).scene
}

#[test]
fn a_table_that_grows_over_another_pushes_it_the_minimum() {
    let scene = column_of_tables(200.0);
    let graph = grown(&scene, 0, 12);
    let updated = scene.updated(graph.clone(), &same_tables(&graph), &[], &[]);
    let (rects, old) = (updated.scene.table_rects(), scene.table_rects());
    assert!(updated.pushed.is_empty());
    assert!(overlapping(rects).is_empty());
    // The one that has grown keeps its corner, and nobody else has to move.
    assert_eq!((rects[0].min, rects[2].min), (old[0].min, old[2].min));
    let shift = rects[1].min.y - old[1].min.y;
    let needed = rects[0].height() - old[0].height() - 200.0;
    assert!(
        shift > needed && shift <= needed + 40.0,
        "{shift} for {needed}"
    );
}

#[test]
fn what_was_placed_by_hand_stays_and_the_other_one_makes_room() {
    let scene = column_of_tables(40.0);
    let graph = grown(&scene, 0, 8);
    for by_hand in [[true, false, false], [false, true, true]] {
        let updated = scene.updated(graph.clone(), &same_tables(&graph), &by_hand, &[]);
        assert!(updated.pushed.is_empty());
        let rects = updated.scene.table_rects();
        assert!(overlapping(rects).is_empty());
        for i in (0..3).filter(|&i| by_hand[i]) {
            assert_eq!(rects[i].min, scene.table_rects()[i].min);
        }
    }
}

#[test]
fn if_all_were_placed_by_hand_the_one_that_has_not_grown_moves_the_minimum_and_it_is_told() {
    let scene = column_of_tables(40.0);
    let graph = grown(&scene, 0, 3);
    let updated = scene.updated(graph.clone(), &same_tables(&graph), &[true; 3], &[]);
    let rects = updated.scene.table_rects();
    assert_eq!(rects[0].min, scene.table_rects()[0].min);
    assert_eq!(overlapping(rects), []);
    assert_eq!(updated.pushed[0], (0, 1));
}

#[test]
fn a_table_that_grew_since_it_was_saved_does_not_cover_another() {
    let scene = column_of_tables(40.0);
    let graph = grown(&scene, 0, 3);
    let saved: Vec<_> = scene
        .table_rects()
        .iter()
        .map(|r| Some((*r).into()))
        .collect();
    let opened = DiagramScene::build_at(graph, &saved);
    let rects = opened.scene.table_rects();
    assert_eq!(rects[0].min, scene.table_rects()[0].min);
    assert_eq!(overlapping(rects), []);
    assert_eq!(opened.pushed[0], (0, 1));
}

#[test]
fn the_one_that_gives_way_is_the_one_that_moves_and_only_if_they_meet() {
    let mut scene = column_of_tables(40.0);
    scene.move_table(1, Point::new(10.0, 10.0));
    let mut saved: Vec<Option<Place>> = scene
        .table_rects()
        .iter()
        .map(|r| Some((*r).into()))
        .collect();
    for (table, moves) in [(0, true), (1, true), (2, false)] {
        saved.iter_mut().flatten().for_each(|p| p.gives_way = false);
        saved[table].as_mut().unwrap().gives_way = true;
        let opened = DiagramScene::build_at(scene.graph().clone(), &saved);
        let (rects, old) = (opened.scene.table_rects(), scene.table_rects());
        assert_eq!(overlapping(rects).is_empty(), moves);
        for i in (0..3).filter(|&i| !moves || i != table) {
            assert_eq!(rects[i].min, old[i].min);
        }
    }
}

#[test]
fn what_was_saved_one_over_the_other_opens_like_that() {
    let mut scene = column_of_tables(40.0);
    scene.move_table(1, Point::new(10.0, 10.0));
    let saved: Vec<_> = scene
        .table_rects()
        .iter()
        .map(|r| Some((*r).into()))
        .collect();
    let opened = DiagramScene::build_at(grown(&scene, 0, 1), &saved);
    assert!(opened.pushed.is_empty());
    assert_eq!(opened.scene.table_rects()[1], scene.table_rects()[1]);
}

#[test]
fn tables_that_somebody_left_one_over_the_other_stay_like_that() {
    let mut scene = column_of_tables(40.0);
    scene.move_table(1, Point::new(10.0, 10.0));
    let graph = grown(&scene, 2, 1);
    let updated = scene.updated(graph.clone(), &same_tables(&graph), &[], &[]);
    assert!(updated.pushed.is_empty());
    assert_eq!(updated.scene.table_rects()[1], scene.table_rects()[1]);
}

#[test]
fn in_a_dense_diagram_everything_that_grows_finds_room() {
    let scene = DiagramScene::build(sample::synthetic(120, 180));
    let mut graph = scene.graph().clone();
    for table in (0..120).step_by(3) {
        let columns = graph.tables[table].columns.clone();
        graph.tables[table].columns.extend(columns);
    }
    let updated = scene.updated(graph.clone(), &same_tables(&graph), &[], &[]);
    assert!(updated.pushed.is_empty());
    assert_eq!(overlapping(updated.scene.table_rects()), []);
    assert_attached(&updated.scene);
}

#[test]
fn what_goes_away_leaves_no_trace_and_the_rest_does_not_move() {
    use dbcraft_diagram::Mark;
    let mut graph = DiagramGraph {
        tables: vec![table("a"), table("b"), table("gone")],
        relations: vec![relation(1, 0), relation(2, 0), relation(1, 2)],
    };
    graph.tables[2].mark = Mark::Removed;
    let column = |name: &str, mark| dbcraft_diagram::Column {
        name: name.into(),
        mark,
        ..Default::default()
    };
    graph.tables[0].columns = vec![column("old", Mark::Removed), column("id", Mark::Same)];
    graph.relations[0].target_columns = vec![1];
    let scene = DiagramScene::build(graph);
    let left = scene.without_removed();
    let names: Vec<&str> = left.graph().tables.iter().map(|t| &*t.name).collect();
    assert_eq!(names, ["a", "b"]);
    assert_eq!(left.graph().tables[0].columns.len(), 1);
    assert_eq!(left.graph().relations.len(), 1);
    assert_eq!(left.graph().relations[0].target_columns, [0]);
    for i in 0..2 {
        assert_eq!(left.table_rects()[i].min, scene.table_rects()[i].min);
    }
    assert_attached(&left);
}

#[test]
fn a_new_table_goes_where_it_is_wanted_or_as_close_as_it_fits() {
    let scene = DiagramScene::build(sample::workshop());
    let mut graph = scene.graph().clone();
    let mut previous = same_tables(&graph);
    graph.tables.extend([table("libre"), table("encima")]);
    previous.extend([None, None]);
    let mut wanted = vec![None; graph.tables.len()];
    let taken = scene.table_rects()[2];
    let empty = Point::new(taken.min.x, scene.bounds().max.y + 900.0);
    let last = wanted.len() - 1;
    (wanted[last - 1], wanted[last]) = (Some(empty), Some(taken.min));
    let updated = scene.updated(graph, &previous, &[], &wanted).scene;
    let rects = updated.table_rects();
    assert_eq!(rects[last - 1].min, empty);
    assert_eq!(overlapping(rects), []);
    let far = (rects[last].min.x - taken.min.x).abs() + (rects[last].min.y - taken.min.y).abs();
    assert!(far < 1_200.0, "{far}");
}
