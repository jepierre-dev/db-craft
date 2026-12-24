//! Migrations against a real PostgreSQL server, ignored by default. Everything they create lives
//! in schemas of their own (`dbc_test_*`), which are dropped at the end:
//! `DBCRAFT_TEST_PG_URL=postgres://user:pass@host:5432/db cargo test -p dbcraft-postgres --test migration_live -- --ignored`
use std::time::{Duration, Instant};

use dbcraft_core::domain::schema::*;
use dbcraft_core::{
    ConnectionConfig, DatabaseDriver, DatabaseSession, DbError, DbValue, EngineKind,
    ExecutionOutcome, OpenRead, QueryOptions, TxState,
};
use dbcraft_postgres::PostgresDriver;
use dbcraft_schema::{apply_migration, rename_column, rename_table, Migration, MigrationResult};
use turn::Turn;

mod turn;

type Session = Box<dyn DatabaseSession>;

fn config() -> ConnectionConfig {
    let url = std::env::var("DBCRAFT_TEST_PG_URL").expect("DBCRAFT_TEST_PG_URL is not set");
    let mut config = ConnectionConfig::postgres("live", "", 0, "", "", None);
    config.url = Some(url);
    config.move_url_password_to_secret();
    config
}

async fn open(config: &ConnectionConfig) -> Session {
    PostgresDriver::new().open_session(config).await.unwrap()
}

async fn run(session: &mut Session, sql: &str) {
    let result = session.execute(sql, QueryOptions::default()).await;
    result.unwrap_or_else(|e| panic!("{e}\n{sql}"));
}

async fn text(session: &mut Session, sql: &str) -> String {
    match session.execute(sql, QueryOptions::default()).await {
        Ok(ExecutionOutcome::Rows(result)) => match result.rows.value(0, 0) {
            Some(DbValue::Text(text)) => text,
            other => format!("{other:?}"),
        },
        other => panic!("{other:?}\n{sql}"),
    }
}

/// Runs the statements in a new schema, whose name replaces every `@`.
async fn create(schema: &str, statements: &[&str]) -> Session {
    let mut session = open(&config()).await;
    for sql in statements {
        run(&mut session, &sql.replace('@', schema)).await;
    }
    session
}

/// Structure, with the identity of each object, and rows.
async fn snapshot(session: &mut Session, schema: &str) -> String {
    let model = session.read_schema().await.unwrap();
    let mut found = format!("{model:#?}\n");
    for table in model.tables.iter().filter(|t| t.name.schema == schema) {
        let sql = format!(
            "SELECT coalesce(string_agg(t::text, ' | ' ORDER BY t::text), '') FROM {schema}.\"{}\" t",
            table.name.name
        );
        let rows = text(session, &sql).await;
        found.push_str(&format!("{}: {rows}\n", table.name));
    }
    found
}

fn table<'a>(model: &'a mut SchemaModel, schema: &str, name: &str) -> &'a mut Table {
    let mut tables = model.tables.iter_mut();
    let found = tables.find(|t| t.name.schema == schema && t.name.name == name);
    found.unwrap_or_else(|| panic!("no {name}"))
}

fn column<'a>(table: &'a mut Table, name: &str) -> &'a mut Column {
    table.columns.iter_mut().find(|c| c.name == name).unwrap()
}

fn new_column(name: &str, native: &str) -> Column {
    Column {
        id: ObjectId::generate(),
        name: name.to_string(),
        column_type: ColumnType {
            logical: LogicalType::from_native(EngineKind::Postgres, native),
            native: native.to_string(),
        },
        nullable: true,
        default: None,
        identity: None,
        generated: None,
        collation: None,
        extra: None,
        comment: None,
    }
}

fn set_type(column: &mut Column, native: &str) {
    column.column_type = new_column("x", native).column_type;
}

fn constraint(name: &str, kind: ConstraintKind) -> Constraint {
    Constraint {
        id: ObjectId::generate(),
        name: Some(name.to_string()),
        kind,
        native: None,
    }
}

fn unique(name: &str, column: &str) -> Constraint {
    let columns = vec![column.to_string()];
    constraint(name, ConstraintKind::Unique { columns })
}

fn foreign_key(name: &str, column: &str, schema: &str, target: &str) -> Constraint {
    constraint(
        name,
        ConstraintKind::ForeignKey(ForeignKey {
            columns: vec![column.to_string()],
            referenced_table: QualifiedName::new(schema, target),
            referenced_columns: vec!["id".to_string()],
            on_delete: ReferentialAction::Cascade,
            on_update: ReferentialAction::NoAction,
        }),
    )
}

fn index(name: &str, column: &str, unique: bool) -> Index {
    Index {
        id: ObjectId::generate(),
        name: name.to_string(),
        unique,
        parts: vec![IndexPart {
            key: IndexKey::Column(column.to_string()),
            descending: false,
        }],
        predicate: None,
        method: None,
        native: None,
    }
}

