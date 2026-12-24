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

/// `users` in two schemas, and a view over it in `app`. The mail of the one in `changed` gets
/// another type. Returns why the view is dropped, if it is.
fn why_dropped(engine: EngineKind, changed: &str, view: &str, path: &[&str]) -> Option<String> {
    let users = |schema| table(engine, name(schema, "users"), &["id integer", "mail text"]);
    let mut base = model(engine, vec![users("app"), users("old")]);
    let view = opaque(OpaqueKind::View, name("app", "mails"), view);
    base.opaque.push(view);
    let mut design = base.clone();
    let mut tables = design.tables.iter_mut();
    let table = tables.find(|t| t.name.schema == changed).unwrap();
    table.columns[1] = Column {
        id: table.columns[1].id.clone(),
        ..column(engine, "mail varchar(80) NOT NULL")
    };
    let options = MigrationOptions {
        search_path: path.iter().map(|s| s.to_string()).collect(),
        ..MigrationOptions::default()
    };
    let plan = plan_migration(&base, &design, options);
    assert_eq!(plan.unsupported, Vec::<String>::new());
    assert!(!plan.steps.is_empty());
    let count = |word: &str| {
        let steps = plan.steps.iter();
        steps.filter(|s| s.sql.starts_with(word)).count()
    };
    assert_eq!(count("DROP VIEW"), count("CREATE VIEW"));
    let dropped = plan.steps.iter().find(|s| s.sql.starts_with("DROP VIEW"));
    dropped.map(|step| step.explanation.clone())
}

#[test]
fn only_the_views_of_the_table_that_changes_are_recreated() {
    for engine in [Postgres, Sqlite] {
        for view in [
            "CREATE VIEW app.mails AS SELECT mail FROM app.users",
            "CREATE VIEW app.mails AS SELECT u.mail AS \"old\" FROM \"app\" . \"users\" u",
        ] {
            let why = why_dropped(engine, "app", view, &[]).unwrap();
            assert!(why.contains("mientras cambia lo que usa"), "{why}");
            assert_eq!(why_dropped(engine, "old", view, &[]), None, "{view}");
        }
        // This is how PostgreSQL writes a join: the table gives its name to its columns.
        let view = "CREATE VIEW app.mails AS SELECT users.mail FROM (app.users \
                    JOIN app.orders ON ((orders.id = users.id)))";
        assert!(why_dropped(engine, "app", view, &[]).is_some());
        assert_eq!(why_dropped(engine, "old", view, &[]), None);
        // A column with the name of the table.
        let view = "CREATE VIEW app.mails AS SELECT o.users FROM app.orders o";
        assert_eq!(why_dropped(engine, "app", view, &[]), None);
    }
}

#[test]
fn a_name_without_schema_is_looked_for_in_the_search_path() {
    let view = "CREATE VIEW app.mails AS SELECT mail FROM users";
    for (path, used, other) in [
        (["app", "old"], "app", "old"),
        (["old", "app"], "old", "app"),
        (["missing", "old"], "old", "app"),
    ] {
        let why = why_dropped(Postgres, used, view, &path).unwrap();
        assert!(why.contains("mientras cambia lo que usa"), "{why}");
        assert_eq!(why_dropped(Postgres, other, view, &path), None);
    }
    // Without knowing it, either of them could be the one, and the plan says so.
    for changed in ["app", "old"] {
        let why = why_dropped(Postgres, changed, view, &[]).unwrap();
        assert!(
            why.contains(&format!("por si usa «{changed}.users»")),
            "{why}"
        );
    }
    // A SQLite view only sees its own database.
    assert!(why_dropped(Sqlite, "app", view, &[]).is_some());
    assert_eq!(why_dropped(Sqlite, "old", view, &[]), None);
}

/// Where each view is created, when the model has them in this order.
fn created(views: &[(&str, &str)], path: &[&str]) -> Vec<usize> {
    let base = model(Postgres, vec![]);
    let mut design = base.clone();
    for (schema, query) in views {
        let sql = format!("CREATE VIEW {schema}.v AS {query}");
        let view = opaque(OpaqueKind::View, name(schema, "v"), &sql);
        design.opaque.push(view);
    }
    let options = MigrationOptions {
        search_path: path.iter().map(|s| s.to_string()).collect(),
        ..MigrationOptions::default()
    };
    let plan = plan_migration(&base, &design, options);
    let place = |(schema, _): &(&str, &str)| {
        let start = format!("CREATE VIEW {schema}.v ");
        let position = plan.steps.iter().position(|s| s.sql.starts_with(&start));
        position.unwrap()
    };
    views.iter().map(place).collect()
}

#[test]
fn views_with_the_same_name_are_created_after_the_one_they_use() {
    for (first, second) in [("a", "b"), ("b", "a")] {
        let used = (first, "SELECT 1 AS n");
        let direct = format!("SELECT n FROM {first}.v");
        let joined = format!("SELECT v.n FROM ({first}.v JOIN {first}.t ON ((v.n = t.n)))");
        for query in [&direct, &joined] {
            let user = (second, query.as_str());
            for path in [&[][..], &["a", "b"], &["b", "a"]] {
                assert_eq!(created(&[used, user], path), [0, 1], "{query}");
                assert_eq!(created(&[user, used], path), [1, 0], "{query}");
            }
        }
        // Three in a row, so the names given to the columns could close a circle.
        let last = format!("SELECT v.n FROM ({second}.v JOIN {first}.t ON ((v.n = t.n)))");
        let views = [("c", last.as_str()), (second, joined.as_str()), used];
        assert_eq!(created(&views, &[]), [2, 1, 0]);
        // Without its schema, the first one of the path.
        let user = ("c", "SELECT n FROM v");
        let other = (second, "SELECT n FROM c.v");
        assert_eq!(created(&[other, user, used], &[first, second]), [2, 1, 0]);
        // And if the path is not known, after any that could be the one.
        let other = (second, "SELECT 2 AS n");
        assert_eq!(created(&[user, other, used], &[])[0], 2);
    }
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
