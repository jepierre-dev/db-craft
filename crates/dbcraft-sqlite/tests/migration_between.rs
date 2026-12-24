//! A plan between two databases read separately, which share no design nor identities.
use dbcraft_core::domain::schema::{MigrationOptions, SchemaModel};
use dbcraft_core::{ConnectionConfig, DatabaseDriver, DatabaseSession, QueryOptions};
use dbcraft_schema::{apply_migration, Migration};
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

    let migration = Migration::new(before, wanted, MigrationOptions::default());
    let plan = &migration.plan;
    assert_eq!(plan.unsupported, Vec::<String>::new());
    let confirmed: Vec<_> = plan.destructive.iter().map(|d| d.object.clone()).collect();
    let result = apply_migration(current.as_mut(), &migration, &confirmed).await;
    let differences = result.unwrap().differences;
    assert_eq!(differences.structural, Vec::<String>::new());
    assert_eq!(differences.rewritten, Vec::<String>::new());
}