fn confirm_all(plan: &MigrationPlan) -> Vec<ObjectId> {
    plan.destructive.iter().map(|d| d.object.clone()).collect()
}

async fn prepare(
    session: &mut Session,
    options: MigrationOptions,
    change: impl FnOnce(&mut SchemaModel),
) -> Migration {
    let base = session.read_schema().await.unwrap();
    let mut design = base.clone();
    change(&mut design);
    Migration::new(base, design, options)
}

async fn apply(
    session: &mut Session,
    migration: &Migration,
) -> Result<MigrationResult, MigrationError> {
    let confirmed = confirm_all(&migration.plan);
    apply_migration(session.as_mut(), migration, &confirmed).await
}

async fn migrate(
    session: &mut Session,
    change: impl FnOnce(&mut SchemaModel),
) -> Result<MigrationResult, MigrationError> {
    let migration = prepare(session, MigrationOptions::default(), change).await;
    apply(session, &migration).await
}

const SHOP: &[&str] = &[
    "CREATE SCHEMA @",
    "CREATE TYPE @.state AS ENUM ('new', 'paid', 'lost', 'sent')",
    "CREATE FUNCTION @.tax(n numeric) RETURNS numeric LANGUAGE sql AS 'SELECT n * 0.21'",
    "CREATE TABLE @.customers (
        id integer PRIMARY KEY,
        mail text NOT NULL,
        age text DEFAULT '0',
        note text,
        CONSTRAINT has_hash CHECK (mail LIKE '%#%')
    )",
    "CREATE TABLE @.orders (
        id bigint GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,
        customer integer REFERENCES @.customers (id),
        status @.state DEFAULT 'new' NOT NULL,
        history @.state[],
        total numeric(10,2) DEFAULT 0
    )",
    "CREATE TABLE @.obsolete (id integer PRIMARY KEY, customer integer REFERENCES @.customers)",
    "CREATE INDEX customers_mail ON @.customers (mail)",
    "CREATE VIEW @.adults AS SELECT id, mail FROM @.customers WHERE age::int >= 18",
    "CREATE MATERIALIZED VIEW @.totals AS SELECT a.mail, sum(o.total) AS total
        FROM @.orders o JOIN @.adults a ON a.id = o.customer GROUP BY a.mail",
    "CREATE UNIQUE INDEX totals_mail ON @.totals (mail)",
    "COMMENT ON VIEW @.adults IS 'De 18 en adelante'",
    "CREATE FUNCTION @.touch() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN new; END'",
    "CREATE TRIGGER touch BEFORE UPDATE ON @.orders FOR EACH ROW EXECUTE FUNCTION @.touch()",
    "ALTER TABLE @.customers ENABLE ROW LEVEL SECURITY",
    "INSERT INTO @.customers VALUES (1, 'ana#x', '30', 'n'), (2, 'leo#x', '12', NULL)",
    "INSERT INTO @.orders (customer, status, history, total) VALUES
        (1, 'paid', '{new,paid}', 10.50), (1, 'sent', NULL, 3), (2, 'new', '{}', 1)",
    "REFRESH MATERIALIZED VIEW @.totals",
];

/// Something of everything, in names that each test can choose.
fn redesign(model: &mut SchemaModel, schema: &str) {
    let states = model.enums.iter_mut().find(|e| e.name.schema == schema);
    // Losing one value and reordering the rest forces a new type.
    states.unwrap().values = ["new", "sent", "paid", "back"].map(String::from).to_vec();
    let customers = table(model, schema, "customers");
    set_type(column(customers, "age"), "integer");
    column(customers, "age").default = Some("0".to_string());
    customers.constraints.push(unique("one_mail", "mail"));
    customers.comment = Some("Quién compra".to_string());
    customers.columns.retain(|c| c.name != "note");
    let mut joined = new_column("joined", "timestamptz");
    joined.nullable = false;
    joined.default = Some("now()".to_string());
    customers.columns.push(joined);

    let orders = table(model, schema, "orders");
    let id = orders.id.clone();
    let total = column(orders, "total");
    set_type(total, "numeric(12,2)");
    total.nullable = false;
    let mut tax = new_column("tax", "numeric");
    tax.generated = Some(GeneratedColumn {
        expression: "total * 0.21".to_string(),
        stored: true,
    });
    orders.columns.push(tax);
    orders
        .indexes
        .push(index("orders_customer", "customer", false));
    let history = column(orders, "history").id.clone();
    assert!(rename_column(model, &id, &history, "past"));

    model
        .tables
        .retain(|t| t.name != QualifiedName::new(schema, "obsolete"));
    model.tables.push(Table {
        id: ObjectId::generate(),
        name: QualifiedName::new(schema, "lines"),
        columns: vec![
            new_column("id", "bigint"),
            new_column("customer", "integer"),
        ],
        constraints: vec![
            constraint(
                "lines_pkey",
                ConstraintKind::PrimaryKey {
                    columns: vec!["id".to_string()],
                },
            ),
            foreign_key("lines_customer", "customer", schema, "customers"),
        ],
        indexes: vec![index("lines_by_customer", "customer", false)],
        options: Vec::new(),
        comment: Some("Líneas".to_string()),
    });
    let is_function = |o: &&mut OpaqueObject| {
        o.name.schema == schema && o.kind == OpaqueKind::Function && o.name.name.contains("tax")
    };
    let function = model.opaque.iter_mut().find(is_function).unwrap();
    let definition = function.definition.as_mut().unwrap();
    *definition = definition.replace("0.21", "0.10");
}

