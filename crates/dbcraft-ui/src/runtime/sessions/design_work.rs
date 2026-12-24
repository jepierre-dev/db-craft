//! Work for the design of a diagram. It goes in a session of its own: it neither runs into a
//! transaction of a console nor makes the explorer wait.

use std::sync::Arc;
use std::time::Duration;

use dbcraft_core::domain::schema::{MigrationError, ObjectId};
use dbcraft_core::services::SchemaCache;
use dbcraft_core::{
    CancelHandle, DatabaseSession, DbError, DbValue, ExecutionOutcome, QueryOptions,
};
use dbcraft_schema::{apply_migration, Migration, MigrationResult};
use tokio::sync::Mutex;
use tokio::time::{sleep, Instant};

use super::{no_connection, Sessions, SharedSession};
use crate::runtime::Epoch;

/// How long one count may take, and all of them together.
#[derive(Clone, Copy)]
pub struct Limits {
    pub one: Duration,
    pub total: Duration,
}

pub const LIMITS: Limits = Limits {
    one: Duration::from_secs(4),
    total: Duration::from_secs(12),
};

/// Asking to stop does nothing if the statement has not started yet.
const INSIST: Duration = Duration::from_millis(200);

const CONTACT_LIMIT: Duration = Duration::from_secs(3);

impl Sessions {
    /// Each `:memory:` connection is another database, so there it has to be the only one.
    async fn session_for_design(&self, epoch: Epoch) -> Result<SharedSession, DbError> {
        let config = {
            let state = self.state.lock().await;
            let config = state.check(epoch)?.clone();
            if config.database.trim() == ":memory:" {
                return state.explorer.clone().ok_or_else(no_connection);
            }
            config
        };
        let session = self.registry.open_session(&config).await?;
        // The user may have disconnected while this one was opening.
        self.state.lock().await.check(epoch)?;
        Ok(Arc::new(Mutex::new(session)))
    }

    /// Answers every question, with `None` for the ones that failed or took too long. Returns
    /// whether the database could be reached.
    pub async fn count(
        &self,
        epoch: Epoch,
        work_id: u64,
        questions: Vec<(ObjectId, Option<String>)>,
        limits: Limits,
        answer: &(dyn Fn(ObjectId, Option<i64>) + Sync),
    ) -> Result<(), DbError> {
        // Without a connection, what comes next says so.
        let _visit = self.visit(epoch).await;
        let mut left = questions.into_iter();
        let mut contact = Err(DbError::Cancelled);
        if let Ok(work) = self.register(epoch, work_id).await {
            let opened = self.session_for_design(epoch).await;
            if let Ok(session) = &opened {
                let until = Instant::now() + limits.total;
                let locked = tokio::select! {
                    session = work.take(session) => session.ok(),
                    () = sleep(limits.one) => None,
                };
                if let Some(mut session) = locked {
                    let cancel = session.cancel_handle();
                    for (object, sql) in left.by_ref() {
                        let limit = limits.one.min(until.duration_since(Instant::now()));
                        let count = match sql {
                            Some(sql) if !limit.is_zero() => {
                                count_one(session.as_mut(), cancel.as_ref(), &sql, limit).await
                            }
                            _ => None,
                        };
                        answer(object, count);
                    }
                    // Stopping it only leaves without an answer what had none yet.
                    let _ = work.leave().await;
                }
            }
            contact = opened.map(|_| ());
            self.forget_work(work_id).await;
        }
        left.for_each(|(object, _)| answer(object, None));
        contact
    }

