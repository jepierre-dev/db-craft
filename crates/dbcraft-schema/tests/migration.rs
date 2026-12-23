mod common;

use common::*;
use dbcraft_core::domain::schema::*;
use dbcraft_core::EngineKind::{self, Postgres, Sqlite};
use dbcraft_schema::{plan_migration, reconcile, rename_column};

fn plan(from: &SchemaModel, to: &SchemaModel) -> MigrationPlan {
    plan_migration(from, to, MigrationOptions::default())
}

fn shop(engine: EngineKind) -> SchemaModel {
    let schema = if engine == Postgres { "public" } else { "main" };
    let users = table(engine, name(schema, "users"), &["id integer", "mail text"]);
    let mut orders = table(
        engine,
        name(schema, "orders"),
        &["id integer", "owner integer"],
    );
    let key = foreign_key(&["owner"], name(schema, "users"), &["id"]);
    orders.constraints.push(key);
    let logs = table(engine, name(schema, "logs"), &["id integer", "line text"]);
    model(engine, vec![users, orders, logs])
}

#[test]
fn nothing_to_do_means_no_steps() {
    for engine in [Postgres, Sqlite] {
        let shop = shop(engine);
        let plan = plan(&shop, &shop);
        assert!(plan.is_empty() && plan.checks.is_empty() && plan.to_sql().is_empty());
    }
}

#[test]
fn the_script_is_made_of_the_steps_and_what_surrounds_them() {
    for (engine, first, last) in [
        (Postgres, "BEGIN;", "COMMIT;"),
        (
            Sqlite,
            "PRAGMA legacy_alter_table = OFF;",
            "vuelven a su valor anterior",
        ),
    ] {
        let base = shop(engine);
        let mut design = base.clone();
        design.tables[2]
            .columns
            .push(column(engine, "level integer"));
        let plan = plan(&base, &design);
        let sql = plan.to_sql();
        assert_eq!(
            plan.steps.len(),
            1,
            "a simple column needs no rebuild: {sql}"
        );
        assert!(
            sql.starts_with(first) && sql.trim_end().ends_with(last),
            "{sql}"
        );
        assert!(sql.contains(&plan.steps[0].sql));
    }
}

#[test]
fn what_is_lost_is_listed_one_by_one() {
    for engine in [Postgres, Sqlite] {
        let base = shop(engine);
        let mut design = base.clone();
        design.tables.truncate(1);
        design.tables[0].columns.pop();
        let lost: Vec<_> = plan(&base, &design).destructive;
        let expected = [
            &base.tables[0].columns[1].id,
            &base.tables[1].id,
            &base.tables[2].id,
        ];
        assert_eq!(lost.len(), 3);
        assert!(expected
            .iter()
            .all(|id| lost.iter().any(|d| &d.object == *id)));
    }
}

#[test]
fn a_design_of_another_engine_cannot_be_applied() {
    let plan = plan(&shop(Postgres), &shop(Sqlite));
    assert!(plan.steps.is_empty() && plan.unsupported.len() == 1);
}

#[test]
fn a_view_cannot_be_recreated_with_a_column_that_changes_its_name() {
    let mut base = shop(Sqlite);
    let view = "CREATE VIEW main.mails AS SELECT mail FROM users";
    base.opaque
        .push(opaque(OpaqueKind::View, name("main", "mails"), view));
    let mut design = base.clone();
    let (table, mail) = (
        base.tables[0].id.clone(),
        base.tables[0].columns[1].id.clone(),
    );
    rename_column(&mut design, &table, &mail, "email");
    assert!(
        plan(&base, &design).unsupported.is_empty(),
        "SQLite updates it"
    );
    // The rebuild needs the text of the view, which nobody has updated.
    design.tables[0].columns[1].nullable = false;
    let plan = plan(&base, &design);
    assert!(plan.unsupported[0].contains("mails"), "{plan:#?}");
}

