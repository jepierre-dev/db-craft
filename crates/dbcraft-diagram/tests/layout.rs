#[path = "../../dbcraft-schema/tests/common/full_speed.rs"]
mod full_speed;

use std::time::Instant;

use dbcraft_diagram::{
    layout, sample, Column, DiagramGraph, DiagramScene, Layout, Mark, Point, Rect, Relation, Table,
};

fn graph(tables: usize, relations: &[(usize, usize)]) -> DiagramGraph {
    let column = |name: &str| Column {
        name: name.into(),
        data_type: "bigint".into(),
        ..Column::default()
    };
    DiagramGraph {
        tables: (0..tables)
            .map(|i| Table {
                mark: Mark::Same,
                schema: String::new(),
                name: format!("t{i}"),
                columns: vec![column("id"), column("ref")],
            })
            .collect(),
        relations: relations
            .iter()
            .map(|&(source, target)| Relation {
                mark: Mark::Same,
                name: String::new(),
                source,
                source_columns: vec![1],
                target,
                target_columns: vec![0],
            })
            .collect(),
    }
}

fn assert_no_overlap(layout: &Layout) {
    for (i, a) in layout.tables.iter().enumerate() {
        for (j, b) in layout.tables.iter().enumerate().skip(i + 1) {
            assert!(!a.overlaps(b), "tables {i} and {j}: {a:?} {b:?}");
        }
    }
}

/// Every route is orthogonal, leaves from its source and arrives at its target.
fn assert_routes_join_their_tables(graph: &DiagramGraph, layout: &Layout) {
    for (relation, route) in graph.relations.iter().zip(&layout.routes) {
        assert!(route.len() >= 2, "{relation:?}: {route:?}");
        for pair in route.windows(2) {
            assert!(pair[0].x == pair[1].x || pair[0].y == pair[1].y);
        }
        let on_side = |rect: &Rect, p: Point| {
            (p.x == rect.min.x || p.x == rect.max.x) && (rect.min.y..=rect.max.y).contains(&p.y)
        };
        assert!(on_side(&layout.tables[relation.source], route[0]));
        assert!(on_side(
            &layout.tables[relation.target],
            route[route.len() - 1]
        ));
    }
}

fn assert_no_route_over_a_table(layout: &Layout) {
    for (i, route) in layout.routes.iter().enumerate() {
        for pair in route.windows(2) {
            let piece = Rect::from_corners(pair[0], pair[1]);
            for (t, rect) in layout.tables.iter().enumerate() {
                assert!(
                    !piece.touches(&rect.expanded(-1.0)),
                    "route {i} over table {t}"
                );
            }
        }
    }
}

#[test]
fn five_hundred_tables_do_not_overlap_and_no_line_runs_over_them() {
    let graph = sample::synthetic(500, 700);
    let result = layout(&graph);
    assert_no_overlap(&result);
    assert_routes_join_their_tables(&graph, &result);
    assert_no_route_over_a_table(&result);
}

#[test]
fn the_sample_is_laid_out_cleanly() {
    let graph = sample::workshop();
    let result = layout(&graph);
    assert_no_overlap(&result);
    assert_routes_join_their_tables(&graph, &result);
    assert_no_route_over_a_table(&result);
}

#[test]
fn the_same_graph_always_gives_the_same_layout() {
    let first = layout(&sample::synthetic(200, 300));
    for _ in 0..3 {
        assert_eq!(first, layout(&sample::synthetic(200, 300)));
    }
}

#[test]
fn referenced_tables_stay_on_the_left() {
    let result = layout(&graph(4, &[(1, 0), (2, 1), (3, 2)]));
    let x: Vec<f32> = result.tables.iter().map(|r| r.min.x).collect();
    assert!(x.windows(2).all(|w| w[0] < w[1]), "{x:?}");
}

#[test]
fn cycles_are_laid_out() {
    let cases: [&[(usize, usize)]; 4] = [
        &[(0, 1), (1, 0)],
        &[(0, 1), (1, 2), (2, 0)],
        &[(0, 1), (1, 2), (2, 3), (3, 1), (3, 0), (0, 2)],
        &[(0, 1), (0, 1), (1, 0), (2, 0), (2, 1)],
    ];
    for relations in cases {
        let graph = graph(4, relations);
        let result = layout(&graph);
        assert_no_overlap(&result);
        assert_routes_join_their_tables(&graph, &result);
        assert_no_route_over_a_table(&result);
    }
}

#[test]
fn a_self_reference_draws_a_loop_outside_its_table() {
    let mut graph = graph(2, &[(0, 0), (1, 0)]);
    let result = layout(&graph);
    assert_routes_join_their_tables(&graph, &result);
    assert_no_route_over_a_table(&result);
    let farthest = result.routes[0].iter().map(|p| p.x).fold(0.0, f32::max);
    assert!(farthest > result.tables[0].max.x);

    // The degenerate case: a column that references itself.
    graph.relations[0].source_columns = vec![0];
    assert_eq!(layout(&graph).routes[0].len(), 4);
}

#[test]
fn unrelated_groups_do_not_mix() {
    let result = layout(&graph(6, &[(1, 0), (2, 0), (4, 3), (5, 3)]));
    let area = |tables: std::ops::Range<usize>| {
        let rects = result.tables[tables].iter().copied();
        rects.reduce(|a, b| a.union(&b)).unwrap()
    };
    assert!(!area(0..3).overlaps(&area(3..6)));
}

#[test]
fn a_table_referenced_by_hundreds_does_not_make_an_endless_column() {
    let relations: Vec<_> = (1..300).map(|i| (i, 0)).collect();
    let graph = graph(300, &relations);
    let result = layout(&graph);
    assert_no_overlap(&result);
    assert_no_route_over_a_table(&result);
    let bounds = DiagramScene::build(graph).bounds();
    let ratio = bounds.width() / bounds.height();
    assert!((0.4..4.0).contains(&ratio), "{ratio}");
}

#[test]
fn empty_and_broken_graphs_are_accepted() {
    assert_eq!(layout(&DiagramGraph::default()), Layout::default());
    let mut graph = graph(2, &[(0, 9), (9, 0), (1, 0)]);
    graph.relations[2].source_columns = vec![42];
    graph.relations[2].target_columns.clear();
    let result = layout(&graph);
    assert!(result.routes[0].is_empty() && result.routes[1].is_empty());
    assert!(result.routes[2].len() >= 2);
}

#[test]
fn a_very_long_chain_does_not_overflow_the_stack() {
    let relations: Vec<_> = (1..5_000).map(|i| (i, i - 1)).collect();
    assert_no_overlap(&layout(&graph(5_000, &relations)));
}

/// `cargo test --release -p dbcraft-diagram -- --ignored --nocapture`
#[test]
#[ignore = "a measurement, only meaningful in release"]
fn measure_layout() {
    full_speed::ask_for_full_speed();
    let mut times = Vec::new();
    for _ in 0..30 {
        let graph = sample::synthetic(500, 700);
        let start = Instant::now();
        let scene = DiagramScene::build(graph);
        times.push(start.elapsed().as_secs_f64() * 1e3);
        std::hint::black_box(scene);
    }
    times.sort_by(f64::total_cmp);
    println!(
        "500 tables, 700 relations: median {:.2} ms, min {:.2}, max {:.2} ({} runs)",
        times[15],
        times[0],
        times[29],
        times.len()
    );
}
