//! Two small shops to complete against, one for each engine.
#![allow(dead_code)] // Each test file uses a part of it.
use std::sync::Arc;

use dbcraft_complete::{complete, Completions, Request, SchemaIndex};
use dbcraft_core::domain::schema::*;
use dbcraft_core::EngineKind;

/// Each column is `name type`, and `!` at the end marks it as generated.
pub fn table(schema: &str, name: &str, columns: &[&str]) -> Table {
    let columns = columns.iter().map(|column| {
        let (name, native) = column.split_once(" / ").or(column.split_once(' ')).unwrap();
        let expression = "1".to_string();
        Column {
            id: ObjectId::generate(),
            name: name.to_string(),
            column_type: ColumnType {
                logical: LogicalType::from_native(
                    EngineKind::Postgres,
                    native.trim_end_matches('!'),
                ),
                native: native.trim_end_matches('!').to_string(),
            },
            nullable: true,
            default: None,
            identity: None,
            generated: native.ends_with('!').then_some(GeneratedColumn {
                expression,
                stored: true,
            }),
            collation: None,
            extra: None,
            comment: None,
        }
    });
    Table {
        id: ObjectId::generate(),
        name: QualifiedName::new(schema, name),
        columns: columns.collect(),
        constraints: Vec::new(),
        indexes: Vec::new(),
        options: Vec::new(),
        comment: None,
    }
}

pub fn foreign_key(
    name: &str,
    columns: &[&str],
    to: (&str, &str),
    referenced: &[&str],
) -> Constraint {
    let texts = |names: &[&str]| names.iter().map(|n| n.to_string()).collect();
    Constraint {
        id: ObjectId::generate(),
        name: Some(name.to_string()),
        kind: ConstraintKind::ForeignKey(ForeignKey {
            columns: texts(columns),
            referenced_table: QualifiedName::new(to.0, to.1),
            referenced_columns: texts(referenced),
            on_delete: Default::default(),
            on_update: Default::default(),
        }),
        native: None,
    }
}

fn opaque(kind: OpaqueKind, schema: &str, name: &str, definition: &str) -> OpaqueObject {
    OpaqueObject {
        id: ObjectId::generate(),
        kind,
        name: QualifiedName::new(schema, name),
        parent: None,
        definition: Some(definition.to_string()),
    }
}

