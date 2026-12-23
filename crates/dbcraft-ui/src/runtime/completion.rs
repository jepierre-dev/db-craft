use std::sync::Arc;
use std::time::Duration;

use dbcraft_complete::{complete_known, Completions, Request, Statements};
use dbcraft_core::services::Refresh;
use dbcraft_core::DbError;
use tokio::sync::watch;

use crate::runtime::sessions::Sessions;
use crate::runtime::worker::Emitter;
use crate::runtime::{AppEvent, Epoch};
use crate::state::{ConnectionSchema, SchemaNews};

/// It shares the session with the explorer, which cannot be left waiting for long.
const LONGEST_REFRESH: Duration = Duration::from_secs(30);

/// A text to complete. Only the last one asked for matters.
#[derive(Clone)]
pub struct CompletionJob {
    pub id: u64,
    pub sql: String,
    pub cursor: usize,
    pub search_path: Vec<String>,
    pub schema: Arc<ConnectionSchema>,
}

pub(super) type JobSender = watch::Sender<Option<CompletionJob>>;

/// Answers one job at a time. Those that arrive meanwhile replace each other, so however fast
/// somebody types there is never more than one waiting.
pub(super) fn attend(runtime: &tokio::runtime::Runtime, out: Emitter) -> JobSender {
    let (sender, mut jobs) = watch::channel::<Option<CompletionJob>>(None);
    runtime.spawn(async move {
        let mut known = Statements::default();
        while jobs.changed().await.is_ok() {
            let Some(job) = jobs.borrow_and_update().clone() else {
                continue;
            };
            let id = job.id;
            let work = tokio::task::spawn_blocking(move || {
                let found = answer(&job, &mut known);
                (found, known)
            });
            // The interface may be holding a key until this arrives, so it always does.
            let found;
            (found, known) = work.await.unwrap_or_default();
            out.emit(AppEvent::CompletionReady { id, found });
        }
    });
    sender
}

fn answer(job: &CompletionJob, known: &mut Statements) -> Completions {
    let request = Request {
        search_path: &job.search_path,
        ..Request::new(&job.sql, job.cursor)
    };
    complete_known(&job.schema.slot.get(), &request, known)
}

/// Brings the schema of the connection up to date, with its index.
pub(super) async fn refresh(
    sessions: &Arc<Sessions>,
    epoch: Epoch,
    read_id: u64,
    schema: Arc<ConnectionSchema>,
    out: &Emitter,
) {
    let limit = {
        let sessions = Arc::clone(sessions);
        tokio::spawn(async move {
            tokio::time::sleep(LONGEST_REFRESH).await;
            sessions.cancel_schema_read(read_id).await;
        })
    };
    let result = sessions.refresh_schema(epoch, read_id, &schema.cache).await;
    limit.abort();
    let (news, search_path) = match result {
        Ok((refresh, path)) => (update_index(refresh, schema).await, Some(path)),
        Err(DbError::UnsupportedOperation(_)) => (SchemaNews::Busy, None),
        Err(DbError::Cancelled) => {
            let seconds = LONGEST_REFRESH.as_secs();
            let text = format!("la lectura se detuvo a los {seconds} segundos");
            (SchemaNews::Failed(text), None)
        }
        Err(err) => (SchemaNews::Failed(err.to_string()), None),
    };
    out.emit(AppEvent::SchemaRefreshed {
        epoch,
        read_id,
        news,
        search_path,
    });
}

async fn update_index(refresh: Refresh, schema: Arc<ConnectionSchema>) -> SchemaNews {
    match refresh {
        Refresh::Updated(cached) => {
            let versioned = cached.has_version();
            let build = move || schema.slot.update(&cached.model);
            match tokio::task::spawn_blocking(build).await {
                Ok(()) => SchemaNews::Confirmed {
                    updated: true,
                    versioned,
                },
                Err(err) => SchemaNews::Failed(format!("error interno: {err}")),
            }
        }
        Refresh::Unchanged(cached) => SchemaNews::Confirmed {
            updated: false,
            versioned: cached.has_version(),
        },
        Refresh::TooLarge(model) => {
            tokio::task::spawn_blocking(move || drop(model));
            SchemaNews::TooLarge
        }
        Refresh::InProgress => SchemaNews::Busy,
    }
}
