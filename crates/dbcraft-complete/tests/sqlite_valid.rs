//! Every proposal, tried in a real SQLite.
mod common;
#[path = "common/engine.rs"]
mod engine;

use common::index;
use dbcraft_complete::{ProposalKind, SchemaIndex};
use dbcraft_core::{ConnectionConfig, DatabaseDriver, EngineKind};
use dbcraft_sqlite::SqliteDriver;
use engine::{builtins, column, explain, run, Results, Session, Whole};

const KEYWORDS: &str = "abort action add after all alter always analyze and as asc attach \
autoincrement before begin between by cascade case cast check collate column commit conflict \
constraint create cross current current_date current_time current_timestamp database default \
deferrable deferred delete desc detach distinct do drop each else end escape except exclude \
exclusive exists explain fail filter first following for foreign from full generated glob group \
groups having if ignore immediate in index indexed initially inner insert instead intersect into \
is isnull join key last left like limit match materialized natural no not nothing notnull null \
nulls of offset on or order others outer over partition plan pragma preceding primary query raise \
range recursive references regexp reindex release rename replace restrict returning right rollback \
row rows savepoint select set table temp temporary then ties to transaction trigger unbounded \
union unique update using vacuum values view virtual when where window with without";

async fn open() -> Session {
    let config = ConnectionConfig::sqlite_memory("test");
    SqliteDriver::new().open_session(&config).await.unwrap()
}

async fn read(session: &mut Session) -> SchemaIndex {
    index(session.read_schema().await.unwrap())
}

#[tokio::test]
async fn proposals_are_valid() {
    let mut session = open().await;
    let s = &mut session;
    for sql in [
        "ATTACH ':memory:' AS \"old data\"",
        "CREATE TABLE customers (Id INTEGER PRIMARY KEY, \"full name\" TEXT, año INTEGER)",
        "CREATE TABLE \"Order\" (id INTEGER PRIMARY KEY, customer REFERENCES customers, \
         \"group\" TEXT, \"a\"\"b\" TEXT, \"it's\" TEXT, \"1st\" TEXT, twice AS (id * 2))",
        "CREATE TABLE pair (a INTEGER, b INTEGER, PRIMARY KEY (a, b))",
        "CREATE TABLE uses (x INTEGER, y INTEGER, FOREIGN KEY (x, y) REFERENCES pair (a, b))",
        "CREATE TABLE \"old data\".customers (id INTEGER, reason TEXT)",
        "CREATE TABLE \"old data\".\"Años\" (\"Año\" INTEGER)",
        "CREATE VIEW summary (who, \"how much\") AS SELECT c.\"full name\", o.id FROM customers c \
         JOIN \"Order\" o ON o.customer = c.Id",
        "CREATE VIEW \"all\" AS SELECT * FROM \"Order\"",
        "CREATE VIRTUAL TABLE search USING fts5(title, body)",
    ] {
        run(s, sql).await;
    }
    let index = read(s).await;
    let mut results = Results::default();
    for sql in [
        "select * from |",
        "select * from \"old data\".|",
        "select | from customers",
        "select | from \"Order\"",
        "select o.| from \"Order\" o",
        "select | from customers c, \"Order\" o",
        "select | from customers, \"old data\".customers x",
        "select x.| from \"old data\".customers x",
        "select v.| from \"all\" v",
        "select | from summary",
        "select | from search",
        "select * from customers c where | is null",
        "select * from customers c where exists (select 1 from \"Order\" where | is null)",
        "select * from customers order by |",
        "select | from (select \"full name\", id as \"my id\" from customers) q",
        "with w (\"x y\", z) as (select 1, 2) select | from w",
        "with w as (select 1 as a) select * from |",
        "insert into |",
        "insert into \"Order\" (|) values (null)",
        "insert into pair (a, |) values (1, 2)",
        "update \"Order\" set | = null",
        "update customers set año = 1 returning |",
        "select [f|] from customers",
    ] {
        // Not every table can be written to without naming its columns.
        let whole = match sql {
            "insert into |" => Whole::Nothing,
            _ => Whole::All,
        };
        results.check(s, &index, &[], sql, &whole).await;
    }
    for sql in [
        "select * from customers c join \"Order\" o on |",
        "select * from uses join pair on |",
    ] {
        let whole = Whole::Only(ProposalKind::JoinCondition);
        results.check(s, &index, &[], sql, &whole).await;
    }
    for sql in GRAMMAR {
        results.check(s, &index, &[], sql, &Whole::Nothing).await;
    }
    results.assert();
}

const GRAMMAR: &[&str] = &[
    "explain |",
    "select * from customers |",
    "select * from customers c |",
    "select * from customers c join pair p |",
    "select * from customers c join pair p on c.id = p.a |",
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
    "insert into customers values (1, 2, 3) |",
    "insert into customers values (1, 2, 3) on |",
    "insert into customers values (1, 2, 3) on conflict |",
    "insert into customers values (1, 2, 3) on conflict (id) |",
    "insert into customers values (1, 2, 3) on conflict (id) do |",
    "update customers |",
    "update customers set id = 1 |",
    "update customers set id = |",
    "delete |",
    "delete from customers |",
    "delete from customers where id = 1 |",
];

#[tokio::test]
async fn names_that_are_keywords_are_quoted() {
    let mut session = open().await;
    let s = &mut session;
    for word in KEYWORDS.split_whitespace() {
        run(s, &format!("CREATE TABLE \"{word}\" (\"{word}\")")).await;
    }
    let columns: Vec<_> = KEYWORDS
        .split_whitespace()
        .map(|w| format!("\"{w}\""))
        .collect();
    run(s, &format!("CREATE TABLE every ({})", columns.join(", "))).await;
    let index = read(s).await;
    let mut results = Results::default();
    for sql in [
        "select * from |",
        "select | from every",
        "select e.| from every e",
        "insert into every (|) values (null)",
        "update every set | = null",
    ] {
        results.check(s, &index, &[], sql, &Whole::All).await;
    }
    results.assert();
}

#[tokio::test]
async fn builtin_functions_exist() {
    let mut session = open().await;
    let known = column(&mut session, "SELECT name FROM pragma_function_list").await;
    for name in builtins(EngineKind::Sqlite) {
        // Those that return rows are not in the list, and these three have no parentheses.
        let sql = match name.starts_with("current_") {
            true => format!("SELECT {name}"),
            false => format!("SELECT * FROM {name}('x')"),
        };
        let is_known = known.contains(&name) || explain(&mut session, &sql).await.is_none();
        assert!(is_known, "{name}");
    }
}
