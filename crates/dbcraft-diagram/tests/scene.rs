#[path = "../../dbcraft-schema/tests/common/full_speed.rs"]
mod full_speed;

use dbcraft_diagram::{sample, DiagramScene, Point, Rect};

#[test]
fn area_queries_match_a_full_search() {
    let scene = DiagramScene::build(sample::synthetic(120, 180));
    let bounds = scene.bounds();
    for step in 0..20 {
        let t = step as f32 / 20.0;
        let area = Rect::new(
            bounds.min.x + bounds.width() * t,
            bounds.min.y + bounds.height() * (1.0 - t),
            900.0,
            600.0,
        );
        let tables: Vec<usize> = (0..120)
            .filter(|&i| scene.table_rects()[i].touches(&area))
            .collect();
        assert_eq!(scene.tables_in(area), tables);
        let relations: Vec<usize> = (0..180)
            .filter(|&i| {
                let mut pieces = scene.route(i).windows(2);
                pieces.any(|w| Rect::from_corners(w[0], w[1]).touches(&area))
            })
            .collect();
        assert_eq!(scene.relations_in(area), relations);
    }
}

#[test]
fn a_moved_table_is_found_only_in_its_new_place_with_its_lines_attached() {
    let mut scene = DiagramScene::build(sample::workshop());
    let old = scene.table_rects()[0];
    scene.move_table(0, Point::new(-5_000.0, 40.0));
    let new = scene.table_rects()[0];
    assert_eq!(scene.table_at(new.center()), Some(0));
    assert_ne!(scene.table_at(old.center()), Some(0));
    assert!(scene.bounds().min.x <= -5_000.0);

    let ids: Vec<usize> = scene.relations_of(0).map(|(i, _)| i).collect();
    assert!(!ids.is_empty());
    for id in ids {
        let relation = &scene.graph().relations[id];
        let route = scene.route(id);
        let end = if relation.source == 0 {
            route[0]
        } else {
            route[route.len() - 1]
        };
        assert!(new.contains(end));
        assert!(scene.relations_in(new.expanded(1.0)).contains(&id));
    }
}

#[test]
fn an_empty_scene_has_no_size() {
    let scene = DiagramScene::build(Default::default());
    assert_eq!(scene.bounds(), Rect::default());
    assert_eq!(scene.table_at(Point::default()), None);
}

/// Lines over a table, as `(relation, table)`.
fn covered(scene: &DiagramScene) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    for relation in 0..scene.graph().relations.len() {
        for pair in scene.route(relation).windows(2) {
            let piece = Rect::from_corners(pair[0], pair[1]);
            let tables = scene.tables_in(piece).into_iter();
            let over = tables.filter(|&t| piece.touches(&scene.table_rects()[t].expanded(-1.0)));
            found.extend(over.map(|t| (relation, t)));
        }
    }
    found
}

/// Tables dropped in the free room under the drawing, a few of them in the way of the others.
fn moved_around(scene: &mut DiagramScene, times: usize) {
    let bounds = scene.bounds();
    for i in 0..times {
        let table = i * 7 % scene.table_rects().len();
        let column = (i % 10) as f32 * 380.0;
        let row = (i / 10) as f32 * 900.0;
        let corner = Point::new(bounds.min.x + column, bounds.max.y + 80.0 + row);
        scene.move_table(table, corner);
        scene.settle(table);
    }
}

#[test]
fn a_dropped_table_has_no_line_over_or_under_any_other() {
    let mut scene = DiagramScene::build(sample::workshop());
    moved_around(&mut scene, 6);
    assert_eq!(covered(&scene), []);
}

#[test]
fn a_table_dropped_on_the_line_of_others_makes_it_go_around() {
    let mut scene = DiagramScene::build(sample::workshop());
    let bounds = scene.bounds();
    // Two related tables far away from everything else, and a third one left in between.
    let relations = &scene.graph().relations;
    let relation = relations.iter().position(|r| r.source != r.target).unwrap();
    let (source, target) = (relations[relation].source, relations[relation].target);
    let other = (0..).find(|t| ![source, target].contains(t)).unwrap();
    let y = bounds.max.y + 500.0;
    for (table, x) in [(target, 0.0), (source, 1_200.0)] {
        scene.move_table(table, Point::new(x, y));
        scene.settle(table);
    }
    assert!(scene.route(relation).len() <= 4);
    let corner = Point::new(600.0, y - 20.0);
    scene.move_table(other, corner);
    assert!(covered(&scene).contains(&(relation, other)));
    scene.settle(other);
    assert_eq!(covered(&scene), []);
    assert!(scene.route(relation).len() > 4);
}

#[test]
fn the_arrows_lead_to_the_table_on_that_side() {
    let mut scene = DiagramScene::build(sample::workshop());
    let far = |i: usize| Point::new(i as f32 * 10_000.0, -50_000.0);
    for i in 0..3 {
        scene.move_table(i, far(i));
    }
    assert_eq!(scene.next_table(0, (1.0, 0.0)), Some(1));
    assert_eq!(scene.next_table(1, (-1.0, 0.0)), Some(0));
    assert_eq!(scene.next_table(0, (-1.0, 0.0)), None);
    assert_eq!(scene.next_table(0, (0.0, -1.0)), None);
    assert!(scene.next_table(0, (0.0, 1.0)).is_some());
}

/// `cargo test --release -p dbcraft-diagram --test scene -- --ignored --nocapture`
#[test]
#[ignore = "measurement"]
fn measure_going_around() {
    full_speed::ask_for_full_speed();
    for (tables, relations) in [(100, 150), (500, 700)] {
        let mut scene = DiagramScene::build(sample::synthetic(tables, relations));
        let mut worst = std::time::Duration::ZERO;
        let bounds = scene.bounds();
        let start = std::time::Instant::now();
        for i in 0..60 {
            let table = i * 7 % tables;
            let t = i as f32 / 60.0;
            let x = bounds.min.x + bounds.width() * t;
            let y = bounds.min.y + bounds.height() * ((i * 13 % 60) as f32 / 60.0);
            scene.move_table(table, Point::new(x, y));
            let one = std::time::Instant::now();
            scene.settle(table);
            worst = worst.max(one.elapsed());
        }
        let mean = start.elapsed() / 60;
        let left = covered(&scene).len();
        println!("{tables} tables: mean {mean:?}, worst {worst:?}, still covered {left}");
    }
}
