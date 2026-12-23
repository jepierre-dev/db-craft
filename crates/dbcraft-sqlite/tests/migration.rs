//! Applying a drafted migration to a real database has to leave no differences.
use dbcraft_core::domain::schema::SchemaModel;
use dbcraft_core::{ConnectionConfig, DatabaseDriver, DatabaseSession, QueryOptions};
use dbcraft_schema::{diff, draft_migration};
use dbcraft_sqlite::SqliteDriver;

async fn open(statements: &[&str]) -> (Box<dyn DatabaseSession>, SchemaModel) {
    let config = ConnectionConfig::sqlite_memory("migration");
    let mut session = SqliteDriver::new().open_session(&config).await.unwrap();
    for sql in statements {
        run(session.as_mut(), sql).await;
    }
    let model = session.read_schema().await.unwrap();
    (session, model)
}

async fn run(session: &mut dyn DatabaseSession, sql: &str) {
    let result = session.execute(sql, QueryOptions::default()).await;
    result.unwrap_or_else(|e| panic!("{e}\n{sql}"));
}

#[tokio::test]
async fn the_draft_leaves_both_databases_alike() {
    let (mut current, before) = open(&[
        "CREATE TABLE clients (id INTEGER PRIMARY KEY, name TEXT, old TEXT)",
        "CREATE INDEX by_name ON clients (name)",
        "CREATE TABLE gone (id INTEGER PRIMARY KEY, client INTEGER REFERENCES clients)",
        "CREATE TABLE gone_too (id INTEGER PRIMARY KEY, other INTEGER REFERENCES gone)",
        "CREATE VIEW old_view AS SELECT name FROM clients",
        "INSERT INTO clients VALUES (1, 'ana', 'x')",
        "INSERT INTO gone VALUES (1, 1)",
        "INSERT INTO gone_too VALUES (1, 1)",
    ])
    .await;
    let (_, wanted) = open(&[
        "CREATE TABLE clients (id INTEGER PRIMARY KEY, name TEXT,
            \"full \"\"name\"\"\" TEXT NOT NULL DEFAULT 'it''s')",
        "CREATE UNIQUE INDEX by_name ON clients (name DESC) WHERE name IS NOT NULL",
        "CREATE TABLE orders (code INTEGER PRIMARY KEY AUTOINCREMENT, placed TEXT,
            total REAL, client INTEGER NOT NULL REFERENCES clients (id) ON DELETE CASCADE)",
        "CREATE INDEX by_client ON orders (client)",
        "CREATE VIEW new_view AS SELECT code FROM orders",
    ])
    .await;

    let script = draft_migration(&before, &wanted).unwrap();
    assert_eq!(script.pending, Vec::<String>::new());
    for step in &script.steps {
        run(current.as_mut(), &step.sql).await;
    }
    let after = current.read_schema().await.unwrap();
    assert_eq!(diff(&after, &wanted).changes, []);
}
