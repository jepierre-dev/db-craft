use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use dbcraft_core::domain::schema::SchemaModel;
use dbcraft_core::services::{Refresh, SchemaCache};
use dbcraft_core::{DatabaseSession, DbError};

use super::{cancel_all, Sessions, Turn};
use crate::runtime::Epoch;

/// Reads of the whole schema, which use the explorer session.
#[derive(Default)]
pub(super) struct SchemaReads {
    active: HashMap<u64, Arc<Turn>>,
    /// Which of the active ones nobody is waiting for.
    background: Option<u64>,
    /// Cancelled before they had started, since commands run at the same time.
    cancelled: HashSet<u64>,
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

/// What is done with the explorer session while it is held.
trait Reading: Sync {
    type Output: Send;
    /// Nobody is waiting for it, so it gives way to whoever needs the explorer.
    const IN_BACKGROUND: bool;

    fn run(
        &self,
        session: &mut dyn DatabaseSession,
    ) -> impl Future<Output = Result<Self::Output, DbError>> + Send;
}

struct WholeSchema;

impl Reading for WholeSchema {
    type Output = SchemaModel;
    const IN_BACKGROUND: bool = false;

    async fn run(&self, session: &mut dyn DatabaseSession) -> Result<SchemaModel, DbError> {
        session.read_schema().await
    }
}

struct CacheRefresh<'a>(&'a SchemaCache);

impl Reading for CacheRefresh<'_> {
    type Output = (Refresh, Vec<String>);
    const IN_BACKGROUND: bool = true;

    async fn run(&self, session: &mut dyn DatabaseSession) -> Result<Self::Output, DbError> {
        // In this order: it fails if a transaction is open, and the path is not worth asking then.
        let refresh = self.0.refresh(session).await?;
        Ok((refresh, session.search_path().await?))
    }
}

impl Sessions {
    /// Reads the structure of the whole database. `read_id` is only to be able to cancel it.
    pub async fn read_schema(&self, epoch: Epoch, read_id: u64) -> Result<SchemaModel, DbError> {
        let _visit = self.visit().await;
        self.read(epoch, read_id, &WholeSchema).await
    }

    /// Brings `cache` up to date, and tells the search path of a new session. It stops as soon
    /// as somebody needs the explorer, and starts again once they are done. The second time in a
    /// row it waits until the explorer is at rest, or a large schema would never be finished.
    /// Each attempt is cancelled after `longest`.
    pub async fn refresh_schema(
        &self,
        epoch: Epoch,
        read_id: u64,
        cache: &SchemaCache,
        longest: Duration,
    ) -> Result<(Refresh, Vec<String>), DbError> {
        let mut interrupted = 0;
        loop {
            let visits = match interrupted {
                0 | 1 => self.visits.none_ongoing().await,
                _ => self.visits.at_rest().await,
            };
            let reading = CacheRefresh(cache);
            let too_long = async {
                tokio::time::sleep(longest).await;
                self.cancel_schema_read(read_id).await;
                // The read itself tells that it was cancelled.
                std::future::pending().await
            };
            let result = tokio::select! {
                result = self.read(epoch, read_id, &reading) => result,
                result = too_long => result,
            };
            match result {
                Err(DbError::Cancelled) if self.visits.total() != visits => interrupted += 1,
                result => return result,
            }
        }
    }

    async fn read<R: Reading>(
        &self,
        epoch: Epoch,
        read_id: u64,
        reading: &R,
    ) -> Result<R::Output, DbError> {
        let read = Arc::new(Turn::default());
        {
            let mut state = self.state.lock().await;
            state.check(epoch)?;
            if state.schema_reads.cancelled.remove(&read_id) {
                return Err(DbError::Cancelled);
            }
            if R::IN_BACKGROUND && self.visits.are_ongoing() {
                return Err(DbError::Cancelled);
            }
            let reads = &mut state.schema_reads;
            reads.active.insert(read_id, Arc::clone(&read));
            if R::IN_BACKGROUND {
                reads.background = Some(read_id);
            }
        }
        let mut result = self.read_once(epoch, &read, reading).await;
        if let Err(DbError::Connection(_)) = result {
            // Servers drop idle connections.
            result = match self.reopen_explorer(epoch).await {
                Ok(_) => self.read_once(epoch, &read, reading).await,
                Err(err) => Err(err),
            };
        }
        let mut state = self.state.lock().await;
        state.schema_reads.active.remove(&read_id);
        result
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

    async fn read_once<R: Reading>(
        &self,
        epoch: Epoch,
        read: &Turn,
        reading: &R,
    ) -> Result<R::Output, DbError> {
        let session = self.explorer(epoch).await?;
        let mut session = read.take(&session).await?;
        let result = reading.run(session.as_mut()).await;
        read.leave().await?;
        result
    }
}

#[cfg(test)]
#[path = "schema_read_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "give_way_tests.rs"]
mod give_way_tests;
