use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::Arc;

use dbcraft_core::domain::schema::SchemaModel;
use dbcraft_core::services::{Refresh, SchemaCache};
use dbcraft_core::{DatabaseSession, DbError};
use tokio::sync::{Mutex, Notify};

use super::{no_connection, Cancel, Sessions};
use crate::runtime::Epoch;

/// Reads of the whole schema. They use the explorer session, so they are cancelled only while
/// they hold it: at any other moment the same handle would stop somebody else's query.
#[derive(Default)]
pub(super) struct SchemaReads {
    active: HashMap<u64, Arc<Read>>,
    /// Cancelled before they had started, since commands run at the same time.
    cancelled: HashSet<u64>,
}

#[derive(Default)]
struct Read {
    stop: Notify,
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

/// What is done with the explorer session while it is held.
trait Reading: Sync {
    type Output: Send;

    fn run(
        &self,
        session: &mut dyn DatabaseSession,
    ) -> impl Future<Output = Result<Self::Output, DbError>> + Send;
}

struct WholeSchema;

impl Reading for WholeSchema {
    type Output = SchemaModel;

    async fn run(&self, session: &mut dyn DatabaseSession) -> Result<SchemaModel, DbError> {
        session.read_schema().await
    }
}

struct CacheRefresh<'a>(&'a SchemaCache);

impl Reading for CacheRefresh<'_> {
    type Output = (Refresh, Vec<String>);

    async fn run(&self, session: &mut dyn DatabaseSession) -> Result<Self::Output, DbError> {
        // In this order: it fails if a transaction is open, and the path is not worth asking then.
        let refresh = self.0.refresh(session).await?;
        Ok((refresh, session.search_path().await?))
    }
}

impl Sessions {
    /// Reads the structure of the whole database. `read_id` is only to be able to cancel it.
    pub async fn read_schema(&self, epoch: Epoch, read_id: u64) -> Result<SchemaModel, DbError> {
        self.read(epoch, read_id, &WholeSchema).await
    }

    /// Brings `cache` up to date, and tells the search path of a new session.
    pub async fn refresh_schema(
        &self,
        epoch: Epoch,
        read_id: u64,
        cache: &SchemaCache,
    ) -> Result<(Refresh, Vec<String>), DbError> {
        self.read(epoch, read_id, &CacheRefresh(cache)).await
    }

    async fn read<R: Reading>(
        &self,
        epoch: Epoch,
        read_id: u64,
        reading: &R,
    ) -> Result<R::Output, DbError> {
        let read = Arc::new(Read::default());
        {
            let mut state = self.state.lock().await;
            state.check(epoch)?;
            if state.schema_reads.cancelled.remove(&read_id) {
                return Err(DbError::Cancelled);
            }
            let active = &mut state.schema_reads.active;
            active.insert(read_id, Arc::clone(&read));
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
            read.cancel().await;
        }
    }

    async fn read_once<R: Reading>(
        &self,
        epoch: Epoch,
        read: &Read,
        reading: &R,
    ) -> Result<R::Output, DbError> {
        let (session, cancel) = {
            let state = self.state.lock().await;
            state.check(epoch)?;
            state.explorer.clone().ok_or_else(no_connection)?
        };
        let mut session = tokio::select! {
            session = session.lock() => session,
            () = read.stop.notified() => return Err(DbError::Cancelled),
        };
        {
            let mut phase = read.phase.lock().await;
            if let Phase::Over = *phase {
                return Err(DbError::Cancelled);
            }
            *phase = Phase::Reading(cancel);
        }
        let result = reading.run(session.as_mut()).await;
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
mod tests;
