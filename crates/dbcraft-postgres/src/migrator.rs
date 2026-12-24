use dbcraft_core::domain::schema::{MigrationError, MigrationReport, MigrationRequest, StepPhase};
use dbcraft_core::services::MigrationGuard;
use tokio_postgres::error::SqlState;
use tokio_postgres::{Client, Error, IsolationLevel, Transaction};

use crate::catalog_race::{changing, ReadError};
use crate::doubt::may_be_done;
use crate::driver::map_pg_err;
use crate::schema_reader::read_inside;

/// First version with `pg_input_is_valid`.
const INPUT_CHECK_VERSION: i32 = 160_000;
const INPUT_CHECK: &str = "pg_input_is_valid(";
/// First version that adds values to an enum inside a transaction. It still cannot use them there.
const ENUM_IN_TRANSACTION_VERSION: i32 = 120_000;

/// Runs an approved plan: what has to go first, the transaction, and what cannot be in it.
/// Dropping the future halfway undoes the transaction.
pub(crate) async fn apply(
    client: &mut Client,
    guard: &MigrationGuard,
    request: &MigrationRequest,
) -> Result<MigrationReport, MigrationError> {
    let mut run = Run {
        guard,
        request,
        report: MigrationReport::default(),
        done_outside: Vec::new(),
        version: 0,
    };
    let version = client
        .query_one("SELECT current_setting('server_version_num')::int", &[])
        .await
        .map_err(|e| run.failed(None, e))?;
    run.version = version.get(0);

    let has = |phase| request.plan.steps_in(phase).next().is_some();
    if has(StepPhase::BeforeTransaction) {
        // These steps cannot be undone, so everything has to be right before the first one.
        let tx = run.begin(client).await?;
        run.verify(&tx).await?;
        tx.rollback().await.map_err(|e| run.failed(None, e))?;
        run.outside(client, StepPhase::BeforeTransaction).await?;
    }
    if has(StepPhase::Transaction) || !has(StepPhase::BeforeTransaction) {
        let tx = run.begin(client).await?;
        run.verify(&tx).await?;
        for (i, step) in request.plan.steps_in(StepPhase::Transaction) {
            let result = tx.batch_execute(&step.sql).await;
            result.map_err(|e| run.failed(Some(i), e))?;
        }
        run.still_allowed()?;
        tx.commit().await.map_err(|e| run.final_failed(None, e))?;
        let steps = request.plan.steps_in(StepPhase::Transaction);
        run.done_outside
            .extend(steps.map(|(_, step)| step.explanation.clone()));
    }
    run.outside(client, StepPhase::AfterTransaction).await?;
    Ok(run.report)
}

struct Run<'a> {
    guard: &'a MigrationGuard,
    request: &'a MigrationRequest,
    report: MigrationReport,
    /// What is already final, whatever happens next.
    done_outside: Vec<String>,
    version: i32,
}

