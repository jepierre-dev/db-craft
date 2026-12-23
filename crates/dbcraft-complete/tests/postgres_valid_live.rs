//! Every proposal, tried in a real PostgreSQL. Ignored by default. It uses two schemas of its own
//! (`dbcraft_test_*`), which are dropped at the end:
//! `DBCRAFT_TEST_PG_URL=postgres://user:pass@host:5432/db cargo test -p dbcraft-complete --test postgres_valid_live -- --ignored`
mod common;
#[path = "common/engine.rs"]
mod engine;

use common::index;
use dbcraft_complete::{ProposalKind, SchemaIndex};
use dbcraft_core::{ConnectionConfig, DatabaseDriver, EngineKind};
use dbcraft_postgres::PostgresDriver;
use engine::{builtins, column, run, Results, Session, Whole};

const FIRST: &str = "dbcraft_test_complete";
const SECOND: &str = "dbcraft_test_Complete 2";
const WORDS: &str = "dbcraft_test_words";

async fn open() -> Session {
    let url = std::env::var("DBCRAFT_TEST_PG_URL").expect("DBCRAFT_TEST_PG_URL is not set");
    let mut config = ConnectionConfig::postgres("live", "", 0, "", "", None);
    config.url = Some(url);
    config.move_url_password_to_secret();
    PostgresDriver::new().open_session(&config).await.unwrap()
}

/// Only what is in these schemas: others may be changing theirs.
async fn read(session: &mut Session, schemas: &[&str]) -> SchemaIndex {
    let mut model = session.read_schema().await.unwrap();
    let is_ours = |schema: &str| schemas.contains(&schema);
    model.tables.retain(|t| is_ours(&t.name.schema));
    model.enums.retain(|e| is_ours(&e.name.schema));
    model
        .opaque
        .retain(|o| is_ours(&o.name.schema) || is_ours(&o.name.name));
    index(model)
}

async fn drop_schemas(session: &mut Session, schemas: &[&str]) {
    run(session, "SET client_min_messages = warning").await;
    for schema in schemas {
        run(
            session,
            &format!("DROP SCHEMA IF EXISTS \"{schema}\" CASCADE"),
        )
        .await;
    }
}

const OBJECTS: &[&str] = &[
    "CREATE SCHEMA @",
    "CREATE SCHEMA #",
    "CREATE TYPE @.state AS ENUM ('new', 'it''s sent', 'C:\\dir')",
    "CREATE TYPE #.\"Odd State\" AS ENUM ('ñ')",
    "CREATE TABLE @.customers (id integer PRIMARY KEY, \"Full Name\" text, año integer)",
    "CREATE TABLE @.\"order\" (id integer PRIMARY KEY, customer integer REFERENCES @.customers, \
     \"group\" text, \"a\"\"b\" text, \"it's\" text, \"1st\" text, state @.state, \
     odd #.\"Odd State\", twice integer GENERATED ALWAYS AS (id * 2) STORED)",
    "CREATE TABLE #.pair (a integer, \"B\" integer, PRIMARY KEY (a, \"B\"))",
    "CREATE TABLE @.uses (x integer, y integer, FOREIGN KEY (x, y) REFERENCES #.pair (a, \"B\"))",
    "CREATE TABLE #.customers (code text, reason text)",
    "CREATE TABLE @.parts (id integer REFERENCES @.customers, \"When\" date) PARTITION BY RANGE (id)",
    "CREATE TABLE @.part PARTITION OF @.parts FOR VALUES FROM (1) TO (9)",
    "CREATE VIEW @.summary (who, \"how much\") AS SELECT c.\"Full Name\", count(*) FROM \
     @.customers c JOIN @.\"order\" o ON o.customer = c.id GROUP BY 1",
    "CREATE MATERIALIZED VIEW #.\"every\" AS SELECT * FROM @.\"order\"",
    "CREATE FUNCTION @.today() RETURNS date LANGUAGE sql AS 'SELECT current_date'",
    "CREATE FUNCTION #.\"Odd one\"() RETURNS integer LANGUAGE sql AS 'SELECT 1'",
    "CREATE FUNCTION @.listed() RETURNS SETOF @.customers LANGUAGE sql \
     AS 'SELECT * FROM @.customers'",
];

const WHOLE: &[&str] = &[
    "select * from |",
    "select * from \"dbcraft_test_Complete 2\".|",
    "select | from customers",
    "select | from \"order\"",
    "select o.| from \"order\" o",
    "select | from customers c, \"order\" o",
    "select | from customers, \"dbcraft_test_Complete 2\".customers x",
    "select v.| from every v",
    "select | from summary",
    "select | from parts",
    "select * from customers c where | is null",
    "select * from customers c where exists (select 1 from \"order\" where | is null)",
    "select * from customers c, lateral (select | from \"order\") q",
    "select * from customers order by |",
    "select | from (select id as \"my id\", * from customers) q",
    "with w (\"x y\", z) as (select 1, 2) select | from w",
    "with w as (select 1 as a) select * from |",
    "insert into \"order\" (|) overriding system value select null",
    "insert into \"dbcraft_test_Complete 2\".pair (a, |) values (1, 2)",
    "update \"order\" set | = null",
    "update \"order\" set id = 1 returning |",
    "delete from \"order\" o using customers c where | is null",
];

