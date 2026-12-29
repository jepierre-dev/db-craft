use std::thread::sleep;
use std::time::{Duration, Instant};

use dbcraft_core::domain::schema::{
    DataProblem, MigrationError, MigrationReport, MigrationRequest, StepPhase, SQLITE_OPENING,
};
use dbcraft_core::services::MigrationGuard;
use dbcraft_core::{DbError, TxState};
use rusqlite::{Connection, Error, ErrorCode};

use crate::backup::back_up;
use crate::cancellation::{Cancelled, Operation};
use crate::introspection::quote_ident;
use crate::schema_reader::read_schema;

/// Runs an approved plan. Whatever happens, the connection ends up without a transaction and
/// with the settings it had.
pub(crate) fn apply(
    conn: &Connection,
    guard: &MigrationGuard,
    request: &MigrationRequest,
    operation: &Operation,
) -> Result<MigrationReport, MigrationError> {
    let tx_state = if conn.is_autocommit() {
        TxState::Idle
    } else {
        TxState::InTransaction
    };
    guard.authorize(request, tx_state)?;
    let mut run = Run {
        conn,
        guard,
        request,
        operation,
        report: MigrationReport::default(),
    };
    let settings = Settings::read(conn).map_err(|e| run.failed(None, &e))?;
    let wait = u64::try_from(settings.busy_timeout).unwrap_or(0);
    let result = run.transaction(Duration::from_millis(wait));
    operation.force_close();
    drop(settings);
    result.map(|()| run.report)
}

/// Restores the connection when it goes away, even in the middle of a failure.
struct Settings<'a> {
    conn: &'a Connection,
    foreign_keys: i64,
    legacy_alter_table: i64,
    /// Milliseconds.
    busy_timeout: i64,
}

impl<'a> Settings<'a> {
    fn read(conn: &'a Connection) -> Result<Self, Error> {
        let pragma = |name: &str| conn.query_row(&format!("PRAGMA {name}"), [], |row| row.get(0));
        Ok(Self {
            conn,
            foreign_keys: pragma("foreign_keys")?,
            legacy_alter_table: pragma("legacy_alter_table")?,
            busy_timeout: pragma("busy_timeout")?,
        })
    }
}

impl Drop for Settings<'_> {
    fn drop(&mut self) {
        // The pragma has no effect inside a transaction, so this has to go first.
        if !self.conn.is_autocommit() {
            let _ = self.conn.execute_batch("ROLLBACK");
        }
        let _ = self.conn.execute_batch(&format!(
            "PRAGMA foreign_keys = {}; PRAGMA legacy_alter_table = {};
             PRAGMA busy_timeout = {}",
            self.foreign_keys, self.legacy_alter_table, self.busy_timeout
        ));
    }
}

struct Run<'a> {
    conn: &'a Connection,
    guard: &'a MigrationGuard,
    request: &'a MigrationRequest,
    operation: &'a Operation,
    report: MigrationReport,
}

