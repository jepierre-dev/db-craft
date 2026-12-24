use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use dbcraft_core::domain::schema::SchemaModel;
use dbcraft_core::services::{CachedSchema, Refresh, SchemaCache};
use dbcraft_core::{DatabaseSession, DbError, TxState};

use super::{cancel_all, Sessions, Turn};
use crate::runtime::Epoch;

/// Reads of the whole schema, which use the explorer session, and what a design does.
#[derive(Default)]
pub(super) struct SchemaReads {
    pub(super) active: HashMap<u64, Arc<Turn>>,
    /// Which of the active ones nobody is waiting for.
    background: Option<u64>,
    /// Cancelled before they had started, since commands run at the same time.
    pub(super) cancelled: HashSet<u64>,
}

impl SchemaReads {
    /// The connection is going away: nobody is waiting for these any more.
    pub(super) fn cancel_all(&mut self) {
        cancel_all(self.active.drain().map(|(_, read)| read));
    }

    /// Somebody needs the explorer now. The read starts again later.
    pub(super) fn give_way(&mut self) {
        let read = self.background.and_then(|id| self.active.remove(&id));
        cancel_all(read);
    }
}

/// What is asked of the only copy of the schema, with the explorer session held.
trait Reading: Sync {
    type Output: Send;
    /// Nobody is waiting for it, so it gives way to whoever needs the explorer.
    const IN_BACKGROUND: bool;

    fn run(
        cache: &SchemaCache,
        session: &mut dyn DatabaseSession,
    ) -> impl Future<Output = Result<Self::Output, DbError>> + Send;
}

/// For somebody who needs it as it is now.
struct Whole;

impl Reading for Whole {
    type Output = Arc<SchemaModel>;
    const IN_BACKGROUND: bool = false;

    async fn run(
        cache: &SchemaCache,
        session: &mut dyn DatabaseSession,
    ) -> Result<Arc<SchemaModel>, DbError> {
        // In memory the consoles share this session: what nobody has confirmed yet is seen, but
        // not remembered.
        if session.tx_state() == TxState::Idle {
            match cache.refresh(session).await? {
                Refresh::Unchanged(kept) | Refresh::Updated(kept) => return Ok(kept.model),
                Refresh::TooLarge(model) => return Ok(model),
                Refresh::InProgress => {}
            }
        }
        session.read_schema().await.map(Arc::new)
    }
}

/// To have it ready, with the search path of a new session.
struct UpToDate;

impl Reading for UpToDate {
    type Output = (Refresh, Vec<String>);
    const IN_BACKGROUND: bool = true;

    async fn run(
        cache: &SchemaCache,
        session: &mut dyn DatabaseSession,
    ) -> Result<Self::Output, DbError> {
        // In this order: it fails if a transaction is open, and the path is not worth asking then.
        let refresh = cache.refresh(session).await?;
        Ok((refresh, session.search_path().await?))
    }
}

impl Sessions {
    /// The last structure read through this connection, without asking the database.
    pub async fn kept_schema(&self, epoch: Epoch) -> Option<CachedSchema> {
        self.cache_of(epoch).await.ok()?.get()
    }

    /// The structure of the whole database, which is only read if it has changed. `read_id` is
    /// only to be able to cancel it.
    pub async fn read_schema(
        &self,
        epoch: Epoch,
        read_id: u64,
    ) -> Result<Arc<SchemaModel>, DbError> {
        let _visit = self.visit(epoch).await?;
        self.read::<Whole>(epoch, read_id).await
    }

    /// Brings the kept schema up to date, and tells the search path of a new session. It stops as soon
    /// as somebody needs the explorer, and starts again once they are done. The second time in a
    /// row it waits until the explorer is at rest, or a large schema would never be finished.
    /// Each attempt is cancelled after `longest`.
    pub async fn refresh_schema(
        &self,
        epoch: Epoch,
        read_id: u64,
        longest: Duration,
    ) -> Result<(Refresh, Vec<String>), DbError> {
        let visits = {
            let state = self.state.lock().await;
            state.check(epoch)?;
            Arc::clone(&state.visits)
        };
        let mut interrupted = 0;
        loop {
            let quiet = async {
                Ok(match interrupted {
                    0 | 1 => visits.none_ongoing().await,
                    _ => visits.at_rest().await,
                })
            };
            let seen = visits.while_open(quiet).await?;
            let too_long = async {
                tokio::time::sleep(longest).await;
                self.cancel_schema_read(read_id).await;
                // The read itself tells that it was cancelled.
                std::future::pending().await
            };
            let result = tokio::select! {
                result = self.read::<UpToDate>(epoch, read_id) => result,
                result = too_long => result,
            };
            match result {
                Err(DbError::Cancelled) if visits.total() != seen => interrupted += 1,
                result => return result,
            }
        }
    }

    async fn read<R: Reading>(&self, epoch: Epoch, read_id: u64) -> Result<R::Output, DbError> {
        let read = self.register_as(epoch, read_id, R::IN_BACKGROUND).await?;
        let mut result = self.read_once::<R>(epoch, &read).await;
        if let Err(DbError::Connection(_)) = result {
            // Servers drop idle connections.
            let reopened = if R::IN_BACKGROUND {
                self.reopen_explorer_in_background(epoch).await
            } else {
                self.reopen_explorer(epoch).await
            };
            result = match reopened {
                Ok(_) => self.read_once::<R>(epoch, &read).await,
                Err(err) => Err(err),
            };
        }
        let mut state = self.state.lock().await;
        state.schema_reads.active.remove(&read_id);
        result
    }

    /// Announces something that somebody is waiting for, which from here on can be cancelled.
    pub(super) async fn register(&self, epoch: Epoch, id: u64) -> Result<Arc<Turn>, DbError> {
        self.register_as(epoch, id, false).await
    }

    async fn register_as(
        &self,
        epoch: Epoch,
        id: u64,
        in_background: bool,
    ) -> Result<Arc<Turn>, DbError> {
        let mut state = self.state.lock().await;
        state.check(epoch)?;
        if state.schema_reads.cancelled.remove(&id) {
            return Err(DbError::Cancelled);
        }
        if in_background {
            if state.visits.are_ongoing() {
                return Err(DbError::Cancelled);
            }
            state.schema_reads.background = Some(id);
        }
        let turn = Arc::new(Turn::default());
        state.schema_reads.active.insert(id, Arc::clone(&turn));
        Ok(turn)
    }

    pub async fn cancel_schema_read(&self, read_id: u64) {
        let read = {
            let mut state = self.state.lock().await;
            let read = state.schema_reads.active.remove(&read_id);
            if read.is_none() {
                state.schema_reads.cancelled.insert(read_id);
            }
            read
        };
        if let Some(read) = read {
            if let Err(err) = read.cancel().await {
                tracing::warn!("no se pudo cancelar la lectura del esquema: {err}");
            }
        }
    }

    async fn read_once<R: Reading>(&self, epoch: Epoch, read: &Turn) -> Result<R::Output, DbError> {
        let cache = self.cache_of(epoch).await?;
        let session = self.explorer(epoch).await?;
        let mut session = read.take(&session).await?;
        let result = R::run(&cache, session.as_mut()).await;
        read.leave().await?;
        result
    }
}

#[cfg(test)]
#[path = "schema_read_tests.rs"]
pub(super) mod tests;

#[cfg(test)]
#[path = "give_way_tests.rs"]
mod give_way_tests;
