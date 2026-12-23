//! Schema tests against a real PostgreSQL server, ignored by default. Everything they create
//! lives in schemas of their own (`dbcraft_test_*`), which are dropped at the end:
//! `DBCRAFT_TEST_PG_URL=postgres://user:pass@host:5432/db cargo test -p dbcraft-postgres --test schema_live -- --ignored`
use std::time::Instant;

use dbcraft_core::domain::schema::{
    IdentityKind, IndexKey, LogicalType, OpaqueKind, QualifiedName, SchemaModel, Table, TableOption,
};
use dbcraft_core::{
    ConnectionConfig, DatabaseDriver, DatabaseSession, EngineKind, ExecutionOutcome, QueryOptions,
    TxState,
};
use dbcraft_postgres::PostgresDriver;
use dbcraft_schema::{diff, generate_ddl, rename_column, rename_table, validate, Action, Risk};

/// An extension can only be installed once per database, so these tests take turns.
static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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

/// The model without anything other tests or people may have in the same database.
async fn read(session: &mut dyn DatabaseSession, schema: &str) -> SchemaModel {
    let mut model = session.read_schema().await.unwrap();
    model.tables.retain(|t| t.name.schema == schema);
    model.enums.retain(|e| e.name.schema == schema);
    model.opaque.retain(|o| {
        let definition = o.definition.as_deref().unwrap_or_default();
        o.name.schema == schema || o.name.name == schema || definition.contains(schema)
    });
    model
}

fn table<'a>(model: &'a SchemaModel, schema: &str, name: &str) -> &'a Table {
    let table = model.table(&QualifiedName::new(schema, name));
    table.unwrap_or_else(|| panic!("{name} is not modeled"))
}

