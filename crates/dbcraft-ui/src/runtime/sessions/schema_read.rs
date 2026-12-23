use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use dbcraft_core::domain::schema::SchemaModel;
use dbcraft_core::DbError;
use tokio::sync::{Mutex, Notify};

use super::{no_connection, Cancel, Sessions};
use crate::runtime::Epoch;

/// Reads of the whole schema. They use the explorer session, so they are cancelled only while
/// they hold it: at any other moment the same handle would stop somebody else's query.
#[derive(Default)]
pub(super) struct SchemaReads {
    pub(super) active: HashMap<u64, Arc<Read>>,
    /// Cancelled before they had started, since commands run at the same time.
    pub(super) cancelled: HashSet<u64>,
}

#[derive(Default)]
pub(super) struct Read {
    pub(super) stop: Notify,
    phase: Mutex<Phase>,
}

#[derive(Default)]
enum Phase {
    #[default]
    Waiting,
    Reading(Cancel),
    Over,
}

impl Read {
    /// Takes note that the session is busy with this. False if it was cancelled before.
    pub(super) async fn begin(&self, cancel: Cancel) -> bool {
        let mut phase = self.phase.lock().await;
        if let Phase::Over = *phase {
            return false;
        }
        *phase = Phase::Reading(cancel);
        true
    }

    pub(super) async fn end(&self) {
        *self.phase.lock().await = Phase::Over;
    }

    /// Asks the engine to stop and lets it say how it ended. It can be asked again: between two
    /// statements there is nothing to interrupt.
    pub(super) async fn interrupt(&self) {
        let mut phase = self.phase.lock().await;
        match &*phase {
            Phase::Reading(cancel) => {
                if let Err(err) = cancel.cancel().await {
                    tracing::warn!("no se pudo interrumpir el cambio de esquema: {err}");
                }
            }
            Phase::Waiting | Phase::Over => {
                *phase = Phase::Over;
                self.stop.notify_one();
            }
        }
    }

    /// Keeps the phase locked until the engine has been told, and the reader needs it to let go
    /// of the session. So whatever comes next on that session is safe.
    async fn cancel(&self) {
        let mut phase = self.phase.lock().await;
        if let Phase::Reading(cancel) = &*phase {
            if let Err(err) = cancel.cancel().await {
                tracing::warn!("no se pudo cancelar la lectura del esquema: {err}");
            }
        }
        *phase = Phase::Over;
        self.stop.notify_one();
    }
}

impl SchemaReads {
    /// The connection is going away: nobody is waiting for these any more.
    pub(super) fn cancel_all(&mut self) {
        for (_, read) in self.active.drain() {
            tokio::spawn(async move { read.cancel().await });
        }
    }
}

impl Sessions {
    /// Reads the structure of the whole database. `read_id` is only to be able to cancel it.
    pub async fn read_schema(&self, epoch: Epoch, read_id: u64) -> Result<SchemaModel, DbError> {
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

    pub(super) async fn register(&self, epoch: Epoch, id: u64) -> Result<Arc<Read>, DbError> {
        let mut state = self.state.lock().await;
        state.check(epoch)?;
        if state.schema_reads.cancelled.remove(&id) {
            return Err(DbError::Cancelled);
        }
        let read = Arc::new(Read::default());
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
            read.cancel().await;
        }
    }

    async fn read_once(&self, epoch: Epoch, read: &Read) -> Result<SchemaModel, DbError> {
        let (session, cancel) = {
            let state = self.state.lock().await;
            state.check(epoch)?;
            state.explorer.clone().ok_or_else(no_connection)?
        };
        let mut session = tokio::select! {
            session = session.lock() => session,
            () = read.stop.notified() => return Err(DbError::Cancelled),
        };
        if !read.begin(cancel).await {
            return Err(DbError::Cancelled);
        }
        let result = session.read_schema().await;
        let mut phase = read.phase.lock().await;
        if let Phase::Over = *phase {
            return Err(DbError::Cancelled);
        }
        *phase = Phase::Waiting;
        result
    }
}

#[cfg(test)]
#[path = "schema_read_tests.rs"]
pub(super) mod tests;