impl Run<'_> {
    fn transaction(&mut self, wait: Duration) -> Result<(), MigrationError> {
        let plan = &self.request.plan;
        for sql in SQLITE_OPENING
            .into_iter()
            .chain(plan.opening.iter().map(String::as_str))
        {
            self.check_cancelled(None)?;
            run_to_end(self.conn, sql).map_err(|e| self.failed(None, &e))?;
        }
        // Nobody else can write from here on, so what is true now is true until the end.
        let current = read_schema(self.conn).map_err(|e| self.failure(None, reason(e)))?;
        self.request.check_unchanged(&current)?;
        self.check_data()?;
        let orphans = self.orphans();
        for schema in &plan.databases {
            self.check_cancelled(None)?;
            match back_up(self.conn, schema, self.operation) {
                Ok(Some(path)) => self.report.backups.push(path),
                Ok(None) => self.report.notes.push(format!(
                    "«{schema}» solo existe en memoria y no tiene copia de seguridad"
                )),
                Err(error) => {
                    let reason = format!("No se pudo hacer la copia de seguridad: {error}");
                    return Err(self.failure(None, reason));
                }
            }
        }

        for (i, step) in plan.steps_in(StepPhase::Transaction) {
            self.check_cancelled(Some(i))?;
            run_to_end(self.conn, &step.sql).map_err(|e| self.failed(Some(i), &e))?;
        }
        self.check_orphans(orphans)?;
        self.still_allowed()?;
        let close = self.operation.close();
        close.map_err(|Cancelled| self.cancelled(None))?;
        self.commit(wait)
    }

    fn still_allowed(&self) -> Result<(), MigrationError> {
        let allowed = self.guard.allow_changes();
        allowed.map_err(|reason| self.failure(None, reason))
    }

    /// Waits here for whoever is reading, instead of letting SQLite do it, so that the answer
    /// about whether it is allowed is never older than the wait.
    fn commit(&self, wait: Duration) -> Result<(), MigrationError> {
        let no_wait = self.conn.busy_timeout(Duration::ZERO);
        no_wait.map_err(|e| self.failed(None, &e))?;
        let limit = Instant::now() + wait;
        loop {
            self.still_allowed()?;
            match run_to_end(self.conn, "COMMIT") {
                Err(error)
                    if error.sqlite_error_code() == Some(ErrorCode::DatabaseBusy)
                        && Instant::now() < limit =>
                {
                    sleep(COMMIT_RETRY);
                }
                result => return result.map_err(|e| self.failed(None, &e)),
            }
        }
    }

    fn check_cancelled(&self, next_step: Option<usize>) -> Result<(), MigrationError> {
        let check = self.operation.check();
        check.map_err(|Cancelled| self.cancelled(next_step))
    }

    fn cancelled(&self, next_step: Option<usize>) -> MigrationError {
        let reason = match next_step.map(|i| &self.request.plan.steps[i]) {
            Some(step) => format!("{CANCELLED} antes de «{}»", step.explanation),
            None => CANCELLED.to_string(),
        };
        self.failure(None, reason)
    }

    fn check_data(&self) -> Result<(), MigrationError> {
        let mut problems: Vec<DataProblem> = Vec::new();
        for check in &self.request.plan.checks {
            self.check_cancelled(None)?;
            let rows = self.conn.query_row(&check.sql, [], |row| row.get(0));
            let rows = rows.map_err(|e| self.failed(None, &e))?;
            problems.extend(MigrationRequest::problem(check, rows));
        }
        if problems.is_empty() {
            Ok(())
        } else {
            Err(MigrationError::Data(problems))
        }
    }

    /// Rows whose foreign keys point nowhere, in the databases the plan modifies.
    fn orphans(&self) -> Result<i64, Error> {
        let mut total = 0;
        for schema in &self.request.plan.databases {
            let sql = format!("PRAGMA {}.foreign_key_check", quote_ident(schema));
            let mut stmt = self.conn.prepare(&sql)?;
            let mut rows = stmt.query([])?;
            while rows.next()?.is_some() {
                total += 1;
            }
        }
        Ok(total)
    }

    /// Orphans that were already there are not the plan's fault, but it must not add any.
    fn check_orphans(&self, before: Result<i64, Error>) -> Result<(), MigrationError> {
        let after = match (&before, self.orphans()) {
            (_, Ok(after)) => after,
            // It could not be checked before either, because of a foreign key without a
            // matching unique key.
            (Err(_), Err(error)) if error.sqlite_error_code() != Some(INTERRUPTED) => return Ok(()),
            (_, Err(error)) => return Err(self.failed(None, &error)),
        };
        let added = after - before.unwrap_or(0);
        if added <= 0 {
            return Ok(());
        }
        let reason = format!("Quedarían filas con claves foráneas sin destino: {added}");
        Err(self.failure(None, reason))
    }

    fn failed(&self, step: Option<usize>, error: &Error) -> MigrationError {
        let text = match error.sqlite_error_code() {
            Some(INTERRUPTED) => CANCELLED.to_string(),
            Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => {
                "Otro programa está usando la base y no la soltó a tiempo".to_string()
            }
            _ => error.to_string(),
        };
        self.failure(step, text)
    }

    fn failure(&self, step: Option<usize>, reason: String) -> MigrationError {
        // SQLite does not always say it with its code, as when it was reading an index again.
        let reason = match self.operation.is_cancelled() {
            true if !reason.starts_with(CANCELLED) => CANCELLED.to_string(),
            _ => reason,
        };
        let explanation = step.map(|i| self.request.plan.steps[i].explanation.as_str());
        let reason = match explanation {
            Some(explanation) => format!("Falló «{explanation}»: {reason}"),
            None => reason,
        };
        MigrationError::Failed {
            step,
            reason,
            state: "Se deshizo todo: el esquema y los datos siguen como estaban".to_string(),
            backups: self.report.backups.clone(),
        }
    }
}

const COMMIT_RETRY: Duration = Duration::from_millis(20);
const CANCELLED: &str = "Cancelado por el usuario";
const INTERRUPTED: ErrorCode = ErrorCode::OperationInterrupted;

fn reason(error: DbError) -> String {
    format!("No se pudo leer el esquema: {error}")
}

fn run_to_end(conn: &Connection, sql: &str) -> Result<(), Error> {
    let mut stmt = conn.prepare(sql)?;
    let mut rows = stmt.query([])?;
    while rows.next()?.is_some() {}
    Ok(())
}

#[cfg(test)]
#[path = "migrator_tests.rs"]
mod tests;
