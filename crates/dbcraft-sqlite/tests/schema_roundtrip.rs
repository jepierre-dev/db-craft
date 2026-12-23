//! Reading a schema, recreating it from the generated DDL and reading it again.
use dbcraft_core::domain::schema::{
    ConstraintKind, IdentityKind, IndexKey, LogicalType, OpaqueKind, QualifiedName,
    ReferentialAction, SchemaModel, Table, TableOption,
};
use dbcraft_core::{
    split_statements, ConnectionConfig, DatabaseDriver, DatabaseSession, EngineKind, QueryOptions,
};
use dbcraft_schema::{diff, generate_ddl, validate, Action, Risk};
use dbcraft_sqlite::SqliteDriver;

async fn run(session: &mut dyn DatabaseSession, sql: &str) {
    let result = session.execute(sql, QueryOptions::default()).await;
    result.unwrap_or_else(|e| panic!("{e}\n{sql}"));
}

async fn read(statements: &[&str]) -> SchemaModel {
    let config = ConnectionConfig::sqlite_memory("schema");
    let mut session = SqliteDriver::new().open_session(&config).await.unwrap();
    for sql in statements {
        run(session.as_mut(), sql).await;
    }
    session.read_schema().await.unwrap()
}

fn table<'a>(model: &'a SchemaModel, name: &str) -> &'a Table {
    let table = model.table(&QualifiedName::new("main", name));
    table.unwrap_or_else(|| panic!("{name} is not modeled"))
}

const SHOP: &[&str] = &[
    // Circular: each table references the other one.
    "CREATE TABLE customers (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        email VARCHAR(120) NOT NULL COLLATE NOCASE UNIQUE, -- a comment, with (punctuation
        age INT CHECK (age >= 18 AND age < 150),
        last_order INTEGER CONSTRAINT fk_last REFERENCES orders ON DELETE SET NULL,
        balance DECIMAL(10,2) DEFAULT -1.5,
        status TEXT DEFAULT 'it''s, (new)',
        created TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
        token BLOB DEFAULT X'0AFF',
        day TEXT DEFAULT (date('now'))
    )",
    "CREATE TABLE orders (
        id INTEGER PRIMARY KEY,
        customer_id INTEGER NOT NULL,
        qty INT NOT NULL ON CONFLICT IGNORE,
        price REAL,
        total REAL GENERATED ALWAYS AS (qty * price) STORED,
        label TEXT AS ('#' || id),
        CONSTRAINT fk_customer FOREIGN KEY (customer_id) REFERENCES customers (id)
            ON UPDATE CASCADE ON DELETE RESTRICT DEFERRABLE INITIALLY DEFERRED
    )",
    "CREATE TABLE [order lines] (
        `order` INTEGER REFERENCES Orders(ID) ON DELETE CASCADE,
        \"line \"\"no\"\"\" INTEGER,
        note ANY,
        PRIMARY KEY (`order`, \"line \"\"no\"\"\")
        UNIQUE (note) ON CONFLICT REPLACE
    ) STRICT, WITHOUT ROWID",
    "CREATE TABLE shipments (
        order_id INTEGER, line_no INTEGER, untyped, carrier TEXT,
        FOREIGN KEY (order_id, line_no) REFERENCES \"order lines\" (\"order\", \"line \"\"no\"\"\")
    )",
    "CREATE UNIQUE INDEX one_open ON orders (customer_id) WHERE price IS NULL",
    "CREATE INDEX by_lower ON customers (lower(email), created DESC, status COLLATE NOCASE)",
    "CREATE VIEW big AS SELECT * FROM orders WHERE total > 100",
    "CREATE TRIGGER touch AFTER INSERT ON orders BEGIN \
        UPDATE customers SET last_order = NEW.id WHERE id = NEW.customer_id; SELECT 1; END",
    "CREATE VIRTUAL TABLE notes USING fts5(body)",
];