/// `@` stands for the schema.
const SHOP: &[&str] = &[
    "CREATE SCHEMA @",
    "CREATE EXTENSION hstore SCHEMA @",
    "CREATE TYPE @.\"Order State\" AS ENUM ('new', 'it''s paid', 'sent')",
    "COMMENT ON TYPE @.\"Order State\" IS 'Life of an order'",
    "CREATE DOMAIN @.email AS text COLLATE \"C\" DEFAULT 'x@y' NOT NULL CHECK (VALUE LIKE '%@%')",
    "CREATE TYPE @.address AS (street text, \"zip code\" varchar(10))",
    "CREATE TYPE @.price_range AS RANGE (subtype = numeric)",
    "CREATE FUNCTION @.next_code() RETURNS text LANGUAGE sql AS $$ SELECT 'A;' || 1 $$",
    "CREATE SEQUENCE @.tickets AS integer START 100 INCREMENT 5 CACHE 3 CYCLE",
    "CREATE TABLE @.customers (
        id bigint GENERATED ALWAYS AS IDENTITY (START WITH 1000 INCREMENT BY 10) PRIMARY KEY,
        mail @.email,
        home @.address,
        code text DEFAULT @.next_code(),
        ticket integer DEFAULT nextval('@.tickets'),
        attributes @.hstore,
        \"Full Name\" character varying(80) COLLATE \"C\" NOT NULL,
        search text GENERATED ALWAYS AS (lower(\"Full Name\")) STORED,
        balance numeric(12,2) DEFAULT 0 NOT NULL,
        tags text[] DEFAULT '{}',
        created timestamp with time zone DEFAULT now(),
        last_order integer,
        CONSTRAINT one_code UNIQUE (code) INCLUDE (ticket) DEFERRABLE
    )",
    "ALTER TABLE @.customers ADD CONSTRAINT positive CHECK (balance >= 0::numeric) NOT VALID",
    "COMMENT ON TABLE @.customers IS 'People who buy; it''s \\ important'",
    "COMMENT ON COLUMN @.customers.\"Full Name\" IS 'As shown'",
    "COMMENT ON CONSTRAINT positive ON @.customers IS 'No debts'",
    "CREATE TABLE @.orders (
        id serial,
        region smallint,
        state @.\"Order State\" DEFAULT 'new' NOT NULL,
        customer bigint REFERENCES @.customers ON DELETE CASCADE ON UPDATE RESTRICT,
        note text,
        PRIMARY KEY (id, region),
        CONSTRAINT short CHECK (state IN ('new', 'sent') OR length(note) < 10)
    )",
    "CREATE UNIQUE INDEX order_ids ON @.orders (id)",
    // Circular, and pointing at a unique index instead of a constraint.
    "ALTER TABLE @.customers ADD CONSTRAINT last FOREIGN KEY (last_order)
        REFERENCES @.orders (id) DEFERRABLE INITIALLY DEFERRED",
    "CREATE TABLE @.lines (
        order_id integer, region smallint, n integer, during tstzrange, room integer,
        FOREIGN KEY (order_id, region) REFERENCES @.orders (id, region)
            ON DELETE SET NULL (order_id),
        CONSTRAINT no_overlap EXCLUDE USING gist (during WITH &&)
    ) WITH (fillfactor = 70)",
    "CREATE UNLOGGED TABLE @.cache (key text PRIMARY KEY WITH (fillfactor = 50), value jsonb)",
    "CREATE INDEX plain ON @.orders (customer DESC, id)",
    "CREATE INDEX partial ON @.orders (lower(note), (id + 1)) WHERE state = 'new'",
    "CREATE INDEX covering ON @.orders USING btree (note text_pattern_ops) INCLUDE (id)",
    "CREATE INDEX by_value ON @.cache USING gin (value)",
    "COMMENT ON INDEX @.plain IS 'For the list'",
    "CREATE TABLE @.empty ()",
    "CREATE TABLE @.archive (reason text) INHERITS (@.lines)",
    "CREATE TABLE @.events (at date NOT NULL, id integer, body text DEFAULT 'none',
        PRIMARY KEY (at, id)) PARTITION BY RANGE (at)",
    "CREATE TABLE @.events_2026 PARTITION OF @.events
        FOR VALUES FROM ('2026-01-01') TO ('2027-01-01')",
    "CREATE INDEX ON @.events (body)",
    "ALTER TABLE @.events_2026 ALTER COLUMN body SET DEFAULT 'late'",
    "CREATE TABLE @.event_notes (at date, id integer, FOREIGN KEY (at, id) REFERENCES @.events)",
    "CREATE FUNCTION @.recent() RETURNS SETOF @.orders LANGUAGE sql AS 'SELECT * FROM @.orders'",
    "CREATE FUNCTION @.stamp() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END $$",
    "CREATE AGGREGATE @.total(numeric) (SFUNC = numeric_add, STYPE = numeric, INITCOND = '0')",
    // `aa_first` needs `zz_base`, against the alphabetical order.
    "CREATE VIEW @.zz_base AS SELECT id, note FROM @.recent()",
    "CREATE VIEW @.aa_first WITH (security_barrier) AS SELECT id FROM @.zz_base",
    "CREATE MATERIALIZED VIEW @.per_state AS SELECT state, count(*) AS n FROM @.orders GROUP BY 1",
    "CREATE UNIQUE INDEX per_state_key ON @.per_state (state)",
    "CREATE TRIGGER stamp BEFORE UPDATE ON @.orders FOR EACH ROW EXECUTE FUNCTION @.stamp()",
    "ALTER TABLE @.orders DISABLE TRIGGER stamp",
    "CREATE RULE keep AS ON DELETE TO @.cache DO INSTEAD NOTHING",
    "ALTER TABLE @.orders ENABLE ROW LEVEL SECURITY",
    "CREATE POLICY own ON @.orders FOR SELECT TO PUBLIC USING (customer > 0)",
    "CREATE STATISTICS @.correlated ON id, customer FROM @.orders",
    "ALTER TABLE @.orders ALTER COLUMN note SET STORAGE EXTERNAL",
    "CREATE COLLATION @.spanish (provider = icu, locale = 'es')",
];

