//! Every test works on its own temporary file.
use std::path::{Path, PathBuf};

use dbcraft_core::domain::schema::*;
use dbcraft_core::{
    ConnectionConfig, DatabaseDriver, DatabaseSession, DbValue, EngineKind, ExecutionOutcome,
    QueryOptions, TxState,
};
use dbcraft_schema::{
    apply_migration, plan_migration, rename_column, rename_table, Migration, MigrationResult,
};
use dbcraft_sqlite::SqliteDriver;

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        let id = ObjectId::generate();
        let name = format!("dbcraft-test-{}", id.as_str().trim_start_matches("g:"));
        let path = std::env::temp_dir().join(name);
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn config(&self) -> ConnectionConfig {
        let mut config = ConnectionConfig::sqlite_memory("test");
        config.database = self.0.join("shop.db").to_string_lossy().into_owned();
        config
    }

    fn backups(&self) -> Vec<PathBuf> {
        let files = std::fs::read_dir(&self.0).unwrap();
        let mut paths: Vec<_> = files.map(|f| f.unwrap().path()).collect();
        paths.retain(|p| p.to_string_lossy().contains(".bak-"));
        paths.sort();
        paths
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        // The thread of a session closes the file a little after the session is dropped.
        for _ in 0..100 {
            if std::fs::remove_dir_all(&self.0).is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}

type Session = Box<dyn DatabaseSession>;

async fn open(config: &ConnectionConfig) -> Session {
    SqliteDriver::new().open_session(config).await.unwrap()
}

async fn run(session: &mut Session, sql: &str) {
    let result = session.execute(sql, QueryOptions::default()).await;
    result.unwrap_or_else(|e| panic!("{e}\n{sql}"));
}

async fn rows(session: &mut Session, sql: &str) -> Vec<Vec<DbValue>> {
    let options = QueryOptions {
        max_rows: 10_000,
        ..QueryOptions::default()
    };
    match session.execute(sql, options).await {
        Ok(ExecutionOutcome::Rows(result)) => (0..result.rows.len())
            .map(|row| result.rows.row(row).unwrap())
            .collect(),
        other => panic!("{other:?}\n{sql}"),
    }
}

async fn number(session: &mut Session, sql: &str) -> i64 {
    match rows(session, sql).await[0][0] {
        DbValue::Int(n) => n,
        ref other => panic!("{other:?}\n{sql}"),
    }
}

/// Structure, rows with their numbers, sequences and settings: all that must survive a failure.
async fn snapshot(session: &mut Session) -> String {
    let master = "SELECT type, name, tbl_name, sql FROM sqlite_master ORDER BY name, type";
    let objects = rows(session, master).await;
    let mut text = format!("{objects:?}\n");
    for object in &objects {
        let (DbValue::Text(kind), DbValue::Text(name), DbValue::Text(sql)) =
            (&object[0], &object[1], &object[3])
        else {
            continue;
        };
        if kind == "table" {
            let has_rowid = !sql.to_uppercase().contains("WITHOUT ROWID");
            let id = if has_rowid { "rowid, " } else { "" };
            let content = rows(session, &format!("SELECT {id}* FROM \"{name}\"")).await;
            text.push_str(&format!("{name}: {content:?}\n"));
        }
    }
    for pragma in ["foreign_keys", "legacy_alter_table"] {
        let value = number(session, &format!("PRAGMA {pragma}")).await;
        text.push_str(&format!("{pragma}={value}\n"));
    }
    text
}

const SHOP: &[&str] = &[
    "CREATE TABLE customers (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        mail TEXT NOT NULL,
        age TEXT,
        nick TEXT COLLATE NOCASE,
        shout TEXT GENERATED ALWAYS AS (upper(mail)) STORED,
        CONSTRAINT has_at CHECK (mail LIKE '%@%')
    )",
    "CREATE TABLE orders (
        code TEXT NOT NULL,
        customer INTEGER REFERENCES customers (id) ON DELETE CASCADE,
        total REAL DEFAULT 0,
        old_note TEXT
    )",
    "CREATE TABLE tags (name TEXT PRIMARY KEY, weight INT) STRICT, WITHOUT ROWID",
    "CREATE TABLE log (what TEXT)",
    "CREATE TABLE obsolete (id INTEGER PRIMARY KEY, x TEXT)",
    "CREATE UNIQUE INDEX customers_mail ON customers (lower(mail)) WHERE age IS NOT NULL",
    "CREATE INDEX orders_customer ON orders (customer DESC)",
    "CREATE VIEW adults AS SELECT id, mail FROM customers WHERE age >= 18",
    "CREATE VIEW adult_orders AS SELECT o.code FROM orders o JOIN adults a ON a.id = o.customer",
    "CREATE TRIGGER order_added AFTER INSERT ON orders BEGIN
        INSERT INTO log SELECT mail FROM customers WHERE id = new.customer;
    END",
    "INSERT INTO customers (id, mail, age, nick) VALUES
        (1, 'ana@x', '30', 'Ana'), (5, 'leo@x', '12', NULL), (9, 'eva@x', NULL, 'eva')",
    "DELETE FROM customers WHERE id = 9",
    "INSERT INTO orders (rowid, code, customer, total, old_note) VALUES
        (3, 'A', 1, 10.5, 'x'), (70, 'B', 5, 2, NULL)",
    "INSERT INTO tags VALUES ('a', 1), ('b', 2)",
    "INSERT INTO obsolete VALUES (1, 'y')",
];