#[tokio::test]
#[ignore = "needs DBCRAFT_TEST_PG_URL"]
async fn a_failure_in_any_step_leaves_everything_as_it_was() {
    let _turn = Turn::take();
    let schema = "dbc_test_mig_steps";
    let mut session = create(schema, SHOP).await;
    let options = MigrationOptions::default();
    let migration = prepare(&mut session, options, |m| redesign(m, schema)).await;
    let plan = &migration.plan;
    assert_eq!(plan.unsupported, Vec::<String>::new());
    let sql = plan.to_sql();
    assert!(plan.steps.len() > 30, "{sql}");
    let all_inside = plan.steps.iter().all(|s| s.phase == StepPhase::Transaction);
    assert!(all_inside, "{sql}");
    let before = snapshot(&mut session, schema).await;

    for failing in 0..plan.steps.len() {
        let mut broken = plan.clone();
        broken.steps[failing].sql = "SELECT * FROM dbcraft_missing".to_string();
        let request = MigrationRequest {
            confirmed: confirm_all(&broken),
            plan: broken,
            expected: migration.base.clone(),
        };
        let error = session.apply_migration(&request).await.unwrap_err();
        let MigrationError::Failed { step, state, .. } = &error else {
            panic!("{error}");
        };
        assert_eq!(*step, Some(failing), "{error}");
        assert!(state.contains("siguen como estaban"));
        assert_eq!(session.tx_state(), TxState::Idle);
        assert_eq!(
            snapshot(&mut session, schema).await,
            before,
            "step {failing}"
        );
    }

    let result = apply(&mut session, &migration)
        .await
        .unwrap_or_else(|e| panic!("{e}\n{sql}"));
    let differences = &result.differences;
    assert_eq!(differences.structural, Vec::<String>::new(), "{sql}");
    assert_eq!(differences.rewritten, Vec::<String>::new(), "{sql}");
    let orders = format!(
        "SELECT string_agg(concat_ws(',', id, customer, status, past, total, tax), ' ' ORDER BY id) \
         FROM {schema}.orders"
    );
    assert_eq!(
        text(&mut session, &orders).await,
        "1,1,paid,{new,paid},10.50,2.2050 2,1,sent,3.00,0.6300 3,2,new,{},1.00,0.2100"
    );
    let totals = format!("SELECT mail || total FROM {schema}.totals");
    assert_eq!(text(&mut session, &totals).await, "ana#x13.50");
}

#[tokio::test]
#[ignore = "needs DBCRAFT_TEST_PG_URL"]
async fn renames_swaps_and_moves_keep_the_rows() {
    let _turn = Turn::take();
    let schema = "dbc_test_mig_names";
    let mut session = create(
        schema,
        &[
            "CREATE SCHEMA @",
            "CREATE TABLE @.a (id integer PRIMARY KEY, x text, y text)",
            "CREATE TABLE @.b (id integer PRIMARY KEY, a integer REFERENCES @.a)",
            "CREATE VIEW @.v AS SELECT x FROM @.a",
            "INSERT INTO @.a VALUES (1, 'x', 'y')",
            "INSERT INTO @.b VALUES (7, 1)",
        ],
    )
    .await;
    let result = migrate(&mut session, |m| {
        let (a, b) = (
            table(m, schema, "a").id.clone(),
            table(m, schema, "b").id.clone(),
        );
        let x = column(table(m, schema, "a"), "x").id.clone();
        let y = column(table(m, schema, "a"), "y").id.clone();
        rename_column(m, &a, &x, "tmp");
        rename_column(m, &a, &y, "x");
        rename_column(m, &a, &x, "y");
        rename_table(m, &a, "tmp");
        rename_table(m, &b, "a");
        rename_table(m, &a, "b");
    })
    .await
    .unwrap();
    assert_eq!(result.differences.structural, Vec::<String>::new());
    let moved = text(&mut session, &format!("SELECT x || y FROM {schema}.b")).await;
    assert_eq!(moved, "yx");
    // The engine updates the view on its own, and its text is reported as different.
    assert_eq!(
        text(&mut session, &format!("SELECT x FROM {schema}.v")).await,
        "x"
    );
    assert_eq!(result.differences.rewritten.len(), 1, "{result:#?}");
}