async fn create_shop(session: &mut dyn DatabaseSession, schema: &str) {
    // The extension of a test that did not finish would get in the way.
    for leftover in ["dbcraft_test_trip", "dbcraft_test_rename"] {
        drop_schema(session, leftover).await;
    }
    for sql in SHOP {
        // Addresses such as `x@y` keep their at sign.
        let sql = sql.replace("@.", &format!("{schema}."));
        let sql = sql.replace("SCHEMA @", &format!("SCHEMA {schema}"));
        run(session, &sql).await;
    }
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn generated_ddl_recreates_an_equivalent_schema() {
    let schema = "dbcraft_test_trip";
    let _turn = TURN.lock().await;
    let mut session = open().await;
    let s = session.as_mut();
    create_shop(s, schema).await;
    let original = read(s, schema).await;
    describes_the_shop(&original, schema);

    let script = generate_ddl(&original, EngineKind::Postgres);
    // The collation is the only object PostgreSQL cannot print.
    assert_eq!(script.warnings.len(), 1, "{:#?}", script.warnings);
    drop_schema(s, schema).await;
    for sql in &script.statements {
        run(s, sql).await;
    }
    run(
        s,
        &format!("CREATE COLLATION {schema}.spanish (provider = icu, locale = 'es')"),
    )
    .await;
    let copy = read(s, schema).await;
    drop_schema(s, schema).await;

    assert_eq!(diff(&original, &copy).changes, []);
    // The same text again means that nothing changed, not even what `diff` might overlook.
    let again = generate_ddl(&copy, EngineKind::Postgres);
    for (first, second) in script.statements.iter().zip(&again.statements) {
        assert_eq!(first, second);
    }
    assert_eq!(script, again);
}

fn describes_the_shop(model: &SchemaModel, schema: &str) {
    assert_eq!(validate(model), []);
    let customers = table(model, schema, "customers");
    let id = customers.column("id").unwrap().identity.as_ref().unwrap();
    assert_eq!(id.kind, IdentityKind::Always);
    assert_eq!(
        id.options.as_deref(),
        Some("INCREMENT BY 10 START WITH 1000")
    );
    let name = customers.column("Full Name").unwrap();
    assert_eq!(name.column_type.native, "character varying(80)");
    assert_eq!(name.comment.as_deref(), Some("As shown"));
    assert!(name.collation.is_some());
    assert!(customers.column("search").unwrap().generated.is_some());

    let orders = table(model, schema, "orders");
    let state = &orders.column("state").unwrap().column_type;
    assert_eq!(state.logical, LogicalType::Enum);
    assert_eq!(orders.primary_key().unwrap(), ["id", "region"]);
    let index = |name: &str| orders.indexes.iter().find(|i| i.name == name).unwrap();
    assert!(index("plain").parts[0].descending);
    assert!(
        index("plain").native.is_none(),
        "a simple index has no extras"
    );
    assert!(index("partial").predicate.is_some());
    assert!(matches!(
        index("partial").parts[0].key,
        IndexKey::Expression(_)
    ));
    assert!(index("covering").native.is_some());
    let simple = customers.constraints.iter().filter(|c| c.native.is_none());
    assert_eq!(
        simple.map(|c| c.name.clone().unwrap()).collect::<Vec<_>>(),
        ["customers_pkey"]
    );

    let cache = table(model, schema, "cache");
    assert_eq!(cache.options, [TableOption::Unlogged]);
    assert_eq!(cache.indexes[0].method.as_deref(), Some("gin"));
    assert_eq!(model.enums[0].values, ["new", "it's paid", "sent"]);

    for (kind, count) in [
        (OpaqueKind::Extension, 1),
        (OpaqueKind::Sequence, 2),
        (OpaqueKind::Type, 3),
        (OpaqueKind::Function, 3),
        (OpaqueKind::Aggregate, 1),
        (OpaqueKind::PartitionedTable, 1),
        (OpaqueKind::Partition, 1),
        (OpaqueKind::View, 2),
        (OpaqueKind::MaterializedView, 1),
        (OpaqueKind::Trigger, 1),
        (OpaqueKind::Rule, 1),
        (OpaqueKind::Policy, 1),
        (OpaqueKind::Statistics, 1),
        (OpaqueKind::Comment, 2),
        (OpaqueKind::Other("collation".to_string()), 1),
    ] {
        let found = model.opaque.iter().filter(|o| o.kind == kind).count();
        assert_eq!(found, count, "{kind:?}");
    }
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn renames_are_recognized_wherever_they_are_made() {
    let schema = "dbcraft_test_rename";
    let _turn = TURN.lock().await;
    let mut session = open().await;
    let s = session.as_mut();
    create_shop(s, schema).await;
    let before = read(s, schema).await;

    let mut edited = before.clone();
    let customers = table(&before, schema, "customers");
    let name = customers.column("Full Name").unwrap();
    assert!(rename_table(&mut edited, &customers.id, "clients"));
    assert!(rename_column(&mut edited, &customers.id, &name.id, "name"));
    assert_eq!(validate(&edited), []);

    for sql in [
        format!("ALTER TABLE {schema}.customers RENAME TO clients"),
        format!("ALTER TABLE {schema}.clients RENAME COLUMN \"Full Name\" TO name"),
        format!("ALTER TABLE {schema}.orders RENAME COLUMN id TO number"),
        format!("ALTER TABLE {schema}.orders RENAME COLUMN note TO remark"),
    ] {
        run(s, &sql).await;
    }
    let after = read(s, schema).await;
    drop_schema(s, schema).await;

    for (target, expected) in [(&edited, 2), (&after, 4)] {
        let changes = diff(&before, target).changes;
        let drops: Vec<_> = changes.iter().filter(|c| c.action.is_drop()).collect();
        assert!(drops.is_empty(), "{drops:#?}");
        assert!(changes.iter().all(|c| c.risk < Risk::Destructive));
        let is_certain = |action: &Action| {
            matches!(
                action,
                Action::RenameTable {
                    inferred: false,
                    ..
                } | Action::RenameColumn {
                    inferred: false,
                    ..
                }
            )
        };
        let renames = changes.iter().filter(|c| is_certain(&c.action)).count();
        assert_eq!(renames, expected, "{changes:#?}");
    }
    // A rename is the only change: keys, checks and indexes follow it.
    let changes = diff(&before, &edited).changes;
    assert_eq!(changes.len(), 2, "{changes:#?}");
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn reading_does_not_disturb_the_transaction_of_the_user() {
    let schema = "dbcraft_test_tx";
    let _turn = TURN.lock().await;
    let mut session = open().await;
    let s = session.as_mut();
    drop_schema(s, schema).await;
    for sql in [
        "BEGIN".to_string(),
        format!("CREATE SCHEMA {schema}"),
        format!("SET LOCAL search_path = {schema}"),
        "CREATE TABLE pending (id integer)".to_string(),
    ] {
        run(s, &sql).await;
    }
    let model = read(s, schema).await;
    assert_eq!(model.tables.len(), 1, "uncommitted tables are visible");
    assert_eq!(s.tx_state(), TxState::InTransaction);
    // Fails if reading had left its own `search_path` behind.
    run(s, "INSERT INTO pending VALUES (1)").await;
    run(s, "ROLLBACK").await;
    assert!(read(s, schema).await.tables.is_empty());
}

const MANY: usize = 5_000;
const BATCH: usize = 200;

/// Prints the time it takes: `-- --ignored --nocapture reads_five_thousand`. Use `--release`.
#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL and takes a while"]
async fn reads_five_thousand_tables() {
    let schema = "dbcraft_test_many";
    let _turn = TURN.lock().await;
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

    let mut times = Vec::new();
    let mut model = SchemaModel::empty(EngineKind::Postgres);
    for _ in 0..5 {
        let start = Instant::now();
        model = s.read_schema().await.unwrap();
        times.push(start.elapsed().as_millis());
    }
    model.tables.retain(|t| t.name.schema == schema);
    let start = Instant::now();
    let script = generate_ddl(&model, EngineKind::Postgres);
    let ddl = start.elapsed().as_millis();
    let start = Instant::now();
    let changes = diff(&model, &model.clone()).changes;
    let comparison = start.elapsed().as_millis();
    drop_many(s, schema).await;

    println!(
        "{MANY} tables, {} columns: read {times:?} ms, DDL {ddl} ms ({} statements), diff {comparison} ms",
        model.tables.iter().map(|t| t.columns.len()).sum::<usize>(),
        script.statements.len()
    );
    assert_eq!(model.tables.len(), MANY);
    assert_eq!(changes, []);
    let last = table(&model, schema, "t5000");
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
