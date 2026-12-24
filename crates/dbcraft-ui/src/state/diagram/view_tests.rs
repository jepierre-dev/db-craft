use dbcraft_diagram::{DiagramGraph, Relation, Table};

use super::*;
use dbcraft_schema_diagram::Undrawn;

/// ventas.pedidos → public.clientes, and ventas.pagos → ventas.pedidos.
fn source() -> DiagramSource {
    let table = |schema: &str, name: &str| Table {
        schema: schema.into(),
        name: name.into(),
        ..Table::default()
    };
    let relation = |source, target| Relation {
        source,
        target,
        ..Relation::default()
    };
    let mut source = DiagramSource::from_graph(DiagramGraph {
        tables: vec![
            table("ventas", "pedidos"),
            table("public", "clientes"),
            table("ventas", "pagos"),
        ],
        relations: vec![relation(0, 1), relation(2, 0)],
    });
    for (i, key) in source.keys.iter_mut().enumerate() {
        key.id = format!("c:{i}");
    }
    let undrawn = |schema: &str, name: &str, kind| Undrawn {
        schema: schema.into(),
        name: name.into(),
        kind: UndrawnKind::Object(kind),
    };
    source.undrawn = vec![
        undrawn("ventas", "resumen", OpaqueKind::View),
        undrawn("public", "activos", OpaqueKind::View),
        undrawn("", "pgcrypto", OpaqueKind::Extension),
    ];
    source
}

#[test]
fn a_schema_shows_only_its_tables() {
    let source = source();
    let tables = |view: DiagramView| view.tables(&source);
    assert_eq!(tables(DiagramView::All), Some(vec![0, 1, 2]));
    assert_eq!(
        tables(DiagramView::Schema("ventas".into())),
        Some(vec![0, 2])
    );
    // One with nothing but views still has a diagram, which says so.
    assert_eq!(tables(DiagramView::Schema("otro".into())), Some(vec![]));
}

#[test]
fn neighbours_grow_with_the_levels() {
    let source = source();
    let DiagramView::Around { table, .. } = DiagramView::around("public", "clientes") else {
        unreachable!()
    };
    let around = |levels| {
        let table = table.clone();
        DiagramView::Around { table, levels }.tables(&source)
    };
    assert_eq!(around(1), Some(vec![0, 1]));
    assert_eq!(around(2), Some(vec![0, 1, 2]));
    assert_eq!(DiagramView::around("x", "clientes").tables(&source), None);
}

#[test]
fn a_view_follows_its_table_when_it_is_renamed() {
    let mut source = source();
    let view = DiagramView::around("ventas", "pedidos").refreshed(&source);
    let key = view.storage_key(&source);
    assert_eq!(key, "around:1:c:0");
    source.keys[0].name = "ordenes".into();
    let view = view.refreshed(&source);
    assert_eq!(view.storage_key(&source), key);
    let DiagramView::Around { table, .. } = view else {
        unreachable!()
    };
    assert_eq!(table.name, "ordenes");
}

#[test]
fn the_whole_of_a_database_with_one_schema_is_that_schema() {
    let mut source = source();
    let schema = DiagramView::Schema("ventas".into());
    let keys = |s: &DiagramSource| (DiagramView::All.storage_key(s), schema.storage_key(s));
    let (all, ventas) = keys(&source);
    assert_ne!(all, ventas);
    source.schemas = vec![("ventas".into(), 2)];
    let (all, ventas) = keys(&source);
    assert_eq!(all, ventas);
}

#[test]
fn what_is_left_out_belongs_to_the_view() {
    let source = source();
    let left_out = |view: DiagramView| {
        let tables = view.tables(&source).unwrap();
        LeftOut::of(&source, &view, &tables)
    };
    let all = left_out(DiagramView::All);
    assert_eq!((all.total, all.outside), (3, 0));
    assert_eq!(
        all.lines,
        ["1 extensión: pgcrypto", "2 vistas: resumen, activos"]
    );
    // What belongs to no schema is always told.
    let ventas = left_out(DiagramView::Schema("ventas".into()));
    assert_eq!((ventas.total, ventas.outside), (2, 1));
    let around = left_out(DiagramView::around("ventas", "pagos"));
    assert_eq!((around.total, around.outside), (2, 1));
    let around = left_out(DiagramView::around("public", "clientes"));
    assert_eq!((around.total, around.outside), (3, 1));
}

#[test]
fn the_properties_of_an_object_are_told_apart_from_the_objects() {
    let mut source = source();
    source.undrawn.push(Undrawn {
        schema: "ventas".into(),
        name: "resumen".into(),
        kind: UndrawnKind::Object(OpaqueKind::Comment),
    });
    let left_out = LeftOut::of(&source, &DiagramView::All, &[0, 1, 2]);
    assert_eq!(left_out.total, 3);
    assert_eq!(left_out.properties, ["1 comentario: resumen"]);
}

#[test]
fn long_lists_of_names_are_cut() {
    let names = ["a", "b", "c", "d", "e", "f", "g"];
    let kind = UndrawnKind::Object(OpaqueKind::Trigger);
    assert_eq!(line(&kind, &names), "7 triggers: a, b, c, d, e...");
}