/// Views with the same name in two schemas, one of them over the other: both are recreated.
#[tokio::test]
#[ignore = "needs DBCRAFT_TEST_PG_URL"]
async fn views_with_the_same_name_in_two_schemas_are_recreated_in_order() {
    let _turn = Turn::take();
    for (used, user) in [("a", "b"), ("b", "a")] {
        let used = format!("dbc_test_mig_same_{used}");
        let user = format!("dbc_test_mig_same_{user}");
        let mut session = create(
            &used,
            &[
                "CREATE SCHEMA @",
                "CREATE TABLE @.t (id integer PRIMARY KEY, n integer)",
                "CREATE VIEW @.v AS SELECT id, n FROM @.t",
                "INSERT INTO @.t VALUES (1, 7)",
            ],
        )
        .await;
        let view = format!("SELECT v.n FROM {used}.v JOIN {used}.t ON t.id = v.id");
        run(&mut session, &format!("CREATE SCHEMA {user}")).await;
        run(&mut session, &format!("CREATE VIEW {user}.v AS {view}")).await;

        let result = migrate(&mut session, |m| {
            set_type(column(table(m, &used, "t"), "n"), "numeric(10,2)")
        })
        .await;
        let result = result.unwrap_or_else(|e| panic!("{user} over {used}: {e}"));
        assert_eq!(result.differences.structural, Vec::<String>::new());
        assert_eq!(result.differences.rewritten, Vec::<String>::new());
        let found = text(&mut session, &format!("SELECT n::text FROM {user}.v")).await;
        assert_eq!(found, "7.00");
        for schema in [&user, &used] {
            run(&mut session, &format!("DROP SCHEMA {schema} CASCADE")).await;
        }
    }
}

#[tokio::test]
#[ignore = "needs DBCRAFT_TEST_PG_URL"]
async fn rows_that_prevent_the_change_are_counted() {
    let _turn = Turn::take();
    let schema = "dbc_test_mig_data";
    let mut session = create(
        schema,
        &[
            "CREATE SCHEMA @",
            "CREATE TYPE @.e AS ENUM ('a', 'b')",
            "CREATE TABLE @.p (id integer PRIMARY KEY)",
            "CREATE TABLE @.t (id integer PRIMARY KEY, a text, b text, c integer, d numeric, e @.e)",
            "INSERT INTO @.p VALUES (1)",
            "INSERT INTO @.t VALUES (1, NULL, 'x', 1, 1.5, 'a'), (2, '12', 'x', 2, 5e9, 'b'),
                (3, 'zz', 'y', 3, 7e9, 'b'), (4, ' 8 ', NULL, NULL, NULL, 'b')",
        ],
    )
    .await;
    let before = snapshot(&mut session, schema).await;
    type Edit = fn(&mut SchemaModel, &str);
    let edits: [(Edit, i64); 7] = [
        (|m, s| column(table(m, s, "t"), "a").nullable = false, 1),
        (
            |m, s| table(m, s, "t").constraints.push(unique("u", "b")),
            2,
        ),
        (
            |m, s| table(m, s, "t").indexes.push(index("i", "b", true)),
            2,
        ),
        (
            |m, s| {
                let key = foreign_key("f", "c", s, "p");
                table(m, s, "t").constraints.push(key);
            },
            2,
        ),
        (|m, s| set_type(column(table(m, s, "t"), "a"), "integer"), 1),
        // 1.5 is rounded, and that is a loss to confirm. The others do not fit.
        (|m, s| set_type(column(table(m, s, "t"), "d"), "integer"), 2),
        (
            |m, s| {
                let mut enums = m.enums.iter_mut();
                let found = enums.find(|e| e.name.schema == s).unwrap();
                found.values.pop();
            },
            3,
        ),
    ];
    for (i, (edit, rows)) in edits.into_iter().enumerate() {
        let result = migrate(&mut session, |m| edit(m, schema)).await;
        let Err(MigrationError::Data(problems)) = &result else {
            panic!("{i}: {result:?}");
        };
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].rows, rows, "{i}: {problems:?}");
        assert!(problems[0].message.ends_with(&format!(": {rows}")));
    }
    assert_eq!(snapshot(&mut session, schema).await, before);
}