#[test]
fn external_changes_are_added_unless_they_meet_the_design() {
    let base = shop(Postgres);
    let mut design = base.clone();
    design.tables[1]
        .columns
        .push(column(Postgres, "total numeric"));
    assert_eq!(reconcile(&base, &design, &base).unwrap(), design);

    // Something new, something changed and something gone, all of it elsewhere.
    let mut current = base.clone();
    current.tables[2].columns.pop();
    current.tables[2]
        .columns
        .push(column(Postgres, "level integer"));
    let extra = table(Postgres, name("public", "extra"), &["id integer"]);
    current.tables.push(extra.clone());
    let merged = reconcile(&base, &design, &current).unwrap();
    assert_eq!(merged.tables[1], design.tables[1]);
    assert_eq!(merged.tables[2], current.tables[2]);
    assert_eq!(merged.tables[3], extra);
    assert_eq!(plan(&base, &design), plan(&current, &merged));

    current = base.clone();
    current.tables.remove(2);
    assert_eq!(reconcile(&base, &design, &current).unwrap().tables.len(), 2);

    let edits: [fn(&mut SchemaModel); 4] = [
        // The same table.
        |m| m.tables[1].comment = Some("x".to_string()),
        |m| drop(m.tables.remove(1)),
        |m| drop(m.tables[1].columns.pop()),
        // Something new that uses it.
        |m| {
            let sql = "CREATE VIEW public.v AS SELECT id FROM public.orders";
            m.opaque
                .push(opaque(OpaqueKind::View, name("public", "v"), sql));
        },
    ];
    for (i, edit) in edits.into_iter().enumerate() {
        let mut current = base.clone();
        edit(&mut current);
        let conflicts = reconcile(&base, &design, &current).unwrap_err();
        assert!(!conflicts.is_empty(), "{i}");
    }

    // The design uses a table that somebody else is changing.
    let mut design = base.clone();
    let key = foreign_key(&["id"], name("public", "users"), &["id"]);
    design.tables[2].constraints.push(key);
    let mut current = base.clone();
    current.tables[0]
        .columns
        .push(column(Postgres, "age integer"));
    assert!(reconcile(&base, &design, &current).is_err());
}

#[test]
fn concurrent_indexes_wait_until_the_transaction_ends() {
    let base = shop(Postgres);
    let mut design = base.clone();
    for (index, unique) in [("a", false), ("b", true)] {
        design.tables[0].indexes.push(Index {
            id: ObjectId::generate(),
            name: index.to_string(),
            unique,
            parts: vec![IndexPart {
                key: IndexKey::Column("mail".to_string()),
                descending: false,
            }],
            predicate: None,
            method: None,
            native: None,
        });
    }
    let options = MigrationOptions {
        concurrent_indexes: true,
        ..Default::default()
    };
    let plan = plan_migration(&base, &design, options);
    let phases: Vec<_> = plan.steps.iter().map(|s| s.phase).collect();
    use StepPhase::*;
    assert_eq!(phases, [Transaction, AfterTransaction]);
    let sql = plan.to_sql();
    let commit = sql.find("COMMIT").unwrap();
    assert!(sql.find("CREATE INDEX CONCURRENTLY").unwrap() > commit);
}

#[test]
fn tables_are_dropped_after_the_ones_that_refer_to_them() {
    for engine in [Postgres, Sqlite] {
        let mut base = shop(engine);
        // `orders` refers to `users`, whatever their order in the model is.
        base.tables.reverse();
        let mut design = base.clone();
        design.tables.clear();
        let sql = plan(&base, &design).to_sql();
        let drop = |table: &str| {
            let mut lines = sql.lines();
            let found = lines.position(|l| l.contains("DROP TABLE") && l.contains(table));
            found.unwrap_or_else(|| panic!("{table} in {sql}"))
        };
        let releases = sql.find("DROP CONSTRAINT").is_some();
        assert!(releases || drop("orders") < drop("users"), "{sql}");
    }
}
