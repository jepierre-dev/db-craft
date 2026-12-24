//! Prints how long it takes to work with 5,000 tables. It uses a schema of its own, which is
//! dropped at the end, in a database where nobody is changing anything meanwhile:
//! `DBCRAFT_TEST_PG_URL=postgres://user:pass@host:5432/db cargo test --release -p dbcraft-postgres --test schema_speed -- --ignored --nocapture`
use std::time::Instant;

use dbcraft_core::domain::schema::QualifiedName;
use dbcraft_core::{
    ConnectionConfig, DatabaseDriver, DatabaseSession, EngineKind, ExecutionOutcome, QueryOptions,
};
use dbcraft_postgres::PostgresDriver;
use dbcraft_schema::{diff, generate_ddl};

#[path = "../../dbcraft-schema/tests/common/full_speed.rs"]
mod full_speed;
#[path = "../../dbcraft-schema/tests/common/speed.rs"]
mod speed;

const MANY: usize = 5_000;
const BATCH: usize = 200;

async fn open() -> Box<dyn DatabaseSession> {
    let url = std::env::var("DBCRAFT_TEST_PG_URL").expect("DBCRAFT_TEST_PG_URL is not set");
    let mut config = ConnectionConfig::postgres("live", "", 0, "", "", None);
    config.url = Some(url);
    config.move_url_password_to_secret();
    PostgresDriver::new().open_session(&config).await.unwrap()
}

async fn run(session: &mut dyn DatabaseSession, sql: &str) {
    let result = session.execute(sql, QueryOptions::default()).await;
    result.unwrap_or_else(|e| panic!("{e}\n{sql}"));
}

async fn drop_schema(session: &mut dyn DatabaseSession, schema: &str) {
    run(session, "SET client_min_messages = warning").await;
    run(session, &format!("DROP SCHEMA IF EXISTS {schema} CASCADE")).await;
}

#[tokio::test]
#[ignore = "only measures, and needs DBCRAFT_TEST_PG_URL"]
async fn reads_five_thousand_tables() {
    full_speed::ask_for_full_speed();
    let schema = "dbcraft_speed_many";
    let mut session = open().await;
    let s = session.as_mut();
    drop_many(s, schema).await;
    run(s, &format!("CREATE SCHEMA {schema}")).await;
    // In batches: a single transaction would need more locks than the server allows.
    for start in (1..=MANY).step_by(BATCH) {
        let sql = format!(
            "DO $$ BEGIN FOR i IN {start}..{} LOOP EXECUTE format('CREATE TABLE {schema}.t%s (
                id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
                parent bigint REFERENCES {schema}.t%s ON DELETE CASCADE,
                code varchar(20) NOT NULL UNIQUE, name text NOT NULL, amount numeric(12,2) DEFAULT 0,
                active boolean DEFAULT true, notes text, data jsonb,
                created timestamptz DEFAULT now(), updated timestamptz,
                CHECK (amount >= 0))', i, greatest(i - 1, 1));
            EXECUTE format('CREATE INDEX ON {schema}.t%s (name, created DESC)', i);
            END LOOP; END $$",
            start + BATCH - 1
        );
        run(s, &sql).await;
    }

    let mut base = s.read_schema().await.unwrap();
    let change = format!("COMMENT ON TABLE {schema}.t1 IS '@'");
    speed::measure_cache(s, base.tables.len(), &change).await;
    base.tables.retain(|t| t.name.schema == schema);
    let model = base;
    let start = Instant::now();
    let script = generate_ddl(&model, EngineKind::Postgres);
    let ddl = start.elapsed().as_millis();
    let start = Instant::now();
    let changes = diff(&model, &model.clone()).changes;
    let comparison = start.elapsed().as_millis();
    drop_many(s, schema).await;

    println!(
        "{MANY} tables, {} columns: DDL {ddl} ms ({} statements), diff {comparison} ms",
        model.tables.iter().map(|t| t.columns.len()).sum::<usize>(),
        script.statements.len()
    );
    assert_eq!(model.tables.len(), MANY);
    assert_eq!(changes, []);
    let last = model.table(&QualifiedName::new(schema, "t5000")).unwrap();
    assert_eq!((last.columns.len(), last.constraints.len()), (10, 4));
    assert_eq!(last.indexes.len(), 1);
}

async fn drop_many(session: &mut dyn DatabaseSession, schema: &str) {
    run(session, "SET client_min_messages = warning").await;
    let count = format!("SELECT count(*) FROM pg_tables WHERE schemaname = '{schema}'");
    let drop = format!(
        "DO $$ DECLARE t text; BEGIN FOR t IN SELECT tablename FROM pg_tables
            WHERE schemaname = '{schema}' ORDER BY length(tablename) DESC, tablename DESC
            LIMIT {BATCH} LOOP EXECUTE format('DROP TABLE {schema}.%I CASCADE', t);
            END LOOP; END $$"
    );
    loop {
        let result = session.execute(&count, QueryOptions::default()).await;
        let ExecutionOutcome::Rows(rows) = result.unwrap() else {
            panic!("expected rows");
        };
        if rows.rows.value(0, 0).unwrap().display_compact() == "0" {
            break;
        }
        run(session, &drop).await;
    }
    drop_schema(session, schema).await;
}