#[tokio::test]
#[ignore = "needs DBCRAFT_TEST_PG_URL"]
async fn a_busy_table_makes_it_give_up_on_time() {
    let _turn = Turn::take();
    let schema = "dbc_test_mig_lock";
    let mut session = create(schema, SHOP).await;
    let options = MigrationOptions {
        lock_timeout_ms: 300,
        ..Default::default()
    };
    let migration = prepare(&mut session, options, |m| redesign(m, schema)).await;
    let before = snapshot(&mut session, schema).await;
    let mut other = open(&config()).await;
    run(&mut other, "BEGIN").await;
    run(&mut other, &format!("UPDATE {schema}.orders SET total = 0")).await;
    let start = Instant::now();
    let error = apply(&mut session, &migration).await.unwrap_err();
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "{:?}",
        start.elapsed()
    );
    assert!(error.to_string().contains("300 ms"), "{error}");
    assert!(error.is_in_use());
    run(&mut other, "ROLLBACK").await;
    assert_eq!(snapshot(&mut session, schema).await, before);
    // The limit was only for that transaction.
    assert_eq!(text(&mut session, "SHOW lock_timeout").await, "0");

    // Cancelling while it waits is another way out.
    let options = MigrationOptions {
        lock_timeout_ms: 60_000,
        ..Default::default()
    };
    let migration = prepare(&mut session, options, |m| redesign(m, schema)).await;
    run(&mut other, "BEGIN").await;
    run(&mut other, &format!("UPDATE {schema}.orders SET total = 0")).await;
    let cancel = session.cancel_handle();
    let stop = async {
        loop {
            tokio::time::sleep(Duration::from_millis(500)).await;
            cancel.cancel().await.unwrap();
        }
    };
    let result = tokio::select! {
        result = apply(&mut session, &migration) => result,
        () = stop => unreachable!(),
    };
    let error = result.unwrap_err();
    run(&mut other, "ROLLBACK").await;
    assert!(error.to_string().contains("siguen como estaban"), "{error}");
    assert_eq!(snapshot(&mut session, schema).await, before);
}

#[tokio::test]
#[ignore = "needs DBCRAFT_TEST_PG_URL"]
async fn steps_outside_the_transaction_say_what_remains_done() {
    let _turn = Turn::take();
    let schema = "dbc_test_mig_phases";
    let mut session = create(schema, SHOP).await;
    let options = MigrationOptions {
        concurrent_indexes: true,
        ..Default::default()
    };
    let change = |m: &mut SchemaModel| {
        let states = m.enums.iter_mut().find(|e| e.name.schema == schema);
        states.unwrap().values.insert(1, "draft".to_string());
        let orders = table(m, schema, "orders");
        column(orders, "status").default = Some(format!("'draft'::{schema}.state"));
        orders.indexes.push(index("by_total", "total", false));
        orders.indexes.push(index("by_customer", "customer", false));
    };
    let migration = prepare(&mut session, options, change).await;
    let phases: Vec<_> = migration.plan.steps.iter().map(|s| s.phase).collect();
    use StepPhase::*;
    assert_eq!(phases[0], BeforeTransaction, "{}", migration.plan.to_sql());
    assert_eq!(phases[1], Transaction);
    assert_eq!(
        phases[phases.len() - 2..],
        [AfterTransaction, AfterTransaction]
    );

    let last = phases.len() - 1;
    let transaction = 1;
    for (failing, done) in [
        (0, vec![]),
        (transaction, vec!["Añadir «draft»"]),
        (last, vec!["valor por defecto", "by_total"]),
    ] {
        // Each attempt starts from whatever the previous one left.
        let migration = prepare(&mut session, migration.plan.options.clone(), |m| {
            let states = m
                .enums
                .iter_mut()
                .find(|e| e.name.schema == schema)
                .unwrap();
            let is_first = !states.values.contains(&"draft".to_string());
            if is_first {
                change(m);
            } else {
                let orders = table(m, schema, "orders");
                column(orders, "status").default = Some(format!("'draft'::{schema}.state"));
                orders.indexes.push(index("by_total", "total", false));
                orders.indexes.push(index("by_customer", "customer", false));
            }
        })
        .await;
        let mut plan = migration.plan.clone();
        // Once the value exists, there is one step less.
        let failing = failing - (phases.len() - plan.steps.len());
        plan.steps[failing].sql = "SELECT 1/0".to_string();
        let request = MigrationRequest {
            plan,
            expected: migration.base.clone(),
            confirmed: Vec::new(),
        };
        let error = session.apply_migration(&request).await.unwrap_err();
        let MigrationError::Failed { step, state, .. } = &error else {
            panic!("{error}");
        };
        assert_eq!(*step, Some(failing));
        if done.is_empty() {
            assert!(state.contains("siguen como estaban"), "{state}");
        }
        for text in done {
            assert!(state.contains(text), "{state}");
        }
        assert_eq!(state.contains("DROP INDEX"), failing > 1, "{state}");
    }
    let indexes = format!("SELECT string_agg(indexname, ',') FROM pg_indexes WHERE schemaname = '{schema}' AND indexname LIKE 'by%'");
    assert_eq!(text(&mut session, &indexes).await, "by_total");

    // Finishing what was left, now for real.
    let result = migrate(&mut session, |m| {
        let orders = table(m, schema, "orders");
        orders.indexes.push(index("by_customer", "customer", false));
    });
    assert_eq!(result.await.unwrap().differences, Default::default());
}

