use dbcraft_diagram::{sample, DiagramGraph, Relation, Table};

/// a <- b <- c <- d, e -> e and f alone.
fn chain() -> DiagramGraph {
    let table = |name: &str| Table {
        name: name.into(),
        ..Table::default()
    };
    let relation = |source, target| Relation {
        name: format!("{source}-{target}"),
        source,
        target,
        ..Relation::default()
    };
    DiagramGraph {
        tables: ["a", "b", "c", "d", "e", "f"].map(table).into(),
        relations: vec![
            relation(1, 0),
            relation(2, 1),
            relation(3, 2),
            relation(4, 4),
        ],
    }
}

#[test]
fn each_level_adds_the_tables_one_relation_further_in_both_directions() {
    let graph = chain();
    assert_eq!(graph.around(1, 0), [1]);
    assert_eq!(graph.around(1, 1), [0, 1, 2]);
    assert_eq!(graph.around(1, 2), [0, 1, 2, 3]);
    assert_eq!(graph.around(1, 3), [0, 1, 2, 3]);
    assert_eq!(graph.around(4, 3), [4]);
    assert_eq!(graph.around(5, 3), [5]);
}

#[test]
fn neighbours_of_a_missing_table_are_none_and_wrong_relations_do_not_panic() {
    let mut graph = chain();
    graph.relations.push(Relation {
        source: 5,
        target: 90,
        ..Relation::default()
    });
    assert!(graph.around(90, 2).is_empty());
    assert_eq!(graph.around(5, 2), [5]);
}

#[test]
fn a_subset_keeps_the_relations_whose_two_ends_stay() {
    let graph = chain();
    let part = graph.subset(&[1, 2, 4]);
    let names: Vec<&str> = part.tables.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["b", "c", "e"]);
    let ends: Vec<_> = part
        .relations
        .iter()
        .map(|r| (r.name.as_str(), r.source, r.target))
        .collect();
    assert_eq!(ends, [("2-1", 1, 0), ("4-4", 2, 2)]);
}

#[test]
fn a_subset_with_everything_is_the_same_graph() {
    let graph = sample::workshop();
    let all: Vec<usize> = (0..graph.tables.len()).collect();
    assert_eq!(graph.subset(&all), graph);
}
