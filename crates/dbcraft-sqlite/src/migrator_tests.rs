use std::cell::Cell;
use std::path::PathBuf;
use std::sync::Arc;

use dbcraft_core::domain::schema::{MigrationOptions, ObjectId};
use dbcraft_core::ConnectionConfig;
use dbcraft_schema::plan_migration;

use super::*;
use crate::cancellation::Cancellation;

struct Bench {
    folder: PathBuf,
    conn: Connection,
    cancellation: Arc<Cancellation>,
    config: ConnectionConfig,
    request: MigrationRequest,
}

impl Bench {
    fn new() -> Self {
        let id = ObjectId::generate();
        let folder = std::env::temp_dir().join(format!("dbcraft-test-{}", &id.as_str()[2..]));
        std::fs::create_dir(&folder).unwrap();
        let conn = Connection::open(folder.join("a.db")).unwrap();
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             CREATE TABLE p (id INTEGER PRIMARY KEY, a TEXT);
             CREATE TABLE c (id INTEGER PRIMARY KEY, p INTEGER REFERENCES p (id));
             CREATE VIEW v AS SELECT a FROM p;
             INSERT INTO p VALUES (1, 'x'), (2, 'y');
             INSERT INTO c VALUES (1, 2);",
        )
        .unwrap();
        let expected = read_schema(&conn).unwrap();
        let mut design = expected.clone();
        for table in &mut design.tables {
            table.columns[1].nullable = false;
        }
        let plan = plan_migration(&expected, &design, MigrationOptions::default());
        assert!(plan.steps.len() > 8 && plan.checks.len() == 2);
        Self {
            folder,
            cancellation: Arc::new(Cancellation::new(conn.get_interrupt_handle())),
            conn,
            config: ConnectionConfig::sqlite_memory("x"),
            request: MigrationRequest {
                plan,
                expected,
                confirmed: Vec::new(),
            },
        }
    }

    /// Applies the plan and calls `act` at the check number `at`, if it gets that far.
    fn apply(
        &self,
        at: usize,
        act: impl Fn() + Send + 'static,
    ) -> Result<MigrationReport, MigrationError> {
        let mut operation = self.cancellation.begin();
        let count = Cell::new(0);
        operation.before_check = Some(Box::new(move || {
            if count.replace(count.get() + 1) == at {
                act();
            }
        }));
        let guard = MigrationGuard::open(&self.config);
        apply(&self.conn, &guard, &self.request, &operation)
    }

    fn state(&self) -> String {
        let text = |sql: &str| -> String {
            let sql = format!("SELECT group_concat(x, ';') FROM (SELECT {sql})");
            self.conn.query_row(&sql, [], |row| row.get(0)).unwrap()
        };
        assert!(self.conn.is_autocommit());
        let rows = [
            text("sql AS x FROM sqlite_master ORDER BY name"),
            text("id || a AS x FROM p"),
            text("id || p AS x FROM c"),
            text("foreign_keys AS x FROM pragma_foreign_keys"),
        ];
        rows.join("\n")
    }

    fn copies(&self) -> usize {
        std::fs::read_dir(&self.folder).unwrap().count() - 1
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        self.conn = Connection::open_in_memory().unwrap();
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

#[test]
fn a_cancellation_between_two_statements_is_never_lost() {
    let bench = Bench::new();
    let before = bench.state();
    let mut at = 0;
    let report = loop {
        let cancellation = Arc::clone(&bench.cancellation);
        let copies = bench.copies();
        match bench.apply(at, move || cancellation.request()) {
            Ok(report) => break report,
            Err(error) => {
                let text = error.to_string().to_lowercase();
                assert!(text.contains("por el usuario"), "{at}: {error}");
                let MigrationError::Failed { backups, .. } = &error else {
                    panic!("{error}");
                };
                assert_eq!(
                    bench.copies() - copies,
                    backups.len(),
                    "no partial copy left"
                );
            }
        }
        assert_eq!(bench.state(), before, "{at}");
        at += 1;
    };
    // The opening, both checks, the copy (before and during), every step and the commit.
    let expected = SQLITE_OPENING.len() + 2 + 2 + bench.request.plan.steps.len() + 1;
    assert_eq!(at, expected);
    assert_eq!(report.backups.len(), 1);
    assert_ne!(bench.state(), before);
}

#[test]
fn a_cancellation_only_affects_its_own_operation() {
    let bench = Bench::new();
    // Requested before its turn comes.
    let operation = bench.cancellation.begin();
    bench.cancellation.request();
    let guard = MigrationGuard::open(&bench.config);
    let result = apply(&bench.conn, &guard, &bench.request, &operation);
    assert!(result.unwrap_err().to_string().contains(CANCELLED));
    drop(operation);
    // Requested when there is nothing to cancel.
    bench.cancellation.request();
    assert!(bench.apply(usize::MAX, || {}).is_ok());
}

#[test]
fn nothing_interrupts_the_commit() {
    let bench = Bench::new();
    let count = |operation: Option<&Operation>| {
        let mut stmt = bench.conn.prepare("SELECT 1 UNION ALL SELECT 2").unwrap();
        let mut rows = stmt.query([]).unwrap();
        rows.next().unwrap();
        if let Some(operation) = operation {
            operation.close().unwrap();
        }
        bench.cancellation.request();
        rows.next().map(|row| row.is_some())
    };
    assert!(count(None).is_err(), "this is how an interruption looks");
    let operation = bench.cancellation.begin();
    assert!(count(Some(&operation)).unwrap());
}

#[test]
fn a_connection_marked_halfway_undoes_the_plan() {
    let bench = Bench::new();
    let before = bench.state();
    let mut production = bench.config.clone();
    production.color_tag = Some("prod".to_string());
    // While it runs the last steps.
    let last = SQLITE_OPENING.len() + 2 + 2 + bench.request.plan.steps.len() - 1;
    let result = bench.apply(last, move || MigrationGuard::connection_saved(&production));
    let error = result.unwrap_err().to_string();
    assert!(error.contains("producción"), "{error}");
    assert_eq!(bench.state(), before);
}

#[test]
fn a_connection_marked_while_the_commit_waits_undoes_the_plan() {
    let bench = Bench::new();
    let before = bench.state();
    let reader = Connection::open(bench.folder.join("a.db")).unwrap();
    reader.execute_batch("BEGIN; SELECT * FROM p;").unwrap();
    let mut production = bench.config.clone();
    production.color_tag = Some("prod".to_string());
    let last = SQLITE_OPENING.len() + 2 + 2 + bench.request.plan.steps.len() - 1;
    let result = bench.apply(last, move || {
        let production = production.clone();
        std::thread::spawn(move || {
            sleep(Duration::from_millis(300));
            MigrationGuard::connection_saved(&production);
        });
    });
    let error = result.unwrap_err().to_string();
    assert!(error.contains("producción"), "{error}");
    drop(reader);
    assert_eq!(bench.state(), before);
    let wait = "SELECT timeout FROM pragma_busy_timeout";
    let wait: i64 = bench.conn.query_row(wait, [], |row| row.get(0)).unwrap();
    assert_eq!(wait, 5000);
}