pub fn postgres() -> SchemaModel {
    let mut orders = table(
        "public",
        "orders",
        &[
            "id bigint",
            "customer_id bigint",
            "state public.order_state",
            "total numeric(12,2)",
            "tax numeric!",
            "Notes text",
        ],
    );
    orders.constraints.push(foreign_key(
        "orders_customer_fkey",
        &["customer_id"],
        ("public", "customers"),
        &["id"],
    ));
    let customers = table(
        "public",
        "customers",
        &[
            "id bigint",
            "name text",
            "email text",
            "created_at timestamptz",
        ],
    );
    let mut items = table(
        "public",
        "order_items",
        &[
            "order_id bigint",
            "line integer",
            "sku text",
            "warehouse_id bigint",
            "quantity integer",
        ],
    );
    items.constraints.push(foreign_key(
        "items_order_fkey",
        &["order_id"],
        ("public", "orders"),
        &["id"],
    ));
    items.constraints.push(foreign_key(
        "items_stock_fkey",
        &["warehouse_id", "sku"],
        ("depot", "stock"),
        &["warehouse_id", "sku"],
    ));
    let stock = table(
        "depot",
        "stock",
        &["warehouse_id bigint", "sku text", "units integer"],
    );
    let user = table(
        "public",
        "user",
        &["id bigint", "order integer", "Full Name / text"],
    );
    // Hidden by the one in `public`.
    let hidden = table("depot", "customers", &["id bigint", "code text"]);
    let mut key = opaque(
        OpaqueKind::ForeignKey,
        "public",
        "events_order",
        "ALTER TABLE public.events ADD CONSTRAINT events_order FOREIGN KEY (order_id) \
         REFERENCES public.orders(id)",
    );
    key.parent = Some(QualifiedName::new("public", "events"));
    SchemaModel {
        engine: EngineKind::Postgres,
        tables: vec![orders, customers, items, stock, user, hidden],
        enums: vec![EnumType {
            id: ObjectId::generate(),
            name: QualifiedName::new("public", "order_state"),
            values: ["new", "paid", "it's sent"].map(String::from).to_vec(),
            comment: None,
        }],
        opaque: vec![
            opaque(OpaqueKind::Schema, "", "depot", "CREATE SCHEMA depot"),
            opaque(OpaqueKind::View, "public", "big_orders",
                "CREATE VIEW public.big_orders AS\n SELECT o.id,\n    c.name AS customer,\n    \
                 o.total::integer AS amount,\n    o.state,\n    count(*) AS count\n   FROM \
                 public.orders o\n     JOIN public.customers c ON c.id = o.customer_id"),
            opaque(OpaqueKind::PartitionedTable, "public", "events",
                "CREATE TABLE public.events (\n    order_id bigint NOT NULL,\n    kind text DEFAULT \
                 'x'::text,\n    price numeric(10,2)\n) PARTITION BY RANGE (order_id)"),
            opaque(OpaqueKind::Function, "public", "order_total(target bigint)",
                "CREATE OR REPLACE FUNCTION public.order_total(target bigint)\n RETURNS numeric\n \
                 LANGUAGE sql\nAS $f$ SELECT 1 $f$"),
            opaque(OpaqueKind::Function, "depot", "restock(sku text, units integer)",
                "CREATE OR REPLACE FUNCTION depot.restock(sku text, units integer)\n RETURNS SETOF \
                 depot.stock\n LANGUAGE sql\nAS $f$ SELECT 1 $f$"),
            opaque(OpaqueKind::Function, "public", "touch()",
                "CREATE OR REPLACE FUNCTION public.touch()\n RETURNS trigger\n LANGUAGE sql\nAS ''"),
            opaque(OpaqueKind::Function, "public", "close_day(day date)",
                "CREATE OR REPLACE PROCEDURE public.close_day(IN day date)\n LANGUAGE sql\nAS ''"),
            key,
        ],
    }
}

pub fn sqlite() -> SchemaModel {
    let mut orders = table(
        "main",
        "Orders",
        &["Id INTEGER", "CustomerId INTEGER", "Total REAL"],
    );
    orders.constraints.push(foreign_key(
        "",
        &["CustomerId"],
        ("main", "customers"),
        &["Id"],
    ));
    let customers = table("main", "customers", &["Id INTEGER", "Name TEXT"]);
    let archived = table("old", "customers", &["Id INTEGER", "Reason TEXT"]);
    let years = table("old", "years", &["year INTEGER"]);
    SchemaModel {
        engine: EngineKind::Sqlite,
        tables: vec![archived, years, orders, customers],
        enums: Vec::new(),
        opaque: vec![
            opaque(
                OpaqueKind::View,
                "main",
                "summary",
                "CREATE VIEW \"main\".summary (who, spent) AS SELECT c.*, 1 FROM customers c",
            ),
            opaque(
                OpaqueKind::VirtualTable,
                "main",
                "search",
                "CREATE VIRTUAL TABLE \"main\".search USING fts5(title, body, tokenize = 'porter')",
            ),
        ],
    }
}

pub fn index(model: SchemaModel) -> SchemaIndex {
    SchemaIndex::build(Arc::new(model))
}

/// Completes where the `|` is.
pub fn at(index: &SchemaIndex, marked: &str, search_path: &[String]) -> (String, Completions) {
    let cursor = marked.find('|').expect("no cursor");
    let sql = marked.replacen('|', "", 1);
    let request = Request {
        search_path,
        limit: 1_000,
        ..Request::new(&sql, cursor)
    };
    let found = complete(index, &request);
    (sql, found)
}