#[tokio::test]
#[ignore = "needs DBCRAFT_TEST_PG_URL"]
async fn changes_made_by_others_only_matter_if_they_touch_the_plan() {
    let _turn = Turn::take();
    let schema = "dbc_test_mig_drift";
    let mut session = create(schema, SHOP).await;
    let change = |m: &mut SchemaModel| {
        column(table(m, schema, "customers"), "note").default = Some("'-'".to_string());
    };
    let migration = prepare(&mut session, MigrationOptions::default(), change).await;
    let mut other = open(&config()).await;
    run(
        &mut other,
        &format!("CREATE TABLE {schema}.unrelated (id integer)"),
    )
    .await;
    run(
        &mut other,
        &format!("ALTER TABLE {schema}.orders ADD COLUMN more text"),
    )
    .await;
    let result = apply(&mut session, &migration).await.unwrap();
    assert_eq!(result.differences, Default::default());

    let change = |m: &mut SchemaModel| {
        column(table(m, schema, "customers"), "note").default = Some("'+'".to_string());
    };
    let migration = prepare(&mut session, MigrationOptions::default(), change).await;
    run(
        &mut other,
        &format!("ALTER TABLE {schema}.customers ADD COLUMN more text"),
    )
    .await;
    let before = snapshot(&mut session, schema).await;
    let error = apply(&mut session, &migration).await.unwrap_err();
    assert!(
        matches!(&error, MigrationError::Conflict(c) if c[0].contains("more")),
        "{error}"
    );
    let request = MigrationRequest {
        plan: migration.plan.clone(),
        expected: migration.base.clone(),
        confirmed: Vec::new(),
    };
    let error = session.apply_migration(&request).await.unwrap_err();
    let MigrationError::Conflict(changes) = &error else {
        panic!("{error}");
    };
    assert_eq!(changes, &[format!("«{schema}.customers» es distinto")]);
    run(
        &mut other,
        &format!("DROP TABLE {schema}.customers CASCADE"),
    )
    .await;
    let error = session.apply_migration(&request).await.unwrap_err();
    assert!(matches!(error, MigrationError::Conflict(_)), "{error}");
    assert_ne!(snapshot(&mut session, schema).await, before);
}

#[tokio::test]
#[ignore = "needs DBCRAFT_TEST_PG_URL"]
async fn the_engine_itself_refuses_what_is_not_allowed() {
    let _turn = Turn::take();
    let schema = "dbc_test_mig_policy";
    let mut session = create(schema, SHOP).await;
    let options = MigrationOptions::default();
    let migration = prepare(&mut session, options, |m| redesign(m, schema)).await;
    let before = snapshot(&mut session, schema).await;
    let all = confirm_all(&migration.plan);
    assert_eq!(all.len(), 3, "{:?}", migration.plan.destructive);

    let mut production = config();
    production.color_tag = Some("production".to_string());
    let mut read_only = config();
    read_only.read_only = true;
    for (config, reason) in [(production, "producción"), (read_only, "solo lectura")] {
        let mut session = open(&config).await;
        let error = apply(&mut session, &migration).await.unwrap_err();
        assert!(
            matches!(&error, MigrationError::Rejected(r) if r.contains(reason)),
            "{error}"
        );
    }
    let partial = apply_migration(session.as_mut(), &migration, &all[1..]).await;
    assert!(partial.unwrap_err().to_string().contains("falta confirmar"));

    let request = MigrationRequest {
        plan: migration.plan.clone(),
        expected: migration.base.clone(),
        confirmed: all,
    };
    run(&mut session, "BEGIN").await;
    let error = session.apply_migration(&request).await.unwrap_err();
    assert!(error.to_string().contains("transacción abierta"), "{error}");
    assert_eq!(session.tx_state(), TxState::InTransaction);
    run(&mut session, "ROLLBACK").await;

    // A view with permissions of its own would lose them when recreated.
    run(
        &mut session,
        &format!("GRANT SELECT ON {schema}.adults TO PUBLIC"),
    )
    .await;
    let error = apply(&mut session, &migration).await.unwrap_err();
    assert!(error.to_string().contains("permisos"), "{error}");
    run(
        &mut session,
        &format!("REVOKE SELECT ON {schema}.adults FROM PUBLIC"),
    )
    .await;
    assert_eq!(snapshot(&mut session, schema).await, before);
}

