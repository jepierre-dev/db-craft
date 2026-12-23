use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use dbcraft_core::domain::schema::SchemaModel;
use dbcraft_core::services::{CachedSchema, Refresh, SchemaCache};
use dbcraft_core::{DatabaseSession, DbError, TxState};

use super::{cancel_all, Sessions, Turn};
use crate::runtime::Epoch;

/// Reads of the whole schema, which use the explorer session.
#[derive(Default)]
pub(super) struct SchemaReads {
    pub(super) active: HashMap<u64, Arc<Turn>>,
    /// Cancelled before they had started, since commands run at the same time.
    pub(super) cancelled: HashSet<u64>,
}

impl SchemaReads {
    /// The connection is going away: nobody is waiting for these any more.
    pub(super) fn cancel_all(&mut self) {
        cancel_all(self.active.drain().map(|(_, read)| read));
    }
}

impl Sessions {
    /// The last structure read through this connection, without asking the database.
    pub async fn kept_schema(&self, epoch: Epoch) -> Option<CachedSchema> {
        let state = self.state.lock().await;
        state.check(epoch).ok()?;
        state.schema.get()
    }

    /// The structure of the whole database, which is only read if it has changed. `read_id` is
    /// only to be able to cancel it.
    pub async fn read_schema(
        &self,
        epoch: Epoch,
        read_id: u64,
    ) -> Result<Arc<SchemaModel>, DbError> {
        let read = self.register(epoch, read_id).await?;
        let mut result = self.read_once(epoch, &read).await;
        if let Err(DbError::Connection(_)) = result {
            // Servers drop idle connections.
            result = match self.reopen_explorer(epoch).await {
                Ok(_) => self.read_once(epoch, &read).await,
                Err(err) => Err(err),
            };
        }
        let mut state = self.state.lock().await;
        state.schema_reads.active.remove(&read_id);
        result
    }

    pub(super) async fn register(&self, epoch: Epoch, id: u64) -> Result<Arc<Turn>, DbError> {
        let mut state = self.state.lock().await;
        state.check(epoch)?;
        if state.schema_reads.cancelled.remove(&id) {
            return Err(DbError::Cancelled);
        }
        let read = Arc::new(Turn::default());
        let active = &mut state.schema_reads.active;
        active.insert(id, Arc::clone(&read));
        Ok(read)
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

    async fn read_once(&self, epoch: Epoch, read: &Turn) -> Result<Arc<SchemaModel>, DbError> {
        let cache = self.cache_of(epoch).await?;
        let session = self.explorer(epoch).await?;
        let mut session = read.take(&session).await?;
        let result = read_through(&cache, session.as_mut()).await;
        read.leave().await?;
        result
    }
}

async fn read_through(
    cache: &SchemaCache,
    session: &mut dyn DatabaseSession,
) -> Result<Arc<SchemaModel>, DbError> {
    // In memory the consoles share this session: what nobody has confirmed yet is seen, but not
    // remembered.
    if session.tx_state() == TxState::Idle {
        match cache.refresh(session).await? {
            Refresh::Unchanged(kept) | Refresh::Updated(kept) => return Ok(kept.model),
            Refresh::TooLarge(model) => return Ok(model),
            Refresh::InProgress => {}
        }
    }
    session.read_schema().await.map(Arc::new)
}

#[cfg(test)]
#[path = "schema_read_tests.rs"]
pub(super) mod tests;
