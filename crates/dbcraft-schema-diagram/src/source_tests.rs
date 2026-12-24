use dbcraft_core::domain::schema as model;
use dbcraft_core::domain::schema::{
    ColumnType, Constraint, ForeignKey, Index, IndexPart, LogicalType, OpaqueObject, QualifiedName,
    ReferentialAction, TableOption,
};

use super::*;

fn id(name: &str) -> ObjectId {
    ObjectId::from_name(name)
}

fn column(name: &str, native: &str) -> model::Column {
    model::Column {
        id: id(name),
        name: name.into(),
        column_type: ColumnType {
            logical: LogicalType::from_native(EngineKind::Postgres, native),
            native: native.into(),
        },
        nullable: true,
        default: None,
        identity: None,
        generated: None,
        collation: None,
        extra: None,
        comment: None,
    }
}

fn constraint(kind: ConstraintKind) -> Constraint {
    Constraint {
        id: id("constraint"),
        name: Some("restriccion".into()),
        kind,
        native: None,
    }
}

fn primary_key(columns: &[&str]) -> Constraint {
    let columns = columns.iter().map(|c| c.to_string()).collect();
    constraint(ConstraintKind::PrimaryKey { columns })
}

fn foreign_key(columns: &[&str], schema: &str, table: &str, referenced: &[&str]) -> Constraint {
    constraint(ConstraintKind::ForeignKey(ForeignKey {
        columns: columns.iter().map(|c| c.to_string()).collect(),
        referenced_table: QualifiedName::new(schema, table),
        referenced_columns: referenced.iter().map(|c| c.to_string()).collect(),
        on_delete: ReferentialAction::NoAction,
        on_update: ReferentialAction::NoAction,
    }))
}

fn table(
    schema: &str,
    name: &str,
    columns: &[(&str, &str)],
    constraints: Vec<Constraint>,
) -> ModelTable {
    ModelTable {
        id: ObjectId::from_catalog("db", name),
        name: QualifiedName::new(schema, name),
        columns: columns.iter().map(|(n, t)| column(n, t)).collect(),
        constraints,
        indexes: Vec::new(),
        options: Vec::new(),
        comment: None,
    }
}

fn opaque(kind: OpaqueKind, schema: &str, name: &str) -> OpaqueObject {
    OpaqueObject {
        id: id(name),
        kind,
        name: QualifiedName::new(schema, name),
        parent: None,
        definition: None,
    }
}

fn model() -> SchemaModel {
    let mut orders = table(
        "ventas",
        "pedidos",
        &[
            ("id", "bigint"),
            ("cliente", "bigint"),
            ("numero", "text"),
            ("factura", "text"),
        ],
        vec![
            primary_key(&["id"]),
            foreign_key(&["cliente"], "public", "clientes", &[]),
            foreign_key(&["factura"], "ventas", "facturas_2024", &["id"]),
            constraint(ConstraintKind::Unique {
                columns: vec!["numero".into()],
            }),
        ],
    );
    orders.columns[1].nullable = false;
    let mut model = SchemaModel::empty(EngineKind::Postgres);
    let customer = &[("nombre", "text"), ("id", "bigint")];
    model.tables = vec![
        orders,
        table("public", "clientes", customer, vec![primary_key(&["id"])]),
    ];
    model.opaque = vec![
        opaque(OpaqueKind::Schema, "", "ventas"),
        opaque(OpaqueKind::Schema, "", "vacio"),
        opaque(OpaqueKind::View, "ventas", "resumen"),
        opaque(OpaqueKind::PartitionedTable, "ventas", "facturas_2024"),
    ];
    model
}

#[test]
fn tables_keep_their_identity_columns_and_marks() {
    let source = DiagramSource::from_model(model());
    assert_eq!(source.keys[0].id, "c:db:pedidos");
    let marks: Vec<_> = source.graph.tables[0]
        .columns
        .iter()
        .map(|c| (&*c.name, c.primary_key, c.foreign_key, c.nullable, c.unique))
        .collect();
    assert_eq!(
        marks,
        [
            ("id", true, false, false, false),
            ("cliente", false, true, false, false),
            ("numero", false, false, true, true),
            ("factura", false, true, true, false),
        ]
    );
    assert_eq!(source.graph.tables[0].columns[0].data_type, "bigint");
}

