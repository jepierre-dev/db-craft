//! Runs a change that the user has approved, on a connection used only for it. The review of the
//! text is repeated here, but what counts is SQLite: one statement at a time, an authorizer that
//! rejects what is not listed, and a transaction that has to be still open after each statement.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use dbcraft_core::services::write_review::WriteKind;
use dbcraft_core::{
    review_write, ApprovedWrite, CancelHandle, CommitPermit, ConnectionConfig, DbError, EngineKind,
    WriteError, WriteReport, WriteSession,
};
use rusqlite::config::DbConfig;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::limits::Limit;
use rusqlite::{Connection, Error, ErrorCode, OpenFlags};

use crate::cancellation::{Cancellation, Cancelled, Operation};
use crate::row_tally::Tally;
use crate::side_effects::replaces_unknown_table;

const LOCK_RETRY: Duration = Duration::from_millis(20);

pub(crate) type Hook = fn(AuthContext<'_>) -> Authorization;
pub(crate) const NO_AUTHORIZER: Option<Hook> = None;

struct SqliteWriter {
    conn: Connection,
    cancellation: Arc<Cancellation>,
    /// From the start, so that cancelling before it runs is not lost.
    operation: Operation,
    clock: Arc<Clock>,
}

pub(crate) async fn open_writer(
    config: &ConnectionConfig,
) -> Result<Box<dyn WriteSession>, DbError> {
    if let Some(refusal) = config.refuses_agent_writes() {
        return Err(DbError::Blocked(refusal.to_string()));
    }
    let path = config.database.trim().to_string();
    let mut conn = tokio::task::spawn_blocking(move || open(&path))
        .await
        .map_err(|e| DbError::Internal(e.to_string()))??;
    let clock = Arc::new(Clock::default());
    let watched = Arc::clone(&clock);
    let cancellation = Cancellation::with_limit(&mut conn, move || watched.check());
    let cancellation = cancellation.map_err(|e| DbError::Internal(e.to_string()))?;
    let cancellation = Arc::new(cancellation);
    Ok(Box::new(SqliteWriter {
        operation: cancellation.begin(),
        cancellation,
        conn,
        clock,
    }))
}

/// Never creates the file: a change is for the database that the user saw. The errors do not say
/// the path, because the agent may read them.
fn open(path: &str) -> Result<Connection, DbError> {
    if !Path::new(path).is_file() {
        return Err(DbError::Connection(
            "el archivo de la base de datos no existe".to_string(),
        ));
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let failed = |_| DbError::Connection("no se pudo abrir la base de datos".to_string());
    let conn = Connection::open_with_flags(path, flags).map_err(failed)?;
    harden(&conn).map_err(failed)?;
    Ok(conn)
}

pub(crate) fn harden(conn: &Connection) -> Result<(), Error> {
    // The waits are ours, so that they can be cancelled.
    conn.busy_timeout(Duration::ZERO)?;
    conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA trusted_schema = OFF;")?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
    conn.set_limit(Limit::SQLITE_LIMIT_ATTACHED, 0)?;
    Ok(())
}

/// Everything that is not listed is rejected, including what future versions of SQLite may add.
/// Mostly transactions, savepoints, `ATTACH`, pragmas and triggers.
pub(crate) fn authorize(context: AuthContext<'_>) -> Authorization {
    let allowed = match context.action {
        AuthAction::Select
        | AuthAction::Read { .. }
        | AuthAction::Recursive
        | AuthAction::Insert { .. }
        | AuthAction::Update { .. }
        | AuthAction::Delete { .. }
        | AuthAction::CreateTable { .. }
        | AuthAction::CreateIndex { .. }
        | AuthAction::CreateView { .. }
        | AuthAction::CreateTempTable { .. }
        | AuthAction::CreateTempIndex { .. }
        | AuthAction::CreateTempView { .. }
        | AuthAction::AlterTable { .. }
        | AuthAction::DropTable { .. }
        | AuthAction::DropIndex { .. }
        | AuthAction::DropView { .. }
        | AuthAction::DropTempTable { .. }
        | AuthAction::DropTempIndex { .. }
        | AuthAction::DropTempView { .. }
        | AuthAction::DropVtable { .. }
        // A table goes with its triggers. `DROP TRIGGER` itself is refused by the review.
        | AuthAction::DropTrigger { .. }
        | AuthAction::DropTempTrigger { .. }
        // Building an index counts as building it again.
        | AuthAction::Reindex { .. } => true,
        AuthAction::Function { function_name } => {
            !function_name.eq_ignore_ascii_case("load_extension")
        }
        // SQLite asks for them on its own: `ALTER TABLE … ADD … CHECK` and full-text tables.
        AuthAction::Pragma { pragma_name, .. } => ["quick_check", "data_version"]
            .iter()
            .any(|name| pragma_name.eq_ignore_ascii_case(name)),
        _ => false,
    };
    if allowed {
        Authorization::Allow
    } else {
        Authorization::Deny
    }
}

/// Stops the change if nobody waits for it any more: its thread cannot be dropped.
struct CancelOnDrop(Arc<Cancellation>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.request();
    }
}

#[async_trait]
impl WriteSession for SqliteWriter {
    fn cancel_handle(&self) -> Arc<dyn CancelHandle> {
        Arc::clone(&self.cancellation) as Arc<dyn CancelHandle>
    }

    async fn write(
        self: Box<Self>,
        change: ApprovedWrite,
        permit: Arc<dyn CommitPermit>,
    ) -> Result<WriteReport, WriteError> {
        let _guard = CancelOnDrop(Arc::clone(&self.cancellation));
        tokio::task::spawn_blocking(move || Run::new(*self, change).write(permit.as_ref()))
            .await
            // It stopped halfway, and nobody can say where.
            .unwrap_or_else(|e| Err(WriteError::Unknown(e.to_string())))
    }
}

/// When the statement in course has to stop, and whether it was stopped for that.
#[derive(Default)]
struct Clock {
    /// `None` when time has no say.
    limit: Mutex<Option<Instant>>,
    is_over: AtomicBool,
}

impl Clock {
    fn set(&self, limit: Option<Instant>) {
        *self.limit.lock().unwrap_or_else(PoisonError::into_inner) = limit;
        self.is_over.store(false, Ordering::Relaxed);
    }

    fn check(&self) -> bool {
        let limit = *self.limit.lock().unwrap_or_else(PoisonError::into_inner);
        if limit.is_some_and(|limit| Instant::now() >= limit) {
            self.is_over.store(true, Ordering::Relaxed);
        }
        self.is_over.load(Ordering::Relaxed)
    }
}

struct Run {
    conn: Connection,
    operation: Operation,
    change: ApprovedWrite,
    clock: Arc<Clock>,
    /// For everything.
    end: Instant,
}

impl Run {
    fn new(writer: SqliteWriter, change: ApprovedWrite) -> Self {
        let end = Instant::now() + change.limits().total_timeout;
        writer.clock.set(Some(end));
        Self {
            conn: writer.conn,
            operation: writer.operation,
            change,
            clock: writer.clock,
            end,
        }
    }

    fn write(mut self, permit: &dyn CommitPermit) -> Result<WriteReport, WriteError> {
        let result = self
            .transaction()
            .and_then(|report| self.commit(permit).map(|()| report));
        // Not even a last «cancel» may interrupt this. If it failed, closing the connection right
        // after would undo it as well.
        self.operation.force_close();
        let _ = self.let_go();
        if !self.conn.is_autocommit() {
            let _ = self.conn.execute_batch("ROLLBACK");
        }
        result
    }

    fn transaction(&mut self) -> Result<WriteReport, WriteError> {
        let kinds = self.review()?;
        self.begin()?;

        let mut report = WriteReport::default();
        let change = self.change.clone();
        for (i, (sql, kind)) in change.statements().zip(kinds).enumerate() {
            let limit = Instant::now() + self.change.limits().statement_timeout;
            self.clock.set(Some(limit.min(self.end)));
            self.check(Some(i))?;
            if kind == WriteKind::Rows && replaces_unknown_table(sql) {
                return Err(undone(
                    Some(i),
                    DbError::Blocked(
                        "no se puede saber qué filas quita este REPLACE porque no se reconoce su \
                         tabla; propón la escritura nombrando la tabla directamente"
                            .to_string(),
                    ),
                ));
            }
            let tally = match kind {
                WriteKind::Rows => Tally::before(&mut self.conn, sql),
                _ => Tally::before_structure(&mut self.conn, i, sql),
            };
            let tally = tally.map_err(|e| self.failed(Some(i), &e))?;
            self.run(sql).map_err(|e| self.failed(Some(i), &e))?;
            if self.conn.is_autocommit() {
                return Err(WriteError::Unknown(format!(
                    "la sentencia {} terminó la transacción por su cuenta",
                    i + 1
                )));
            }
            if kind == WriteKind::Rows {
                let rows = tally.after(&mut self.conn);
                let rows = rows.map_err(|e| self.failed(Some(i), &e))?;
                report.push(rows.own, rows.all);
            } else {
                let refusal = tally.refusal_to_drop(&mut self.conn);
                if let Some(error) = refusal.map_err(|e| self.failed(Some(i), &e))? {
                    return Err(undone(Some(i), error));
                }
                report.push_uncounted();
            }
            report.check(change.limits().max_rows)?;
        }
        Ok(report)
    }

    /// What each statement does, or the first reason not to run any.
    fn review(&self) -> Result<Vec<WriteKind>, WriteError> {
        let refused = |statement, reason| undone(statement, DbError::Blocked(reason));
        let mut kinds = Vec::new();
        for (i, sql) in self.change.statements().enumerate() {
            let review = review_write(sql, EngineKind::Sqlite)
                .map_err(|refusal| refused(Some(i), refusal.reason.to_string()))?;
            // One, because it has to be prepared as one.
            kinds.push(review.statements[0].kind);
        }
        if kinds.contains(&WriteKind::Rows) && self.change.limits().max_rows.is_none() {
            return Err(refused(None, "falta el máximo de filas".to_string()));
        }
        Ok(kinds)
    }

    /// From here on nobody else can write, and what they do is waited for only here.
    fn begin(&self) -> Result<(), WriteError> {
        let limit = Instant::now() + self.change.limits().lock_timeout;
        loop {
            self.check(None)?;
            match self.conn.execute_batch("BEGIN IMMEDIATE") {
                Err(error) if is_busy(&error) && Instant::now() < limit => {
                    std::thread::sleep(LOCK_RETRY);
                }
                result => return result.map_err(|e| self.failed(None, &e)),
            }
        }
    }

    /// Only what the user approved needs the authorizer.
    fn run(&mut self, sql: &str) -> Result<(), Error> {
        self.conn.authorizer(Some(authorize as Hook))?;
        let result = self.run_authorized(sql);
        self.conn.authorizer(NO_AUTHORIZER)?;
        result
    }

    fn run_authorized(&self, sql: &str) -> Result<(), Error> {
        // It fails if there is more than one.
        let mut statement = self.conn.prepare(sql)?;
        if statement.parameter_count() > 0 {
            return Err(Error::InvalidParameterCount(0, statement.parameter_count()));
        }
        // To the end: with `RETURNING`, the rows are not for the agent.
        let mut rows = statement.query([])?;
        while rows.next()?.is_some() {}
        Ok(())
    }

    /// Waits here for whoever is reading, so that the permit is never older than the wait.
    fn commit(&mut self, permit: &dyn CommitPermit) -> Result<(), WriteError> {
        self.check(None)?;
        self.let_go().map_err(|e| self.failed(None, &e))?;
        let limit = Instant::now() + self.change.limits().lock_timeout;
        loop {
            permit.authorize_commit().map_err(WriteError::Withdrawn)?;
            self.operation.close().map_err(|Cancelled| cancelled())?;
            let error = match self.conn.execute_batch("COMMIT") {
                Ok(()) => return Ok(()),
                Err(error) => error,
            };
            if may_be_saved(&error) {
                return Err(WriteError::Unknown(error.to_string()));
            }
            if !is_busy(&error) || Instant::now() >= limit {
                return Err(self.failed(None, &error));
            }
            self.operation.reopen().map_err(|Cancelled| cancelled())?;
            std::thread::sleep(LOCK_RETRY);
        }
    }

    /// The end of the transaction is ours: neither the clock nor the authorizer have a say.
    fn let_go(&mut self) -> Result<(), Error> {
        self.clock.set(None);
        self.conn.authorizer(None::<Hook>)
    }

    fn check(&self, statement: Option<usize>) -> Result<(), WriteError> {
        if self.operation.check() == Err(Cancelled) {
            return Err(undone(statement, DbError::Cancelled));
        }
        if self.clock.check() {
            return Err(undone(statement, too_long()));
        }
        Ok(())
    }

    fn failed(&self, statement: Option<usize>, error: &Error) -> WriteError {
        // Asked in this order because SQLite does not always give an interruption its own code.
        let error = if self.operation.is_cancelled() {
            DbError::Cancelled
        } else if self.clock.is_over.load(Ordering::Relaxed) {
            too_long()
        } else if is_busy(error) {
            DbError::Query("Otro programa está usando la base y no la soltó a tiempo".to_string())
        } else if is_denied(error) {
            DbError::Blocked("la sentencia hace algo que un agente no puede proponer".to_string())
        } else {
            match error {
                Error::MultipleStatement => {
                    DbError::Blocked("hay más de una sentencia donde debía haber una".to_string())
                }
                Error::InvalidParameterCount(..) => {
                    DbError::Blocked("la sentencia tiene parámetros sin valor".to_string())
                }
                _ => DbError::Query(error.to_string()),
            }
        };
        undone(statement, error)
    }
}

fn undone(statement: Option<usize>, error: DbError) -> WriteError {
    WriteError::Undone { statement, error }
}

fn cancelled() -> WriteError {
    undone(None, DbError::Cancelled)
}

fn too_long() -> DbError {
    DbError::Query("tardó más de lo permitido".to_string())
}

fn is_busy(error: &Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
    )
}