#[tokio::test]
#[ignore = "needs DBCRAFT_TEST_PG_URL"]
async fn identity_generated_and_opaque_objects_can_change() {
    let _turn = Turn::take();
    let schema = "dbc_test_mig_more";
    let mut session = create(
        schema,
        &[
            "CREATE SCHEMA @",
            "CREATE TABLE @.t (id integer PRIMARY KEY, a integer, up text GENERATED ALWAYS AS (a::text) STORED, plain text)",
            "CREATE FUNCTION @.f() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN new; END'",
            "CREATE TRIGGER tr BEFORE INSERT ON @.t FOR EACH ROW EXECUTE FUNCTION @.f()",
            "ALTER TABLE @.t ENABLE ROW LEVEL SECURITY",
            "CREATE POLICY pol ON @.t USING (a > 0)",
            "CREATE SEQUENCE @.s",
            "CREATE DOMAIN @.d AS text",
            "CREATE VIEW @.v AS SELECT a FROM @.t",
            "COMMENT ON VIEW @.v IS 'x'",
            "INSERT INTO @.t VALUES (41, 5, DEFAULT, 'p')",
        ],
    )
    .await;
    let result = migrate(&mut session, |m| {
        let t = table(m, schema, "t");
        column(t, "id").identity = Some(Identity {
            kind: IdentityKind::Always,
            options: None,
        });
        column(t, "up").generated = None;
        column(t, "plain").generated = Some(GeneratedColumn {
            expression: "a * 2".to_string(),
            stored: true,
        });
        set_type(column(t, "plain"), "integer");
        t.options.push(TableOption::Unlogged);
        m.opaque.retain(|o| {
            let sql = o.definition.as_deref().unwrap_or_default();
            o.name.name == schema || !(o.name.schema == schema || sql.contains(schema))
        });
    })
    .await
    .unwrap();
    assert_eq!(result.differences, Default::default());
    run(
        &mut session,
        &format!("INSERT INTO {schema}.t (a, up) VALUES (1, 'free')"),
    )
    .await;
    let rows = format!(
        "SELECT string_agg(concat_ws(',', id, a, up, plain), ' ' ORDER BY id) FROM {schema}.t"
    );
    assert_eq!(text(&mut session, &rows).await, "41,5,5,10 42,1,free,2");
}

async fn read_first_page(session: &mut Session, sql: &str) -> OpenRead {
    let options = QueryOptions {
        max_rows: 10,
        keep_open: Some(Duration::from_secs(60)),
        ..QueryOptions::default()
    };
    match session.execute(sql, options).await {
        Ok(ExecutionOutcome::Rows(result)) => result.more.unwrap(),
        other => panic!("{other:?}\n{sql}"),
    }
}

#[tokio::test]
#[ignore = "needs DBCRAFT_TEST_PG_URL"]
async fn an_open_read_ends_first_and_is_never_taken_for_a_transaction() {
    let _turn = Turn::take();
    let schema = "dbc_test_mig_read";
    let statements = [
        "CREATE SCHEMA @",
        "CREATE TABLE @.items AS SELECT g AS id FROM generate_series(1, 30) g",
    ];
    let mut session = create(schema, &statements).await;
    let mut other = open(&config()).await;
    let pid = text(&mut session, "SELECT pg_backend_pid()::text").await;
    let state = format!("SELECT state FROM pg_stat_activity WHERE pid = {pid}");
    let rows = format!("SELECT id FROM {schema}.items ORDER BY id");
    let count = format!("SELECT count(*)::text FROM {schema}.items");

    // The read holds a transaction of its own in the server, which the user never opened.
    let read = read_first_page(&mut session, &rows).await;
    assert_eq!(text(&mut other, &state).await, "idle in transaction");
    session.read_schema().await.unwrap();
    assert_eq!(text(&mut other, &state).await, "idle");
    let ended = session.fetch_more(read.id, 10).await;
    assert!(matches!(ended, Err(DbError::ReadEnded(_))));

    read_first_page(&mut session, &rows).await;
    assert!(session.schema_version().await.unwrap().is_some());
    assert_eq!(text(&mut other, &state).await, "idle");

    let options = MigrationOptions::default();
    let add = |name: &'static str| {
        move |model: &mut SchemaModel| {
            let columns = &mut table(model, schema, "items").columns;
            columns.push(new_column(name, "text"));
        }
    };
    let migration = prepare(&mut session, options.clone(), add("a")).await;
    let request = MigrationRequest {
        plan: migration.plan.clone(),
        expected: migration.base.clone(),
        confirmed: Vec::new(),
    };
    // Straight to the driver, so that nothing else ends the read before.
    read_first_page(&mut session, &rows).await;
    session.apply_migration(&request).await.unwrap();
    assert_eq!(text(&mut other, &state).await, "idle");
    assert_eq!(session.tx_state(), TxState::Idle);

    // Inside a transaction of the user, its work is neither saved nor lost.
    run(&mut session, "BEGIN").await;
    let insert = format!("INSERT INTO {schema}.items VALUES (31)");
    run(&mut session, &insert).await;
    read_first_page(&mut session, &rows).await;
    let base = session.read_schema().await.unwrap();
    assert_eq!(session.tx_state(), TxState::InTransaction);
    let read = read_first_page(&mut session, &rows).await;
    let request = MigrationRequest {
        plan: Migration::new(base.clone(), base.clone(), options).plan,
        expected: base,
        confirmed: Vec::new(),
    };
    let refused = session.apply_migration(&request).await.unwrap_err();
    assert!(refused.to_string().contains("transacción abierta"));
    assert!(session.fetch_more(read.id, 10).await.is_ok());
    assert_eq!(text(&mut session, &count).await, "31");
    assert_eq!(text(&mut other, &count).await, "30");
    run(&mut session, "ROLLBACK").await;
    assert_eq!(text(&mut session, &count).await, "30");

    read_first_page(&mut session, &rows).await;
    migrate(&mut session, add("b")).await.unwrap();
}