#[test]
fn a_foreign_key_without_columns_points_to_the_primary_key() {
    let source = DiagramSource::from_model(model());
    let [relation] = source.graph.relations.as_slice() else {
        panic!("{:?}", source.graph.relations);
    };
    assert_eq!((relation.source, relation.target), (0, 1));
    assert_eq!(relation.source_columns, [1]);
    assert_eq!(relation.target_columns, [1]);
}

#[test]
fn everything_that_is_not_drawn_is_written_down() {
    let mut model = model();
    model.enums.push(model::EnumType {
        id: id("estado"),
        name: QualifiedName::new("ventas", "estado"),
        values: Vec::new(),
        comment: None,
    });
    let source = DiagramSource::from_model(model);
    let undrawn: Vec<_> = source
        .undrawn
        .iter()
        .map(|u| (u.name.as_str(), u.kind.clone()))
        .collect();
    // The schema "ventas" is not there: its tables carry its name.
    assert_eq!(
        undrawn,
        [
            ("pedidos → facturas_2024", UndrawnKind::Relation),
            ("estado", UndrawnKind::Enum),
            ("vacio", UndrawnKind::Object(OpaqueKind::Schema)),
            ("resumen", UndrawnKind::Object(OpaqueKind::View)),
            (
                "facturas_2024",
                UndrawnKind::Object(OpaqueKind::PartitionedTable)
            ),
        ]
    );
}

#[test]
fn schemas_are_listed_with_their_number_of_tables() {
    let source = DiagramSource::from_model(model());
    let expected = [("public".to_string(), 1), ("ventas".to_string(), 1)];
    assert_eq!(source.schemas, expected);
}

#[test]
fn only_a_plain_single_column_index_makes_a_column_unique() {
    let mut model = model();
    let part = |name: &str| IndexPart {
        key: IndexKey::Column(name.into()),
        descending: false,
    };
    let index = |parts: Vec<IndexPart>, predicate: Option<&str>| Index {
        id: id("indice"),
        name: "indice".into(),
        unique: true,
        parts,
        predicate: predicate.map(str::to_string),
        method: None,
        native: None,
    };
    model.tables[1].indexes = vec![index(vec![part("nombre")], Some("id > 5"))];
    let unique = |model: &SchemaModel| {
        let source = DiagramSource::from_model(model.clone());
        source.graph.tables[1].columns[0].unique
    };
    assert!(!unique(&model));
    model.tables[1].indexes = vec![index(vec![part("nombre"), part("id")], None)];
    assert!(!unique(&model));
    model.tables[1].indexes = vec![index(vec![part("nombre")], None)];
    assert!(unique(&model));
}

#[test]
fn sqlite_primary_keys_admit_null_unless_they_are_the_row_id() {
    let mut model = SchemaModel::empty(EngineKind::Sqlite);
    model.tables = vec![
        table("main", "a", &[("k", "INTEGER")], vec![primary_key(&["k"])]),
        table("main", "b", &[("k", "TEXT")], vec![primary_key(&["k"])]),
    ];
    let nullable = |model: &SchemaModel, i: usize| {
        let source = DiagramSource::from_model(model.clone());
        source.graph.tables[i].columns[0].nullable
    };
    assert!(!nullable(&model, 0));
    assert!(nullable(&model, 1));
    for option in [TableOption::WithoutRowid, TableOption::Strict] {
        model.tables[1].options = vec![option];
        assert!(!nullable(&model, 1), "{option:?}");
    }
}

#[test]
fn matching_prefers_the_identity_and_never_repeats_a_table() {
    let key = |id: &str, name: &str| TableKey {
        id: id.into(),
        schema: "s".into(),
        name: name.into(),
    };
    let known = [key("1", "a"), key("2", "b"), key("3", "c")];
    // "a" is now called "b", and there is a new "a". The old "b" was dropped.
    let now = [key("1", "b"), key("9", "a"), key("8", "c")];
    assert_eq!(match_tables(&known, &now), [Some(0), None, Some(2)]);
}