    /// Tries once. Next to the result goes whether the database can still be reached, which the
    /// errors of a migration do not tell.
    pub async fn apply_design(
        &self,
        epoch: Epoch,
        work_id: u64,
        migration: &Migration,
        confirmed: &[ObjectId],
    ) -> (Result<MigrationResult, MigrationError>, Result<(), DbError>) {
        // Until what was in memory is forgotten: the next read has to be from after this.
        // Without a connection, what comes next says so.
        let _visit = self.visit(epoch).await;
        let work = match self.register(epoch, work_id).await {
            Ok(work) => work,
            Err(error) => return (Err(refusal(&error)), Err(error)),
        };
        let done = async {
            let session = self.session_for_design(epoch).await?;
            let mut session = work.take(&session).await?;
            let result = apply_migration(session.as_mut(), migration, confirmed).await;
            // What has been done is done, even if the connection was closed meanwhile.
            let _ = work.leave().await;
            let contact = contact_after(session.as_mut(), &result).await;
            Ok((result, contact))
        }
        .await;
        let (result, contact) = done.unwrap_or_else(|error| (Err(refusal(&error)), Err(error)));
        self.forget_work(work_id).await;
        // What was in memory is from before, and showing it even for a moment would confuse.
        if !matches!(result, Err(MigrationError::Rejected(_))) {
            if let Ok(cache) = self.cache_of(epoch).await {
                cache.clear();
            }
        }
        (result, contact)
    }

    pub(super) async fn cache_of(&self, epoch: Epoch) -> Result<Arc<SchemaCache>, DbError> {
        let state = self.state.lock().await;
        state.check(epoch).map(|_| Arc::clone(&state.schema))
    }

    /// The work says on its own how it ended.
    pub async fn interrupt_design(&self, work_id: u64) {
        let work = {
            let mut state = self.state.lock().await;
            let work = state.schema_reads.active.get(&work_id).cloned();
            if work.is_none() {
                state.schema_reads.cancelled.insert(work_id);
            }
            work
        };
        if let Some(work) = work {
            if let Err(err) = work.interrupt().await {
                tracing::warn!("no se pudo interrumpir el cambio de esquema: {err}");
            }
        }
    }

    async fn forget_work(&self, work_id: u64) {
        let mut state = self.state.lock().await;
        state.schema_reads.active.remove(&work_id);
    }
}

fn refusal(error: &DbError) -> MigrationError {
    MigrationError::Rejected(match error {
        DbError::Cancelled => "se canceló antes de empezar".to_string(),
        other => other.to_string(),
    })
}

/// Asks something harmless after a failure that may be a lost connection. The plan is not tried
/// again.
async fn contact_after(
    session: &mut dyn DatabaseSession,
    result: &Result<MigrationResult, MigrationError>,
) -> Result<(), DbError> {
    let is_doubtful = |error: &MigrationError| {
        let may_be = matches!(
            error,
            MigrationError::Failed { .. } | MigrationError::Rejected(_)
        );
        may_be && !error.is_in_use()
    };
    match result {
        Err(error) if is_doubtful(error) => {
            let asking = tokio::time::timeout(CONTACT_LIMIT, session.schema_version());
            // Taking long says nothing.
            asking
                .await
                .map_or(Err(DbError::Cancelled), |answer| answer.map(|_| ()))
        }
        _ => Ok(()),
    }
}

async fn count_one(
    session: &mut dyn DatabaseSession,
    cancel: &dyn CancelHandle,
    sql: &str,
    limit: Duration,
) -> Option<i64> {
    // One row and nothing left open: `keep_open` is only for results that somebody is reading.
    let options = QueryOptions {
        max_rows: 1,
        keep_open: None,
        ..QueryOptions::default()
    };
    let running = session.execute(sql, options);
    tokio::pin!(running);
    let mut wait = limit;
    let mut in_time = true;
    // The session is not free until the engine lets go of the question.
    let outcome = loop {
        tokio::select! {
            outcome = &mut running => break outcome,
            () = sleep(wait) => {
                in_time = false;
                wait = INSIST;
                if let Err(err) = cancel.cancel().await {
                    tracing::warn!("no se pudo parar un recuento: {err}");
                }
            }
        }
    };
    match outcome {
        Ok(ExecutionOutcome::Rows(rows)) if in_time => match rows.rows.value(0, 0)? {
            DbValue::Int(count) => Some(count),
            DbValue::Decimal(text) => text.parse().ok(),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
#[path = "design_work_tests.rs"]
mod tests;