/// Stands between the driver and the server, until it drops everything at once.
struct Relay {
    port: u16,
    copies: std::sync::Arc<std::sync::Mutex<Vec<tokio::task::JoinHandle<()>>>>,
}

impl Relay {
    async fn to(address: String) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let copies = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let kept = std::sync::Arc::clone(&copies);
        tokio::spawn(async move {
            while let Ok((mut near, _)) = listener.accept().await {
                let mut far = tokio::net::TcpStream::connect(&address).await.unwrap();
                kept.lock().unwrap().push(tokio::spawn(async move {
                    let _ = tokio::io::copy_bidirectional(&mut near, &mut far).await;
                }));
            }
        });
        Self { port, copies }
    }

    fn cut(&self) {
        self.copies
            .lock()
            .unwrap()
            .drain(..)
            .for_each(|c| c.abort());
    }
}

/// Goes through a relay whose address takes the place of the one of the server.
async fn through_a_relay() -> (Relay, ConnectionConfig) {
    let mut config = config();
    let url = config.url.take().unwrap();
    let address = url.split('@').nth(1).unwrap().split('/').next().unwrap();
    let relay = Relay::to(address.to_string()).await;
    config.url = Some(url.replacen(address, &format!("127.0.0.1:{}", relay.port), 1));
    (relay, config)
}

#[tokio::test]
#[ignore = "needs DBCRAFT_TEST_PG_URL, as a superuser"]
async fn without_an_answer_about_what_cannot_be_undone_nobody_says_how_it_ended() {
    let _turn = Turn::take();
    let schema = "dbc_test_mig_cut";
    let mut session = create(schema, SHOP).await;
    let slow = [
        "CREATE FUNCTION @.slow() RETURNS event_trigger LANGUAGE plpgsql AS \
         'BEGIN PERFORM pg_sleep(1.5); END'",
        "CREATE EVENT TRIGGER @_slow ON ddl_command_end WHEN TAG IN ('ALTER TYPE') \
         EXECUTE FUNCTION @.slow()",
    ];
    for sql in slow {
        run(&mut session, &sql.replace('@', schema)).await;
    }
    let (relay, far) = through_a_relay().await;
    let mut cut = open(&far).await;
    let migration = prepare(&mut cut, MigrationOptions::default(), |m| {
        let states = m.enums.iter_mut().find(|e| e.name.schema == schema);
        states.unwrap().values.push("back".to_string());
        // Using it is what takes the new value out of the transaction.
        let orders = table(m, schema, "orders");
        column(orders, "status").default = Some(format!("'back'::{schema}.state"));
    })
    .await;
    assert_eq!(migration.plan.steps[0].phase, StepPhase::BeforeTransaction);

    // From version 12 on, the step has a transaction of its own that is not confirmed yet.
    let version = "SELECT (current_setting('server_version_num')::int >= 120000)::text";
    let in_transaction = text(&mut session, version).await == "true";
    let sleeping = "SELECT count(*)::text FROM pg_stat_activity \
                    WHERE wait_event = 'PgSleep' AND datname = current_database()";
    let applying = tokio::spawn(async move { apply(&mut cut, &migration).await });
    while text(&mut session, sleeping).await == "0" {
        assert!(!applying.is_finished(), "{:?}", applying.await);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    relay.cut();
    let error = applying.await.unwrap().unwrap_err();
    assert_eq!(error.is_uncertain(), !in_transaction, "{error}");
    let told = error.to_string();
    let expected = match in_transaction {
        true => "No se cambió nada",
        false => "puede estar aplicado o no",
    };
    assert!(told.contains(expected), "{told}");

    // The server does not notice until it finishes the statement.
    // It is not sleeping anymore a bit before it has finished.
    let working = format!(
        "SELECT count(*)::text FROM pg_stat_activity WHERE pid <> pg_backend_pid() \
         AND state = 'active' AND query LIKE 'ALTER TYPE%{schema}%'"
    );
    while text(&mut session, &working).await != "0" {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let model = session.read_schema().await.unwrap();
    let mut states = model.enums.iter().filter(|e| e.name.schema == schema);
    let is_there = states.next().unwrap().values.contains(&"back".to_string());
    assert_eq!(is_there, !in_transaction);
}