#[tokio::test]
async fn describes_every_part_of_the_schema() {
    let model = read(SHOP).await;
    assert_eq!(validate(&model), []);

    let customers = table(&model, "customers");
    let id = &customers.columns[0];
    let identity = id.identity.as_ref().map(|i| i.kind);
    assert_eq!(identity, Some(IdentityKind::AutoIncrement));
    let email = customers.column("email").unwrap();
    assert_eq!(email.column_type.native, "VARCHAR(120)");
    assert_eq!(email.column_type.logical, LogicalType::Varchar(Some(120)));
    assert_eq!(email.collation.as_deref(), Some("NOCASE"));
    let default = |name| customers.column(name).unwrap().default.clone().unwrap();
    assert_eq!(default("balance"), "-1.5");
    assert_eq!(default("status"), "'it''s, (new)'");
    assert_eq!(default("token"), "X'0AFF'");
    let (last, fk) = customers.foreign_keys().next().unwrap();
    assert_eq!(last.name.as_deref(), Some("fk_last"));
    assert_eq!(
        fk.referenced_columns,
        ["id"],
        "the implicit key is resolved"
    );
    assert_eq!(fk.on_delete, ReferentialAction::SetNull);
    assert!(customers.constraints.iter().any(|c| matches!(
        &c.kind,
        ConstraintKind::Check { expression } if expression == "age >= 18 AND age < 150"
    )));
    let parts = &customers.indexes[0].parts;
    assert_eq!(parts[0].key, IndexKey::Expression("lower(email)".into()));
    assert!(parts[1].descending);

    let orders = table(&model, "orders");
    assert_eq!(
        orders.indexes[0].predicate.as_deref(),
        Some("price IS NULL")
    );
    let generated = |name| orders.column(name).unwrap().generated.clone().unwrap();
    assert!(generated("total").stored);
    assert!(!generated("label").stored);
    assert!(orders.column("qty").unwrap().extra.is_some());
    let (deferred, _) = orders.foreign_keys().next().unwrap();
    assert!(deferred.native.as_ref().unwrap().contains("DEFERRABLE"));

    let lines = table(&model, "order lines");
    assert_eq!(lines.primary_key().unwrap(), ["order", "line \"no\""]);
    assert_eq!(
        lines.options,
        [TableOption::Strict, TableOption::WithoutRowid]
    );
    let (_, fk) = lines.foreign_keys().next().unwrap();
    assert_eq!(fk.referenced_table.name, "orders");
    assert_eq!(fk.referenced_columns, ["id"], "names use the declared case");
    let (_, composite) = table(&model, "shipments").foreign_keys().next().unwrap();
    assert_eq!(composite.columns.len(), 2);

    let opaque: Vec<_> = model
        .opaque
        .iter()
        .map(|o| (&o.kind, &*o.name.name))
        .collect();
    assert_eq!(
        opaque,
        [
            (&OpaqueKind::View, "big"),
            (&OpaqueKind::VirtualTable, "notes"),
            (&OpaqueKind::Trigger, "touch")
        ]
    );
}

#[tokio::test]
async fn generated_ddl_recreates_an_identical_schema() {
    let original = read(SHOP).await;
    let script = generate_ddl(&original, EngineKind::Sqlite);
    assert_eq!(script.warnings, Vec::<String>::new());
    let statements: Vec<&str> = script.statements.iter().map(String::as_str).collect();
    let copy = read(&statements).await;

    assert_eq!(diff(&original, &copy).changes, []);
    // Beyond having no differences, the second pass must not depend on the original text.
    assert_eq!(
        generate_ddl(&copy, EngineKind::Sqlite).statements.len(),
        statements.len()
    );
    assert_eq!(read(&statements).await, copy);
}

#[tokio::test]
async fn unsupported_syntax_is_kept_as_text_and_still_recreated() {
    let sql = "CREATE TABLE odd (id INTEGER PRIMARY KEY DESC, x)";
    let model = read(&[sql, "CREATE INDEX odd_x ON odd (x)"]).await;
    assert!(model.tables.is_empty());
    let table = model.opaque.iter().find(|o| o.kind == OpaqueKind::Table);
    assert_eq!(table.unwrap().definition.as_deref(), Some(sql));

    let script = generate_ddl(&model, EngineKind::Sqlite);
    let statements: Vec<&str> = script.statements.iter().map(String::as_str).collect();
    assert!(diff(&model, &read(&statements).await).is_empty());
}

#[tokio::test]
async fn attached_databases_keep_their_own_objects() {
    let setup = [
        "ATTACH ':memory:' AS other",
        "CREATE TABLE t (id INTEGER PRIMARY KEY)",
        "CREATE TABLE other.t (id INTEGER PRIMARY KEY, ref INTEGER REFERENCES t)",
        "CREATE INDEX other.by_ref ON t (ref)",
        "CREATE VIEW other.v AS SELECT 1 AS one",
        "CREATE TEMP TABLE scratch (x)",
    ];
    let model = read(&setup).await;
    let names: Vec<_> = model.tables.iter().map(|t| t.name.to_string()).collect();
    assert_eq!(names, ["main.t", "other.t"]);

    let script = generate_ddl(&model, EngineKind::Sqlite);
    let mut statements = vec![setup[0]];
    statements.extend(script.statements.iter().map(String::as_str));
    assert_eq!(diff(&model, &read(&statements).await).changes, []);
}

#[tokio::test]
async fn renames_made_in_the_database_never_look_like_drops() {
    let before = read(SHOP).await;
    let mut statements = SHOP.to_vec();
    statements.extend([
        "ALTER TABLE customers RENAME TO clients",
        "ALTER TABLE clients RENAME COLUMN email TO mail",
        "ALTER TABLE orders RENAME COLUMN price TO unit_price",
    ]);
    let result = diff(&before, &read(&statements).await);
    let drops: Vec<_> = result
        .changes
        .iter()
        .filter(|c| c.action.is_drop())
        .collect();
    assert!(drops.is_empty(), "{drops:#?}");
    assert!(result.risk() < Risk::Destructive);
    let renamed = |old: &str| {
        result.changes.iter().any(|c| match &c.action {
            Action::RenameTable { from, .. } => from.name == old,
            Action::RenameColumn { from, .. } => from == old,
            _ => false,
        })
    };
    for name in ["price", "customers", "email"] {
        assert!(renamed(name), "{name}: {:#?}", result.changes);
    }
}

#[tokio::test]
async fn a_script_shown_to_the_user_can_be_split_back_into_statements() {
    let script = generate_ddl(&read(&SHOP[..6]).await, EngineKind::Sqlite);
    let sql = script.to_sql();
    assert_eq!(split_statements(&sql).len(), script.statements.len());
}