const GRAMMAR: &[&str] = &[
    "explain |",
    "select * from customers |",
    "select * from customers c |",
    "select * from customers c join uses u |",
    "select * from customers c join uses u on c.id = u.x |",
    "select * from customers where id |",
    "select * from customers where id is |",
    "select * from customers where id = 1 |",
    "select * from customers where |",
    "select id |",
    "select id | from customers",
    "select count(*) |",
    "select count(|",
    "select * |",
    "select id from customers group by id |",
    "select id from customers order by id |",
    "select id from customers order by id desc |",
    "select id from customers union |",
    "select id from customers limit 1 |",
    "select case |",
    "select case when id = 1 |",
    "select case when id = 1 then 1 |",
    "select case id when 1 then 1 else 2 |",
    "select sum(id) over (|",
    "select sum(id) over (partition by id |",
    "select cast(id as |",
    "select id::|",
    "select * from (|",
    "select * from (select id from customers |",
    "with |",
    "with a |",
    "with a as |",
    "with a as (select 1) |",
    "insert |",
    "insert into customers |",
    "insert into customers (id) |",
    "insert into customers values (|",
    "insert into customers values (1) |",
    "insert into customers values (1) on |",
    "insert into customers values (1) on conflict |",
    "insert into customers values (1) on conflict (id) |",
    "insert into customers values (1) on conflict (id) do |",
    "update customers |",
    "update customers set id = 1 |",
    "update customers set id = |",
    "delete |",
    "delete from customers |",
    "delete from customers where id = 1 |",
];

#[tokio::test]
#[ignore = "needs DBCRAFT_TEST_PG_URL"]
async fn proposals_are_valid() {
    let mut session = open().await;
    let s = &mut session;
    drop_schemas(s, &[FIRST, SECOND]).await;
    for sql in OBJECTS {
        let sql = sql
            .replace('@', FIRST)
            .replace('#', &format!("\"{SECOND}\""));
        run(s, &sql).await;
    }
    let index = read(s, &[FIRST, SECOND]).await;
    let mut results = Results::default();
    for path in [&[FIRST][..], &[FIRST, SECOND], &[SECOND, FIRST]] {
        let path: Vec<_> = path.iter().map(|p| p.to_string()).collect();
        let names: Vec<_> = path.iter().map(|p| format!("\"{p}\"")).collect();
        run(s, &format!("SET search_path = {}", names.join(", "))).await;
        for sql in WHOLE {
            // It is not in the first path, and it has to be there without its schema.
            let sql = sql.replace("from every", &format!("from \"{SECOND}\".every"));
            let sql = match path[0] == SECOND {
                true => sql
                    .replace("from customers", &format!("from {FIRST}.customers"))
                    .replace("using customers", &format!("using {FIRST}.customers")),
                false => sql,
            };
            results.check(s, &index, &path, &sql, &Whole::All).await;
        }
        for sql in [
            "select * from {}.customers c join \"order\" o on |",
            "select * from uses join \"{2}\".pair on |",
            "select * from parts p join {}.customers c on |",
        ] {
            let sql = sql.replace("{}", FIRST).replace("{2}", SECOND);
            let whole = Whole::Only(ProposalKind::JoinCondition);
            results.check(s, &index, &path, &sql, &whole).await;
        }
        for sql in [
            "select * from \"order\" where state = |",
            "update \"order\" set odd = |",
            "select * from \"order\" where state = '|'",
            "select * from \"order\" where state = '|",
        ] {
            let whole = Whole::Only(ProposalKind::EnumValue);
            results.check(s, &index, &path, sql, &whole).await;
        }
        // The path makes no difference to the grammar.
        let is_first = path == [FIRST];
        for sql in GRAMMAR.iter().filter(|_| is_first) {
            results.check(s, &index, &path, sql, &Whole::Nothing).await;
        }
    }
    drop_schemas(s, &[FIRST, SECOND]).await;
    results.assert();
}

#[tokio::test]
#[ignore = "needs DBCRAFT_TEST_PG_URL"]
async fn names_that_are_keywords_are_quoted() {
    let mut session = open().await;
    let s = &mut session;
    drop_schemas(s, &[WORDS]).await;
    run(s, &format!("CREATE SCHEMA {WORDS}")).await;
    let words = column(s, "SELECT word FROM pg_get_keywords()").await;
    for word in &words {
        run(
            s,
            &format!("CREATE TABLE {WORDS}.\"{word}\" (\"{word}\" text)"),
        )
        .await;
    }
    let columns: Vec<_> = words.iter().map(|w| format!("\"{w}\" text")).collect();
    let columns = columns.join(", ");
    run(s, &format!("CREATE TABLE {WORDS}.every ({columns})")).await;
    run(s, &format!("SET search_path = {WORDS}")).await;
    let index = read(s, &[WORDS]).await;
    let path = [WORDS.to_string()];
    let mut results = Results::default();
    for sql in [
        "select * from |",
        "select | from every",
        "select e.| from every e",
        "insert into every (|) values (null)",
        "update every set | = null",
    ] {
        results.check(s, &index, &path, sql, &Whole::All).await;
    }
    results.assert();
    drop_schemas(s, &[WORDS]).await;
}

#[tokio::test]
#[ignore = "needs DBCRAFT_TEST_PG_URL"]
async fn builtin_functions_exist() {
    let mut session = open().await;
    let known = column(&mut session, "SELECT DISTINCT proname FROM pg_proc").await;
    let missing: Vec<_> = builtins(EngineKind::Postgres)
        .into_iter()
        .filter(|name| !known.contains(name))
        .collect();
    // These are part of the grammar instead.
    let grammar = "coalesce current_date current_time current_timestamp greatest grouping least \
                   localtimestamp nullif trim";
    assert_eq!(missing.join(" "), grammar);
}
