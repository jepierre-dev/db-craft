use std::sync::Arc;
use std::time::Duration;

use dbcraft_complete::{complete_known, Completions, IndexSlot, Request, Statements};
use dbcraft_core::services::Refresh;
use dbcraft_core::DbError;
use tokio::sync::watch;

use crate::runtime::sessions::Sessions;
use crate::runtime::worker::Emitter;
use crate::runtime::{AppEvent, Epoch};
use crate::state::SchemaNews;

/// Prudent for a database in use: from here on it is not worth it.
const LONGEST_REFRESH: Duration = Duration::from_secs(30);

/// A text to complete. Only the last one asked for matters.
#[derive(Clone)]
pub struct CompletionJob {
    pub id: u64,
    pub sql: String,
    pub cursor: usize,
    pub search_path: Vec<String>,
    pub index: Arc<IndexSlot>,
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
    complete_known(&job.index.get(), &request, known)
}

/// Brings the schema of the connection up to date, with its index.
pub(super) async fn refresh(
    sessions: &Sessions,
    epoch: Epoch,
    read_id: u64,
    index: Arc<IndexSlot>,
    out: &Emitter,
) {
    let result = sessions
        .refresh_schema(epoch, read_id, LONGEST_REFRESH)
        .await;
    // It may be the first to notice a cut. Failing to open one more session is not that.
    if matches!(result, Ok(_) | Err(DbError::Ssh(_))) {
        out.reached(epoch, &result);
    }
    let (news, search_path) = match result {
        Ok((refresh, path)) => (update_index(refresh, index).await, Some(path)),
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

async fn update_index(refresh: Refresh, index: Arc<IndexSlot>) -> SchemaNews {
    match refresh {
        // Nothing new for the cache may still be new here: the diagram reads through it too, and
        // a refresh that is interrupted when it had just finished leaves its schema there.
        Refresh::Updated(cached) | Refresh::Unchanged(cached) => {
            let versioned = cached.has_version();
            let updated = !Arc::ptr_eq(index.get().model(), &cached.model);
            let build = move || index.update(&cached.model);
            match tokio::task::spawn_blocking(build).await {
                Ok(()) => SchemaNews::Confirmed { updated, versioned },
                Err(err) => SchemaNews::Failed(format!("error interno: {err}")),
            }
        }
        Refresh::TooLarge(model) => {
            tokio::task::spawn_blocking(move || drop(model));
            SchemaNews::TooLarge
        }
        Refresh::InProgress => SchemaNews::Busy,
    }
}

#[cfg(test)]
mod tests {
    use dbcraft_core::services::SchemaCache;
    use dbcraft_core::{ConnectionConfig, DatabaseDriver, EngineKind, QueryOptions};
    use dbcraft_sqlite::SqliteDriver;

    use super::*;

    #[test]
    fn a_schema_whose_refresh_was_interrupted_at_the_end_is_not_missed() {
        let runtime = tokio::runtime::Builder::new_current_thread().build();
        runtime.unwrap().block_on(async {
            let config = ConnectionConfig::sqlite_memory("prueba");
            let mut session = SqliteDriver::new().open_session(&config).await.unwrap();
            let sql = "CREATE TABLE orders (id INTEGER)";
            let done = session.execute(sql, QueryOptions::default()).await;
            assert!(done.is_ok());
            let (cache, index) = (SchemaCache::default(), IndexSlot::new(EngineKind::Sqlite));
            let index = Arc::new(index);
            // Its answer is lost.
            let lost = cache.refresh(session.as_mut()).await;
            assert!(matches!(lost, Ok(Refresh::Updated(_))));

            for updated in [true, false] {
                let refresh = cache.refresh(session.as_mut()).await.unwrap();
                assert!(matches!(refresh, Refresh::Unchanged(_)));
                let news = update_index(refresh, Arc::clone(&index)).await;
                let versioned = true;
                assert_eq!(news, SchemaNews::Confirmed { updated, versioned });
                assert_eq!(index.get().model().tables.len(), 1);
            }
        });
    }
}
