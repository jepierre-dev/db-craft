//! A plan between two databases read separately, which share no design nor identities:
//! `DBCRAFT_TEST_PG_URL=postgres://user:pass@host:5432/db cargo test -p dbcraft-postgres --test migration_between_live -- --ignored`
use dbcraft_core::domain::schema::{MigrationOptions, SchemaModel};
use dbcraft_core::{ConnectionConfig, DatabaseDriver, DatabaseSession, QueryOptions};
use dbcraft_postgres::PostgresDriver;
use dbcraft_schema::{differences, Migration};

const SCHEMA: &str = "dbcraft_test_migration";

const BEFORE: &[&str] = &[
    "CREATE TYPE @.state AS ENUM ('new', 'sent')",
    "CREATE TYPE @.unused AS ENUM ('x')",
    "CREATE TABLE @.clients (
        id int PRIMARY KEY, name varchar(20) NOT NULL, age int DEFAULT 3, old text,
        CONSTRAINT adult CHECK (age > 17))",
    "CREATE INDEX by_name ON @.clients (name)",
    "CREATE TABLE @.gone (id int PRIMARY KEY, client int REFERENCES @.clients)",
    "CREATE VIEW @.old_view AS SELECT id FROM @.clients",
];

const AFTER: &[&str] = &[
    "CREATE TYPE @.state AS ENUM ('draft', 'new', 'it''s paid', 'sent')",
    "CREATE TABLE @.clients (
        id int PRIMARY KEY, name text, age bigint NOT NULL,
        \"Tax id\" numeric(10,2) DEFAULT 1.5 NOT NULL,
        CONSTRAINT adult CHECK (age > 20), CONSTRAINT one_name UNIQUE (name))",
    "COMMENT ON TABLE @.clients IS 'it''s the main one'",
    "COMMENT ON COLUMN @.clients.age IS 'years'",
    "CREATE UNIQUE INDEX by_name ON @.clients (lower(name)) WHERE age > 30",
    "CREATE TABLE @.orders (
        id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, state text,
        client int NOT NULL REFERENCES @.clients ON DELETE CASCADE)",
    "CREATE INDEX by_client ON @.orders (client)",
    "CREATE VIEW @.new_view AS SELECT id FROM @.orders",
];

async fn run(session: &mut dyn DatabaseSession, sql: &str) {
    let result = session.execute(sql, QueryOptions::default()).await;
    result.unwrap_or_else(|e| panic!("{e}\n{sql}"));
}

async fn recreate(session: &mut dyn DatabaseSession, statements: &[&str]) -> SchemaModel {
    run(session, &format!("DROP SCHEMA IF EXISTS {SCHEMA} CASCADE")).await;
    run(session, &format!("CREATE SCHEMA {SCHEMA}")).await;
    for sql in statements {
        run(session, &sql.replace('@', SCHEMA)).await;
    }
    read(session).await
}

async fn read(session: &mut dyn DatabaseSession) -> SchemaModel {
    let mut model = session.read_schema().await.unwrap();
    model.tables.retain(|t| t.name.schema == SCHEMA);
    model.enums.retain(|e| e.name.schema == SCHEMA);
    model.opaque.retain(|o| o.name.schema == SCHEMA);
    model
}

/// As if both had been read from separate databases, which is how they are really compared.
fn from_another_database(model: &SchemaModel) -> SchemaModel {
    let json = serde_json::to_string(model).unwrap();
    serde_json::from_str(&json.replace("\"c:", "\"c:other-")).unwrap()
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn the_draft_leaves_both_databases_alike() {
    let url = std::env::var("DBCRAFT_TEST_PG_URL").expect("DBCRAFT_TEST_PG_URL is not set");
    let mut config = ConnectionConfig::postgres("live", "", 0, "", "", None);
    config.url = Some(url);
    config.move_url_password_to_secret();
    let mut session = PostgresDriver::new().open_session(&config).await.unwrap();
    let session = session.as_mut();

    let wanted = from_another_database(&recreate(session, AFTER).await);
    let before = recreate(session, BEFORE).await;
    let migration = Migration::new(before, wanted, MigrationOptions::default());
    let plan = &migration.plan;
    assert_eq!(plan.unsupported, Vec::<String>::new());
    // One by one, because `apply_migration` works on the whole database and these are parts of it.
    run(session, "BEGIN").await;
    for sql in plan.opening.iter().chain(plan.steps.iter().map(|s| &s.sql)) {
        run(session, sql).await;
    }
    run(session, "COMMIT").await;
    let result = differences(&migration.design, &read(session).await);
    assert_eq!(result.structural, Vec::<String>::new());
    run(session, &format!("DROP SCHEMA {SCHEMA} CASCADE")).await;
}