async fn shop(config: &ConnectionConfig) -> Session {
    let mut session = open(config).await;
    for sql in SHOP {
        run(&mut session, sql).await;
    }
    session
}

fn table<'a>(model: &'a mut SchemaModel, name: &str) -> &'a mut Table {
    let mut tables = model.tables.iter_mut();
    tables.find(|t| t.name.name == name).unwrap()
}

fn column<'a>(model: &'a mut SchemaModel, owner: &str, name: &str) -> &'a mut Column {
    let mut columns = table(model, owner).columns.iter_mut();
    columns.find(|c| c.name == name).unwrap()
}

fn new_column(name: &str, native: &str) -> Column {
    Column {
        id: ObjectId::generate(),
        name: name.to_string(),
        column_type: ColumnType {
            logical: LogicalType::from_native(EngineKind::Sqlite, native),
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

fn constraint(kind: ConstraintKind) -> Constraint {
    Constraint {
        id: ObjectId::generate(),
        name: None,
        kind,
        native: None,
    }
}

fn unique(columns: &[&str]) -> Constraint {
    let columns = columns.iter().map(|c| c.to_string()).collect();
    constraint(ConstraintKind::Unique { columns })
}

fn foreign_key(column: &str, target: &str, referenced: &str) -> Constraint {
    constraint(ConstraintKind::ForeignKey(ForeignKey {
        columns: vec![column.to_string()],
        referenced_table: QualifiedName::new("main", target),
        referenced_columns: vec![referenced.to_string()],
        on_delete: ReferentialAction::NoAction,
        on_update: ReferentialAction::NoAction,
    }))
}

fn confirm_all(plan: &MigrationPlan) -> Vec<ObjectId> {
    plan.destructive.iter().map(|d| d.object.clone()).collect()
}

fn prepare(base: &SchemaModel, change: impl FnOnce(&mut SchemaModel)) -> Migration {
    let mut design = base.clone();
    change(&mut design);
    Migration::new(base.clone(), design, MigrationOptions::default())
}

async fn migrate(
    session: &mut Session,
    change: impl FnOnce(&mut SchemaModel),
) -> Result<MigrationResult, MigrationError> {
    let base = session.read_schema().await.unwrap();
    let migration = prepare(&base, change);
    let confirmed = confirm_all(&migration.plan);
    apply_migration(session.as_mut(), &migration, &confirmed).await
}

fn assert_as_designed(result: &MigrationResult) {
    assert_eq!(result.differences, Default::default(), "{result:#?}");
}

fn data_problems(result: Result<MigrationResult, MigrationError>) -> Vec<i64> {
    match result {
        Err(MigrationError::Data(problems)) => problems.iter().map(|p| p.rows).collect(),
        other => panic!("{other:?}"),
    }
}

/// Something of everything: rebuilds, plain `ALTER TABLE`, renames, new and dropped objects.
fn redesign(model: &mut SchemaModel) {
    let customers = table(model, "customers").id.clone();
    let mail = column(model, "customers", "mail").id.clone();
    set_type(column(model, "customers", "age"), "INTEGER");
    column(model, "customers", "nick").default = Some("'nadie'".to_string());
    // The views mention `mail`, so only one that is not used there can change its name.
    let nick = column(model, "customers", "nick").id.clone();
    assert!(rename_column(model, &customers, &nick, "alias"));
    assert_ne!(mail, nick);
    let orders = table(model, "orders");
    orders.columns.retain(|c| c.name != "old_note");
    let mut state = new_column("state", "TEXT");
    state.nullable = false;
    state.default = Some("'new'".to_string());
    orders.columns.push(state);
    table(model, "tags").options = vec![TableOption::Strict];
    model.tables.retain(|t| t.name.name != "obsolete");
    let mut lines = table(model, "orders").clone();
    lines.id = ObjectId::generate();
    lines.name.name = "lines".to_string();
    lines.columns = vec![new_column("id", "INTEGER"), new_column("tag", "TEXT")];
    lines.indexes.clear();
    lines.constraints = vec![foreign_key("tag", "tags", "name")];
    model.tables.push(lines);
    let log = table(model, "log").id.clone();
    assert!(rename_table(model, &log, "journal"));
}

#[tokio::test]
async fn a_failure_in_any_step_leaves_everything_as_it_was() {
    let folder = Folder::new();
    let mut session = shop(&folder.config()).await;
    let base = session.read_schema().await.unwrap();
    let migration = prepare(&base, redesign);
    let plan = &migration.plan;
    assert_eq!(plan.unsupported, Vec::<String>::new());
    assert!(plan.steps.len() > 20, "{}", plan.to_sql());
    let before = snapshot(&mut session).await;

    for failing in 0..plan.steps.len() {
        let mut broken = plan.clone();
        broken.steps[failing].sql = "INSERT INTO dbcraft_missing VALUES (1)".to_string();
        let request = MigrationRequest {
            confirmed: confirm_all(&broken),
            plan: broken,
            expected: base.clone(),
        };
        let error = session.apply_migration(&request).await.unwrap_err();
        let MigrationError::Failed {
            step,
            state,
            backups,
            ..
        } = &error
        else {
            panic!("{error}");
        };
        assert_eq!(*step, Some(failing), "{error}");
        assert!(state.contains("siguen como estaban"));
        assert_eq!(backups.len(), 1);
        assert_eq!(session.tx_state(), TxState::Idle);
        assert_eq!(snapshot(&mut session).await, before, "step {failing}");
    }
    // None of the copies has replaced another.
    assert_eq!(folder.backups().len(), plan.steps.len());

    let confirmed = confirm_all(plan);
    let result = apply_migration(session.as_mut(), &migration, &confirmed).await;
    assert_as_designed(&result.unwrap());
}

#[tokio::test]
async fn a_redesign_keeps_rows_and_whatever_depends_on_them() {
    let folder = Folder::new();
    let mut session = shop(&folder.config()).await;
    let before = snapshot(&mut session).await;
    let result = migrate(&mut session, redesign).await.unwrap();
    assert_as_designed(&result);

    let customers = "SELECT id, mail, typeof(age), alias, shout FROM customers ORDER BY id";
    let text = |t: &str| DbValue::Text(t.to_string());
    assert_eq!(
        rows(&mut session, customers).await,
        [
            [
                DbValue::Int(1),
                text("ana@x"),
                text("integer"),
                text("Ana"),
                text("ANA@X")
            ],
            [
                DbValue::Int(5),
                text("leo@x"),
                text("integer"),
                DbValue::Null,
                text("LEO@X")
            ],
        ]
    );
    let orders = rows(
        &mut session,
        "SELECT rowid, state FROM orders ORDER BY rowid",
    )
    .await;
    assert_eq!(
        orders,
        [
            [DbValue::Int(3), text("new")],
            [DbValue::Int(70), text("new")]
        ]
    );
    // 9 was deleted before, and AUTOINCREMENT promises not to use it again.
    run(
        &mut session,
        "INSERT INTO customers (mail) VALUES ('new@x')",
    )
    .await;
    assert_eq!(
        number(&mut session, "SELECT max(id) FROM customers").await,
        10
    );
    // Both the trigger and the views still work.
    run(
        &mut session,
        "INSERT INTO orders (code, customer) VALUES ('C', 1)",
    )
    .await;
    assert_eq!(
        number(&mut session, "SELECT count(*) FROM journal").await,
        1 + 2
    );
    assert_eq!(
        number(&mut session, "SELECT count(*) FROM adult_orders").await,
        2
    );
    assert_eq!(number(&mut session, "PRAGMA foreign_keys").await, 1);
    let cascade = "DELETE FROM customers WHERE id = 1";
    run(&mut session, cascade).await;
    assert_eq!(number(&mut session, "SELECT count(*) FROM orders").await, 1);

    // The copy is a complete database with everything as it was.
    let [backup] = &folder.backups()[..] else {
        panic!()
    };
    let [reported] = &result.report.backups[..] else {
        panic!()
    };
    // SQLite resolves links, and the temporary folder of macOS is one.
    assert_eq!(
        std::fs::canonicalize(reported).unwrap(),
        std::fs::canonicalize(backup).unwrap()
    );
    let mut config = folder.config();
    config.database = backup.to_string_lossy().into_owned();
    assert_eq!(snapshot(&mut open(&config).await).await, before);
}

#[tokio::test]
async fn special_tables_survive_a_rebuild() {
    let folder = Folder::new();
    let mut session = open(&folder.config()).await;
    for sql in [
        "CREATE TABLE plain (a TEXT, rowid TEXT)",
        "INSERT INTO plain (_rowid_, a, rowid) VALUES (7, 'x', 'mine'), (20, 'y', 'own')",
        "CREATE TABLE pairs (a TEXT, b TEXT, n INT, PRIMARY KEY (b, a)) WITHOUT ROWID",
        "INSERT INTO pairs VALUES ('1', '2', 3)",
        "CREATE TABLE typed (id INTEGER PRIMARY KEY, a INT, twice INT AS (a * 2) VIRTUAL,
            v ANY, plus INT AS (a + 1) STORED) STRICT",
        "INSERT INTO typed (id, a, v) VALUES (4, 5, x'00ff')",
        "CREATE TABLE tree (id INTEGER PRIMARY KEY, parent INTEGER REFERENCES tree (id))",
        "INSERT INTO tree VALUES (1, NULL), (2, 1)",
        "CREATE TABLE counted (id INTEGER PRIMARY KEY AUTOINCREMENT, a TEXT)",
        "INSERT INTO counted VALUES (50, 'x')",
        "DELETE FROM counted",
        "PRAGMA foreign_keys = OFF",
    ] {
        run(&mut session, sql).await;
    }
    let result = migrate(&mut session, |model| {
        for name in ["plain", "pairs", "typed", "tree", "counted"] {
            let table = table(model, name);
            table.constraints.push(constraint(ConstraintKind::Check {
                expression: "1 = 1".to_string(),
            }));
        }
    })
    .await
    .unwrap();
    assert_as_designed(&result);
    let sum = number(
        &mut session,
        "SELECT sum(_rowid_) FROM plain WHERE rowid = 'mine' OR a = 'y'",
    );
    assert_eq!(sum.await, 27);
    let typed = rows(&mut session, "SELECT id, a, twice, hex(v), plus FROM typed").await;
    assert_eq!(
        format!("{typed:?}"),
        r#"[[Int(4), Int(5), Int(10), Text("00FF"), Int(6)]]"#
    );
    assert_eq!(
        number(&mut session, "SELECT count(*) FROM pairs WHERE n = 3").await,
        1
    );
    let options = rows(
        &mut session,
        "SELECT name, wr, strict FROM pragma_table_list ORDER BY 1",
    )
    .await;
    let options = format!("{options:?}");
    assert!(
        options.contains(r#"[Text("pairs"), Int(1), Int(0)]"#),
        "{options}"
    );
    assert!(
        options.contains(r#"[Text("typed"), Int(0), Int(1)]"#),
        "{options}"
    );
    run(&mut session, "INSERT INTO counted (a) VALUES ('y')").await;
    assert_eq!(number(&mut session, "SELECT id FROM counted").await, 51);
    // The user had them off, and off they stay.
    assert_eq!(number(&mut session, "PRAGMA foreign_keys").await, 0);
    run(&mut session, "PRAGMA foreign_keys = ON").await;
    let orphan = "INSERT INTO tree VALUES (3, 99)";
    assert!(session
        .execute(orphan, QueryOptions::default())
        .await
        .is_err());
}

#[tokio::test]
async fn names_can_be_swapped() {
    let folder = Folder::new();
    let mut session = open(&folder.config()).await;
    for sql in [
        "CREATE TABLE a (x TEXT, y TEXT, gone TEXT)",
        "CREATE TABLE b (z TEXT)",
        "INSERT INTO a VALUES ('x', 'y', 'g')",
        "INSERT INTO b VALUES ('z')",
    ] {
        run(&mut session, sql).await;
    }
    let result = migrate(&mut session, |model| {
        let a = table(model, "a");
        a.columns.retain(|c| c.name != "gone");
        (a.columns[0].name, a.columns[1].name) = ("y".to_string(), "gone".to_string());
        a.columns[0].nullable = false;
        (a.name.name, table(model, "b").name.name) = ("c".to_string(), "a".to_string());
        table(model, "c").name.name = "B".to_string();
    });
    assert_as_designed(&result.await.unwrap());
    let moved = rows(&mut session, "SELECT y, gone FROM B").await;
    assert_eq!(format!("{moved:?}"), r#"[[Text("x"), Text("y")]]"#);
    assert_eq!(number(&mut session, "SELECT count(z) FROM a").await, 1);
}

#[tokio::test]
async fn rows_that_prevent_the_change_are_counted() {
    let folder = Folder::new();
    let mut session = open(&folder.config()).await;
    for sql in [
        "CREATE TABLE p (id INTEGER PRIMARY KEY, n INTEGER)",
        "CREATE TABLE t (a TEXT, b TEXT, c INTEGER, d TEXT)",
        "INSERT INTO p VALUES (1, 1), (2, 1)",
        "INSERT INTO t VALUES ('1', 'x', 1, '5'), ('2', 'x', 2, 'abc'), (NULL, 'y', 7, '12abc'),
            (NULL, 'z', 8, ' 6 '), (NULL, 'x', 9, x'00')",
    ] {
        run(&mut session, sql).await;
    }
    let before = snapshot(&mut session).await;

    let not_null = |m: &mut SchemaModel| column(m, "t", "a").nullable = false;
    assert_eq!(data_problems(migrate(&mut session, not_null).await), [3]);
    let repeated = |m: &mut SchemaModel| table(m, "t").constraints.push(unique(&["b"]));
    assert_eq!(data_problems(migrate(&mut session, repeated).await), [3]);
    let orphans = |m: &mut SchemaModel| {
        let key = foreign_key("c", "p", "id");
        table(m, "t").constraints.push(key);
    };
    assert_eq!(data_problems(migrate(&mut session, orphans).await), [3]);
    let retyped = |m: &mut SchemaModel| set_type(column(m, "t", "d"), "INTEGER");
    assert_eq!(data_problems(migrate(&mut session, retyped).await), [3]);
    let checked = |m: &mut SchemaModel| {
        let expression = "c < 8".to_string();
        let check = constraint(ConstraintKind::Check { expression });
        table(m, "t").constraints.push(check);
    };
    assert_eq!(data_problems(migrate(&mut session, checked).await), [2]);
    let required = |m: &mut SchemaModel| {
        let mut column = new_column("e", "TEXT");
        column.nullable = false;
        table(m, "t").columns.push(column);
    };
    assert_eq!(data_problems(migrate(&mut session, required).await), [5]);
    let strict = |m: &mut SchemaModel| table(m, "t").options = vec![TableOption::Strict];
    assert_eq!(data_problems(migrate(&mut session, strict).await), [1]);
    // All at once, each with its own count.
    let all = migrate(&mut session, |m| {
        not_null(m);
        repeated(m);
        orphans(m);
    });
    let problems = match all.await {
        Err(MigrationError::Data(problems)) => problems,
        other => panic!("{other:?}"),
    };
    assert_eq!(problems.len(), 3);
    assert!(
        problems[0].message.contains("NULL en «main.t.a»: 3"),
        "{problems:?}"
    );

    assert_eq!(snapshot(&mut session).await, before);
    assert!(folder.backups().is_empty(), "nothing was going to change");
}

#[tokio::test]
async fn new_orphans_undo_the_plan_but_old_ones_do_not_block_it() {
    let folder = Folder::new();
    let mut session = shop(&folder.config()).await;
    for sql in [
        "PRAGMA foreign_keys = OFF",
        "INSERT INTO orders (code, customer) VALUES ('Z', 1000)",
        "PRAGMA foreign_keys = ON",
    ] {
        run(&mut session, sql).await;
    }
    let base = session.read_schema().await.unwrap();
    let before = snapshot(&mut session).await;
    let migration = prepare(&base, |m| {
        column(m, "customers", "age").default = Some("1".into())
    });
    let mut plan = migration.plan.clone();
    let copy = plan
        .steps
        .iter_mut()
        .find(|s| s.sql.starts_with("INSERT OR ABORT"));
    copy.unwrap().sql.push_str(" WHERE id <> 1");
    let request = MigrationRequest {
        confirmed: Vec::new(),
        plan,
        expected: base,
    };
    let error = session.apply_migration(&request).await.unwrap_err();
    assert!(error.to_string().contains("sin destino: 1"), "{error}");
    assert_eq!(snapshot(&mut session).await, before);

    let result = apply_migration(session.as_mut(), &migration, &[]).await;
    assert_as_designed(&result.unwrap());
}

#[tokio::test]
async fn changes_made_by_others_only_matter_if_they_touch_the_plan() {
    let folder = Folder::new();
    let mut session = shop(&folder.config()).await;
    let base = session.read_schema().await.unwrap();
    let migration = prepare(&base, |m| {
        column(m, "customers", "age").default = Some("18".to_string());
    });
    // A second connection, like any other program.
    let mut other = open(&folder.config()).await;
    run(
        &mut other,
        "CREATE TABLE unrelated (id INTEGER PRIMARY KEY)",
    )
    .await;
    run(&mut other, "CREATE INDEX tags_weight ON tags (weight)").await;
    let result = apply_migration(session.as_mut(), &migration, &[])
        .await
        .unwrap();
    assert_as_designed(&result);
    let schema = result.schema.unwrap();
    assert!(schema
        .table(&QualifiedName::new("main", "unrelated"))
        .is_some());

    let migration = prepare(&schema, |m| {
        column(m, "customers", "age").default = Some("21".to_string());
    });
    for sql in [
        "CREATE VIEW names AS SELECT mail FROM customers",
        "ALTER TABLE customers ADD COLUMN extra TEXT",
    ] {
        run(&mut other, sql).await;
        let before = snapshot(&mut session).await;
        let error = apply_migration(session.as_mut(), &migration, &[])
            .await
            .unwrap_err();
        assert!(
            matches!(&error, MigrationError::Conflict(c) if !c.is_empty()),
            "{error}"
        );
        assert_eq!(snapshot(&mut session).await, before);
    }
    // Even if the check of the three versions is skipped, the driver makes its own.
    let request = MigrationRequest {
        plan: migration.plan.clone(),
        expected: schema,
        confirmed: Vec::new(),
    };
    let error = session.apply_migration(&request).await.unwrap_err();
    assert!(error.to_string().contains("main.customers"), "{error}");
}

#[tokio::test]
async fn the_engine_itself_refuses_what_is_not_allowed() {
    let folder = Folder::new();
    let mut session = shop(&folder.config()).await;
    let base = session.read_schema().await.unwrap();
    let before = snapshot(&mut session).await;
    let migration = prepare(&base, |m| {
        m.tables.retain(|t| t.name.name != "obsolete");
        table(m, "orders").columns.retain(|c| c.name != "old_note");
    });
    assert_eq!(migration.plan.destructive.len(), 2);
    let all = confirm_all(&migration.plan);

    let mut production = folder.config();
    production.color_tag = Some("prod".to_string());
    let mut read_only = folder.config();
    read_only.read_only = true;
    for (config, reason) in [(production, "producción"), (read_only, "solo lectura")] {
        let mut session = open(&config).await;
        let error = apply_migration(session.as_mut(), &migration, &all)
            .await
            .unwrap_err();
        assert!(
            matches!(&error, MigrationError::Rejected(r) if r.contains(reason)),
            "{error}"
        );
    }

    let error = apply_migration(session.as_mut(), &migration, &all[..1])
        .await
        .unwrap_err();
    assert!(error.to_string().contains("falta confirmar"), "{error}");

    run(&mut session, "BEGIN").await;
    run(&mut session, "INSERT INTO log VALUES ('mine')").await;
    let request = MigrationRequest {
        plan: migration.plan.clone(),
        expected: base.clone(),
        confirmed: all.clone(),
    };
    for error in [
        apply_migration(session.as_mut(), &migration, &all)
            .await
            .unwrap_err(),
        session.apply_migration(&request).await.unwrap_err(),
    ] {
        assert!(error.to_string().contains("transacción abierta"), "{error}");
    }
    assert_eq!(session.tx_state(), TxState::InTransaction);
    assert_eq!(
        number(&mut session, "SELECT count(*) FROM log WHERE what = 'mine'").await,
        1
    );
    run(&mut session, "ROLLBACK").await;
    assert_eq!(snapshot(&mut session).await, before);
    assert!(folder.backups().is_empty());
}

#[tokio::test]
async fn cancelling_undoes_everything() {
    let folder = Folder::new();
    let mut session = shop(&folder.config()).await;
    let base = session.read_schema().await.unwrap();
    let before = snapshot(&mut session).await;
    let mut plan = prepare(&base, redesign).plan;
    // Something that never ends, halfway through.
    let middle = plan.steps.len() / 2;
    plan.steps[middle].sql = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n) \
                              SELECT count(*) FROM n"
        .to_string();
    let request = MigrationRequest {
        confirmed: confirm_all(&plan),
        plan,
        expected: base,
    };
    let cancel = session.cancel_handle();
    let stop = async {
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            cancel.cancel().await.unwrap();
        }
    };
    let result = tokio::select! {
        result = session.apply_migration(&request) => result,
        () = stop => unreachable!(),
    };
    let error = result.unwrap_err();
    assert!(error.to_string().contains("Cancelado"), "{error}");
    assert_eq!(snapshot(&mut session).await, before);
    assert_eq!(session.tx_state(), TxState::Idle);
}

#[tokio::test]
async fn another_writer_makes_it_fail_without_touching_anything() {
    let folder = Folder::new();
    let mut session = shop(&folder.config()).await;
    let base = session.read_schema().await.unwrap();
    let before = snapshot(&mut session).await;
    run(&mut session, "PRAGMA busy_timeout = 100").await;
    let migration = prepare(&base, redesign);
    let mut other = open(&folder.config()).await;
    run(&mut other, "BEGIN IMMEDIATE").await;
    let confirmed = confirm_all(&migration.plan);
    let error = apply_migration(session.as_mut(), &migration, &confirmed)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("Otro programa"), "{error}");
    assert!(error.is_in_use());
    assert_eq!(snapshot(&mut session).await, before);
}

#[tokio::test]
async fn a_database_in_wal_mode_is_backed_up_whole() {
    let folder = Folder::new();
    let mut session = open(&folder.config()).await;
    rows(&mut session, "PRAGMA journal_mode = WAL").await;
    run(&mut session, "CREATE TABLE t (a TEXT)").await;
    run(&mut session, "INSERT INTO t VALUES ('only in the log')").await;
    let result = migrate(&mut session, |m| column(m, "t", "a").nullable = false).await;
    let path = result.unwrap().report.backups.remove(0);
    assert!(Path::new(&path).is_file());
    let mut config = folder.config();
    config.database = path;
    let count = "SELECT count(*) FROM t";
    assert_eq!(number(&mut open(&config).await, count).await, 1);
}

#[tokio::test]
async fn a_database_in_memory_says_it_has_no_copy() {
    let mut session = open(&ConnectionConfig::sqlite_memory("m")).await;
    run(&mut session, "CREATE TABLE t (a TEXT)").await;
    let result = migrate(&mut session, |m| column(m, "t", "a").nullable = false).await;
    let report = result.unwrap().report;
    assert!(report.backups.is_empty() && report.notes[0].contains("memoria"));
}

#[tokio::test]
async fn a_view_that_would_stop_working_stops_the_plan() {
    let folder = Folder::new();
    let mut session = shop(&folder.config()).await;
    let before = snapshot(&mut session).await;
    // `adults` needs the column, and the design leaves the view as it is.
    let result = migrate(&mut session, |m| {
        table(m, "customers").columns.retain(|c| c.name != "age");
        table(m, "customers").indexes.clear();
        column(m, "customers", "nick").nullable = false;
        column(m, "customers", "nick").default = Some("''".to_string());
    });
    // Leo has no nick.
    assert_eq!(data_problems(result.await), [1]);
    let result = migrate(&mut session, |m| {
        table(m, "customers").columns.retain(|c| c.name != "age");
        table(m, "customers").indexes.clear();
        column(m, "customers", "nick").default = Some("''".to_string());
    });
    let error = result.await.unwrap_err();
    assert!(
        error.to_string().contains("Comprobar que la vista"),
        "{error}"
    );
    assert_eq!(snapshot(&mut session).await, before);
}

#[tokio::test]
async fn impossible_plans_are_explained_and_do_not_run() {
    let mut session = open(&ConnectionConfig::sqlite_memory("m")).await;
    run(&mut session, "CREATE TABLE t (a TEXT)").await;
    let base = session.read_schema().await.unwrap();
    let mut design = base.clone();
    design.tables[0].comment = Some("nota".to_string());
    let plan = plan_migration(&base, &design, MigrationOptions::default());
    assert!(plan.unsupported[0].contains("comentarios"), "{plan:?}");
    let result = migrate(&mut session, |m| {
        m.tables[0].comment = Some("nota".to_string())
    });
    assert!(matches!(result.await, Err(MigrationError::Rejected(_))));
}
