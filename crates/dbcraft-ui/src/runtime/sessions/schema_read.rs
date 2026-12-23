use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use dbcraft_core::domain::schema::SchemaModel;
use dbcraft_core::DbError;

use super::{cancel_all, Sessions, Turn};
use crate::runtime::Epoch;

/// Reads of the whole schema, which use the explorer session.
#[derive(Default)]
pub(super) struct SchemaReads {
    active: HashMap<u64, Arc<Turn>>,
    /// Cancelled before they had started, since commands run at the same time.
    cancelled: HashSet<u64>,
}

impl SchemaReads {
    /// The connection is going away: nobody is waiting for these any more.
    pub(super) fn cancel_all(&mut self) {
        cancel_all(self.active.drain().map(|(_, read)| read));
    }
}

impl Sessions {
    /// Reads the structure of the whole database. `read_id` is only to be able to cancel it.
    pub async fn read_schema(&self, epoch: Epoch, read_id: u64) -> Result<SchemaModel, DbError> {
        let read = Arc::new(Turn::default());
        {
            let mut state = self.state.lock().await;
            state.check(epoch)?;
            if state.schema_reads.cancelled.remove(&read_id) {
                return Err(DbError::Cancelled);
            }
            let active = &mut state.schema_reads.active;
            active.insert(read_id, Arc::clone(&read));
        }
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

    async fn read_once(&self, epoch: Epoch, read: &Turn) -> Result<SchemaModel, DbError> {
        let session = self.explorer(epoch).await?;
        let mut session = read.take(&session).await?;
        let result = session.read_schema().await;
        read.leave().await?;
        result
    }
}

#[cfg(test)]
#[path = "schema_read_tests.rs"]
mod tests;
