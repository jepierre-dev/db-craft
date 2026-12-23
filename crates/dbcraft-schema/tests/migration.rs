mod common;

use common::*;
use dbcraft_core::EngineKind::{Postgres, Sqlite};
use dbcraft_schema::draft_migration;

#[test]
fn equal_schemas_need_nothing_and_different_engines_cannot_be_migrated() {
    let shop = |engine| {
        let columns = ["id integer NOT NULL", "name text"];
        model(engine, vec![table(engine, name("", "t"), &columns)])
    };
    let same = shop(Postgres);
    let script = draft_migration(&same, &same.clone()).unwrap();
    assert!(script.steps.is_empty() && script.pending.is_empty());
    assert_eq!(draft_migration(&shop(Postgres), &shop(Sqlite)), None);
}

#[test]
fn tables_are_dropped_after_the_ones_that_refer_to_them() {
    let new = |table_name: &str, parent: Option<&str>| {
        let columns = ["id integer NOT NULL", "parent integer"];
        let mut table = table(Postgres, name("public", table_name), &columns);
        let link = parent.map(|p| foreign_key(&["parent"], name("public", p), &["id"]));
        table.constraints.extend(link);
        table
    };
    let tables = vec![new("a", None), new("b", Some("a")), new("c", Some("b"))];
    let script = draft_migration(&model(Postgres, tables), &model(Postgres, vec![])).unwrap();
    let sql: Vec<_> = script.steps.iter().map(|s| s.sql.as_str()).collect();
    assert_eq!(
        sql,
        [
            "DROP TABLE \"public\".\"c\"",
            "DROP TABLE \"public\".\"b\"",
            "DROP TABLE \"public\".\"a\"",
        ]
    );
}

#[test]
fn what_sqlite_cannot_alter_is_listed_and_never_guessed() {
    let columns = ["id INTEGER NOT NULL", "a TEXT"];
    let before = model(Sqlite, vec![table(Sqlite, name("main", "t"), &columns)]);
    let mut after = before.clone();
    after.tables[0].columns[1].column_type = column(Sqlite, "a INTEGER").column_type;
    after.tables[0]
        .columns
        .push(column(Sqlite, "b TEXT NOT NULL"));
    let script = draft_migration(&before, &after).unwrap();
    assert!(script.steps.is_empty(), "{script:?}");
    assert_eq!(script.pending.len(), 2, "{script:?}");
}
