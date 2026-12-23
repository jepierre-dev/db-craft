use dbcraft_core::domain::schema::{
    Column, ColumnType, Constraint, ConstraintKind, ForeignKey, LogicalType, ObjectId,
    QualifiedName, ReferentialAction, Table,
};
use dbcraft_core::EngineKind::Postgres;
use serde_json::Value;

use super::*;

fn column(name: &str) -> Column {
    Column {
        id: ObjectId::generate(),
        name: name.to_string(),
        column_type: ColumnType {
            logical: LogicalType::from_native(Postgres, "integer"),
            native: "integer".to_string(),
        },
        nullable: name == "parent",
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
        id: ObjectId::generate(),
        name: None,
        kind,
        native: None,
    }
}

/// `t001` refers to `t000`, `t002` to `t001`… The odd ones are in another schema.
fn chain(count: usize) -> SchemaModel {
    let name = |i: usize| {
        let schema = if i.is_multiple_of(2) {
            "ventas"
        } else {
            "stock"
        };
        QualifiedName::new(schema, format!("t{i:03}"))
    };
    let mut model = SchemaModel::empty(Postgres);
    for i in 0..count {
        let id = vec!["id".to_string()];
        let mut constraints = vec![constraint(ConstraintKind::PrimaryKey { columns: id })];
        if i > 0 {
            constraints.push(constraint(ConstraintKind::ForeignKey(ForeignKey {
                columns: vec!["parent".to_string()],
                referenced_table: name(i - 1),
                referenced_columns: Vec::new(),
                on_delete: ReferentialAction::NoAction,
                on_update: ReferentialAction::NoAction,
            })));
        }
        model.tables.push(Table {
            id: ObjectId::generate(),
            name: name(i),
            columns: ["note", "id", "parent"].map(column).to_vec(),
            constraints,
            indexes: Vec::new(),
            options: Vec::new(),
            comment: None,
        });
    }
    model
}

fn draw(count: usize, arguments: Value, max_bytes: usize) -> Result<Reply, CallError> {
    let mut arguments = arguments;
    arguments["connection"] = json!("x");
    let arguments = serde_json::from_value(arguments).unwrap();
    diagram(&chain(count), &arguments, max_bytes)
}

fn text(reply: &Reply) -> String {
    let data = reply.data.as_ref().unwrap();
    data["mermaid"].as_str().unwrap().to_string()
}

#[test]
fn draws_keys_and_relations_unless_more_is_asked() {
    let reply = draw(2, json!({}), 64_000).unwrap();
    let mermaid = text(&reply);
    assert!(
        mermaid.contains("\"ventas.t000\" |o--o{ \"stock.t001\""),
        "{mermaid}"
    );
    assert!(!mermaid.contains("note") && !reply.truncated);
    let all = draw(2, json!({ "columns": "all" }), 64_000).unwrap();
    assert!(text(&all).contains("integer note"));
}

#[test]
fn filters_by_schema_or_neighbors_and_tells_what_is_not_there() {
    let count = |reply: &Reply| text(reply).matches(" {\n").count();
    let schema = draw(10, json!({ "schema": "ventas" }), 64_000).unwrap();
    assert_eq!(count(&schema), 5);
    let notes = schema.notes.join("\n");
    assert!(notes.contains("no entran en lo pedido: 5"), "{notes}");
    assert!(notes.contains("no están en el dibujo: 9"), "{notes}");

    for (levels, tables) in [(0, 1), (1, 3), (2, 5), (99, 10)] {
        let asked = json!({ "table": "ventas.t004", "levels": levels });
        assert_eq!(count(&draw(10, asked, 64_000).unwrap()), tables);
    }
    for wrong in [json!({ "schema": "no" }), json!({ "table": "no" })] {
        assert!(matches!(
            draw(10, wrong, 64_000),
            Err(CallError::Invalid(_))
        ));
    }
}

#[test]
fn a_large_database_is_cut_by_tables_and_by_size() {
    let reply = draw(400, json!({}), 64_000).unwrap();
    let out = |reply: &Reply| reply.data.as_ref().unwrap()["left_out"]["tables"].clone();
    assert_eq!(out(&reply), 360);
    assert!(reply.truncated && reply.notes[1].contains("quedan fuera 360"));

    let asked = json!({ "max_tables": 9999, "columns": "all", "table": "t200", "levels": 5 });
    let near = draw(400, asked, 8_800).unwrap();
    assert!(near.truncated && text(&near).contains("t200"));
    let data = near.data.as_ref().unwrap();
    assert!(safe_json(data).len() < 8_800);
    assert!(draw(400, json!({}), 8_200).is_err());
}