fn is_denied(error: &Error) -> bool {
    // A function has no code of its own: only the text of SQLite tells it apart.
    error.sqlite_error_code() == Some(ErrorCode::AuthorizationForStatementDenied)
        || error
            .to_string()
            .starts_with("not authorized to use function")
}

/// If the disk fails during the `COMMIT`, the last thing written may be enough for the next one
/// who opens the file to find the change there.
fn may_be_saved(error: &Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(ErrorCode::SystemIoFailure | ErrorCode::DatabaseCorrupt)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: &str = "CREATE TABLE p (id INTEGER PRIMARY KEY, a TEXT);
        CREATE TABLE c (id INTEGER PRIMARY KEY, p INTEGER REFERENCES p (id) ON DELETE CASCADE);
        CREATE TRIGGER g AFTER INSERT ON p BEGIN UPDATE p SET a = upper(a) WHERE id = new.id; END;
        CREATE VIRTUAL TABLE words USING fts5(word);
        CREATE VIEW v AS SELECT a FROM p;
        INSERT INTO p VALUES (1, 'x');";

    /// Without the review, to see what the engine alone does.
    fn alone(sql: &str) -> Result<(), Error> {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(START).unwrap();
        harden(&conn).unwrap();
        conn.execute_batch("BEGIN IMMEDIATE").unwrap();
        conn.authorizer(Some(authorize as Hook)).unwrap();
        let result = conn
            .prepare(sql)
            .and_then(|mut s| s.query([])?.next().map(|_| ()));
        assert!(!conn.is_autocommit(), "{sql}");
        result
    }

    #[test]
    fn the_engine_itself_refuses_what_is_not_a_change() {
        for sql in [
            "BEGIN",
            "COMMIT",
            "END",
            "ROLLBACK",
            "SAVEPOINT a",
            "RELEASE a",
            "ROLLBACK TO a",
            "ATTACH ':memory:' AS other",
            "DETACH main",
            "PRAGMA journal_mode = OFF",
            "PRAGMA foreign_keys",
            "PRAGMA writable_schema = ON",
            "SELECT * FROM pragma_table_info('p')",
            "ANALYZE",
            "CREATE TRIGGER h AFTER INSERT ON p BEGIN DELETE FROM p; END",
            "CREATE TEMP TRIGGER h AFTER INSERT ON p BEGIN DELETE FROM p; END",
            "CREATE VIRTUAL TABLE w USING fts5(a)",
            "INSERT INTO p (a) SELECT load_extension('x')",
        ] {
            let error = alone(sql).expect_err(sql);
            assert!(is_denied(&error), "{sql}: {error}");
        }
        for sql in [
            "VACUUM",
            "DELETE FROM p; DELETE FROM c",
            "UPDATE sqlite_master SET sql = ''",
            "INSERT INTO words_data VALUES (1, 'x')",
        ] {
            assert!(alone(sql).is_err(), "{sql}");
        }
    }

    #[test]
    fn what_can_be_proposed_is_enough_for_the_engine() {
        for sql in [
            "INSERT INTO p (a) VALUES ('ñ') RETURNING id",
            "INSERT INTO p VALUES (1, 'y') ON CONFLICT (id) DO UPDATE SET a = excluded.a",
            "REPLACE INTO p VALUES (1, 'y')",
            "WITH n AS (SELECT 1 AS i) DELETE FROM p WHERE id IN (SELECT i FROM n)",
            "UPDATE p SET a = a || json_array(random())",
            "INSERT INTO words VALUES ('uno')",
            "CREATE TABLE t AS SELECT * FROM p",
            "CREATE TEMP TABLE t (id INTEGER PRIMARY KEY AUTOINCREMENT)",
            "CREATE UNIQUE INDEX i ON p (lower(a)) WHERE a IS NOT NULL",
            "CREATE VIEW w AS SELECT * FROM v",
            "ALTER TABLE p RENAME TO q",
            "ALTER TABLE p RENAME COLUMN a TO b",
            "ALTER TABLE c DROP COLUMN p",
            "ALTER TABLE p ADD COLUMN n INTEGER NOT NULL DEFAULT 0 CHECK (n >= 0)",
            "DROP VIEW v",
            "DROP TABLE p",
            "DROP TABLE words",
        ] {
            alone(sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
        }
    }
}
