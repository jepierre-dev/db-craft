//! A small shop, in either engine.
#![allow(dead_code)] // Each test file uses a part of it.
use dbcraft_core::domain::schema::*;
use dbcraft_core::EngineKind;
use dbcraft_design::Design;

pub fn schema(engine: EngineKind) -> &'static str {
    match engine {
        EngineKind::Postgres => "public",
        EngineKind::Sqlite => "main",
    }
}

pub fn column(engine: EngineKind, table: &str, name: &str, native: &str) -> Column {
    Column {
        id: ObjectId::from_name(&format!("{table}/{name}")),
        name: name.to_string(),
        column_type: ColumnType {
            logical: LogicalType::from_native(engine, native),
            native: native.to_string(),
        },
        nullable: name != "id",
        default: None,
        identity: None,
        generated: None,
        collation: None,
        extra: None,
        comment: None,
    }
}

pub fn table(engine: EngineKind, name: &str, columns: &[(&str, &str)]) -> Table {
    let columns = columns.iter().map(|(c, t)| column(engine, name, c, t));
    let mut table = Table {
        id: ObjectId::from_name(name),
        name: QualifiedName::new(schema(engine), name),
        columns: columns.collect(),
        constraints: Vec::new(),
        indexes: Vec::new(),
        options: Vec::new(),
        comment: None,
    };
    constrain(
        &mut table,
        "pk",
        ConstraintKind::PrimaryKey {
            columns: vec!["id".into()],
        },
    );
    table
}

pub fn constrain(table: &mut Table, name: &str, kind: ConstraintKind) {
    table.constraints.push(Constraint {
        id: ObjectId::from_name(&format!("{}!{name}", table.name.name)),
        name: Some(format!("{}_{name}", table.name.name)),
        kind,
        native: None,
    });
}

/// `clientes(id, correo, nombre)` with a unique `correo`, and `pedidos(id, cliente, total)` that
/// references it, has an index over `cliente` and a trigger. A view uses both.
pub fn shop(engine: EngineKind) -> SchemaModel {
    let text = if engine == EngineKind::Sqlite {
        "TEXT"
    } else {
        "text"
    };
    let integer = if engine == EngineKind::Sqlite {
        "INTEGER"
    } else {
        "integer"
    };
    let columns = [("id", integer), ("correo", text), ("nombre", text)];
    let mut clients = table(engine, "clientes", &columns);
    let columns = vec!["correo".into()];
    constrain(
        &mut clients,
        "correo_key",
        ConstraintKind::Unique { columns },
    );

    let columns = [("id", integer), ("cliente", integer), ("total", integer)];
    let mut orders = table(engine, "pedidos", &columns);
    let key = ForeignKey {
        columns: vec!["cliente".into()],
        referenced_table: clients.name.clone(),
        referenced_columns: vec!["id".into()],
        on_delete: ReferentialAction::NoAction,
        on_update: ReferentialAction::NoAction,
    };
    constrain(&mut orders, "cliente_fkey", ConstraintKind::ForeignKey(key));
    orders.indexes.push(Index {
        id: ObjectId::from_name("index:pedidos_cliente"),
        name: "pedidos_cliente".into(),
        unique: false,
        parts: vec![IndexPart {
            key: IndexKey::Column("cliente".into()),
            descending: false,
        }],
        predicate: None,
        method: None,
        native: None,
    });
    let opaque = |kind, name: &str, parent: Option<&str>, sql: &str| OpaqueObject {
        id: ObjectId::from_name(&format!("opaque:{name}")),
        kind,
        name: QualifiedName::new(schema(engine), name),
        parent: parent.map(|p| QualifiedName::new(schema(engine), p)),
        definition: Some(sql.to_string()),
    };
    SchemaModel {
        tables: vec![clients, orders],
        opaque: vec![
            opaque(
                OpaqueKind::View,
                "resumen",
                None,
                "CREATE VIEW resumen AS SELECT nombre, total FROM clientes JOIN pedidos ON true",
            ),
            opaque(
                OpaqueKind::Trigger,
                "avisar",
                Some("pedidos"),
                "CREATE TRIGGER avisar",
            ),
            opaque(
                OpaqueKind::VirtualTable,
                "busqueda",
                None,
                "CREATE VIRTUAL TABLE busqueda",
            ),
        ],
        ..SchemaModel::empty(engine)
    }
}

pub fn design(engine: EngineKind) -> Design {
    Design::new(shop(engine))
}

pub fn id(name: &str) -> ObjectId {
    ObjectId::from_name(name)
}
