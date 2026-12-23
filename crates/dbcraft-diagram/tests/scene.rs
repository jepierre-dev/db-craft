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