impl Run<'_> {
    async fn begin<'c>(&self, client: &'c mut Client) -> Result<Transaction<'c>, MigrationError> {
        // Each statement has to see what others committed while it waited for its locks.
        let tx = client
            .build_transaction()
            .isolation_level(IsolationLevel::ReadCommitted)
            .read_only(false)
            .start()
            .await
            .map_err(|e| self.failed(None, e))?;
        for sql in &self.request.plan.opening {
            tx.batch_execute(sql).await.map_err(|e| {
                let is_gone = [
                    SqlState::UNDEFINED_TABLE,
                    SqlState::INVALID_SCHEMA_NAME,
                    SqlState::WRONG_OBJECT_TYPE,
                ];
                match e.code() {
                    Some(code) if is_gone.contains(code) && self.done_outside.is_empty() => {
                        MigrationError::Conflict(vec![map_pg_err(e).to_string()])
                    }
                    _ => self.failed(None, e),
                }
            })?;
        }
        Ok(tx)
    }

    /// With the tables already locked, confirms that the database is the expected one and that
    /// its rows allow the change.
    async fn verify(&mut self, tx: &Transaction<'_>) -> Result<(), MigrationError> {
        let current = read_inside(tx.client()).await;
        let mut current = current.map_err(|error| match error {
            // As far as anyone can tell, it is no longer the schema of the plan.
            ReadError::Changing(detail) if self.done_outside.is_empty() => {
                MigrationError::Conflict(vec![changing(&detail)])
            }
            ReadError::Changing(detail) => self.failure(None, changing(&detail)),
            ReadError::Other(error) => self.failed(None, error),
        })?;
        if !self.done_outside.is_empty() {
            // The values added before the transaction are already there.
            current.enums.clone_from(&self.request.expected.enums);
        }
        self.request.check_unchanged(&current).map_err(|error| {
            if self.done_outside.is_empty() {
                error
            } else {
                self.failure(None, error.to_string())
            }
        })?;

        let mut problems = Vec::new();
        for check in &self.request.plan.checks {
            if self.version < INPUT_CHECK_VERSION && check.sql.contains(INPUT_CHECK) {
                let what = check.message.replace(": {n}", "");
                let note = format!("PostgreSQL anterior a 16: no se comprobó si hay {what}");
                if !self.report.notes.contains(&note) {
                    self.report.notes.push(note);
                }
                continue;
            }
            let row = tx.query_one(&check.sql, &[]).await;
            let row = row.map_err(|e| self.failed(None, e))?;
            problems.extend(MigrationRequest::problem(check, row.get(0)));
        }
        match problems.is_empty() {
            true => Ok(()),
            false if self.done_outside.is_empty() => Err(MigrationError::Data(problems)),
            false => {
                let reason = MigrationError::Data(problems).to_string();
                Err(self.failure(None, reason))
            }
        }
    }

    /// The connection may have become production, or read-only, while the plan was running.
    fn still_allowed(&self) -> Result<(), MigrationError> {
        let allowed = self.guard.allow_changes();
        allowed.map_err(|reason| self.failure(None, reason))
    }

    /// What cannot go with the rest. A step waits for its own locks, and only inside a
    /// transaction can it be asked again after that wait: `CREATE INDEX CONCURRENTLY` does not
    /// admit one, so there the last moment to stop is before it starts.
    async fn outside(
        &mut self,
        client: &mut Client,
        phase: StepPhase,
    ) -> Result<(), MigrationError> {
        let request = self.request;
        for (i, step) in request.plan.steps_in(phase) {
            self.still_allowed()?;
            let adds_value = phase == StepPhase::BeforeTransaction;
            if adds_value && self.version >= ENUM_IN_TRANSACTION_VERSION {
                let failed = |e| self.failed(Some(i), e);
                let tx = client.transaction().await.map_err(failed)?;
                let timeout = request.plan.options.lock_timeout_ms;
                let timeout = format!("SET LOCAL lock_timeout = '{timeout}ms'");
                tx.batch_execute(&timeout).await.map_err(failed)?;
                tx.batch_execute(&step.sql).await.map_err(failed)?;
                self.still_allowed()?;
                let result = tx.commit().await;
                result.map_err(|e| self.final_failed(Some(i), e))?;
            } else {
                let result = client.batch_execute(&step.sql).await;
                result.map_err(|e| self.final_failed(Some(i), e))?;
            }
            self.done_outside.push(step.explanation.clone());
        }
        Ok(())
    }

    fn failed(&self, step: Option<usize>, error: Error) -> MigrationError {
        let is_timeout = error.code() == Some(&SqlState::LOCK_NOT_AVAILABLE);
        let reason = if is_timeout {
            format!(
                "Otra sesión está usando una de las tablas y no la soltó en {} ms",
                self.request.plan.options.lock_timeout_ms
            )
        } else {
            map_pg_err(error).to_string()
        };
        self.failure(step, reason)
    }

    /// The same for what cannot be undone: a step outside the transaction, or its `COMMIT`.
    /// Without an answer from the server there is no way to know whether it was done.
    fn final_failed(&self, step: Option<usize>, error: Error) -> MigrationError {
        if !may_be_done(&error) {
            return self.failed(step, error);
        }
        let done = match &self.done_outside[..] {
            [] => String::new(),
            done => format!("Queda aplicado: {}. ", done.join("; ")),
        };
        let unknown = match step {
            Some(_) => "ese paso puede estar aplicado o no, y los siguientes no se hicieron",
            None => "los cambios de la transacción pueden estar todos aplicados o ninguno",
        };
        MigrationError::Failed {
            step,
            reason: self.reason(step, map_pg_err(error).to_string()),
            state: format!(
                "{done}{}: {unknown}. No se ha repetido nada. Vuelve a leer la base para ver \
                 cómo quedó",
                MigrationError::NO_ANSWER
            ),
            backups: Vec::new(),
        }
    }

    fn reason(&self, step: Option<usize>, reason: String) -> String {
        match step.map(|i| &self.request.plan.steps[i]) {
            Some(step) => format!("Falló «{}»: {reason}", step.explanation),
            None => reason,
        }
    }

    fn failure(&self, step: Option<usize>, reason: String) -> MigrationError {
        let step_failed = step.map(|i| &self.request.plan.steps[i]);
        let reason = self.reason(step, reason);
        let mut state = if self.done_outside.is_empty() {
            "No se cambió nada: el esquema y los datos siguen como estaban".to_string()
        } else {
            format!(
                "Queda aplicado: {}. El resto no se aplicó",
                self.done_outside.join("; ")
            )
        };
        if step_failed.is_some_and(|step| step.phase == StepPhase::AfterTransaction) {
            state.push_str(
                ". Puede haber quedado un índice inválido con ese nombre: elimínalo con DROP \
                 INDEX antes de volver a intentarlo",
            );
        }
        MigrationError::Failed {
            step,
            reason,
            state,
            backups: Vec::new(),
        }
    }
}
