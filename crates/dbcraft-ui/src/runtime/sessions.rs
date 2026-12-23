mod schema_read;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use dbcraft_core::{
    CancelHandle, ConnectionConfig, DatabaseSession, DbError, DriverRegistry, MetadataNode,
    ObjectPath, TableDetails,
};
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::runtime::Epoch;

pub type SharedSession = Arc<Mutex<Box<dyn DatabaseSession>>>;
type Cancel = Arc<dyn CancelHandle>;

#[derive(Default)]
struct State {
    epoch: Epoch,
    config: Option<ConnectionConfig>,
    explorer: Option<(SharedSession, Cancel)>,
    tabs: HashMap<Uuid, (SharedSession, Cancel)>,
    /// Operations in progress of each tab: a page may still be arriving when a query starts.
    running: HashMap<Uuid, usize>,
    closed_tabs: HashSet<Uuid>,
    schema_reads: schema_read::SchemaReads,
}

impl State {
    fn check(&self, epoch: Epoch) -> Result<&ConnectionConfig, DbError> {
        match &self.config {
            Some(config) if self.epoch == epoch => Ok(config),
            _ => Err(DbError::Connection(
                "la conexión cambió mientras tanto; vuelve a intentarlo".to_string(),
            )),
        }
    }

    /// Drops every session and returns the handles of those still executing something.
    fn reset(&mut self) -> Vec<Cancel> {
        self.epoch += 1;
        self.config = None;
        self.explorer = None;
        self.schema_reads.cancel_all();
        let running = std::mem::take(&mut self.running);
        self.tabs
            .drain()
            .filter(|(id, _)| running.contains_key(id))
            .map(|(_, (_, cancel))| cancel)
            .collect()
    }
}

/// Owns the live sessions: one for the explorer plus one per console, so that a long query or
/// an open transaction in a tab never affects the others.
pub struct Sessions {
    registry: DriverRegistry,
    state: Mutex<State>,
}

impl Sessions {
    pub fn new(registry: DriverRegistry) -> Self {
        Self {
            registry,
            state: Mutex::default(),
        }
    }

    pub fn registry(&self) -> &DriverRegistry {
        &self.registry
    }

    /// Makes `session` the active connection, cancelling whatever the previous one was running.
    pub async fn activate(
        &self,
        config: ConnectionConfig,
        session: Box<dyn DatabaseSession>,
    ) -> Epoch {
        let cancel = session.cancel_handle();
        let mut state = self.state.lock().await;
        let leftovers = state.reset();
        state.config = Some(config);
        state.explorer = Some((Arc::new(Mutex::new(session)), cancel));
        let epoch = state.epoch;
        drop(state);
        cancel_all(leftovers).await;
        epoch
    }

    pub async fn disconnect(&self) {
        let leftovers = self.state.lock().await.reset();
        cancel_all(leftovers).await;
    }

    /// Session of a console, opened on first use.
    pub async fn for_tab(&self, epoch: Epoch, tab_id: Uuid) -> Result<SharedSession, DbError> {
        let config = {
            let mut state = self.state.lock().await;
            let config = state.check(epoch)?.clone();
            if let Some((session, _)) = state.tabs.get(&tab_id) {
                return Ok(Arc::clone(session));
            }
            // Each `:memory:` connection is a different database, so all tabs share one.
            if config.database.trim() == ":memory:" {
                let shared = state.explorer.clone().ok_or_else(no_connection)?;
                let session = Arc::clone(&shared.0);
                state.tabs.insert(tab_id, shared);
                return Ok(session);
            }
            config
        };

        let session = self.registry.open_session(&config).await?;
        let cancel = session.cancel_handle();
        let session: SharedSession = Arc::new(Mutex::new(session));

        // The user may have switched connection or closed the tab while this one was opening.
        let mut state = self.state.lock().await;
        state.check(epoch)?;
        if !state.closed_tabs.contains(&tab_id) {
            state.tabs.insert(tab_id, (Arc::clone(&session), cancel));
        }
        Ok(session)
    }

    pub async fn set_running(&self, tab_id: Uuid, running: bool) {
        let mut state = self.state.lock().await;
        let count = state.running.entry(tab_id).or_default();
        *count = if running {
            *count + 1
        } else {
            count.saturating_sub(1)
        };
        if *count == 0 {
            state.running.remove(&tab_id);
        }
    }

    /// Forgets a session whose connection was lost, so the next run opens a new one. Nothing is
    /// run again here: the server may have done it before the connection went away.
    pub async fn check_lost<T>(
        &self,
        epoch: Epoch,
        tab_id: Uuid,
        result: Result<T, DbError>,
    ) -> Result<T, DbError> {
        let Err(DbError::Connection(reason)) = result else {
            return result;
        };
        let mut state = self.state.lock().await;
        if state.epoch != epoch {
            return Err(DbError::Connection(reason));
        }
        state.tabs.remove(&tab_id);
        let ssh = state.config.as_ref().and_then(|c| c.ssh.as_ref());
        Err(DbError::Connection(match ssh {
            Some(ssh) => format!(
                "se cortó mientras pasaba por el túnel SSH de «{}» ({reason}).\nNo se ha \
                 repetido nada. Si había una transacción abierta, se perdió lo que no estuviera \
                 confirmado. Al ejecutar otra vez se abrirá un túnel nuevo.",
                ssh.host
            ),
            None => reason,
        }))
    }

    pub async fn close_tab(&self, tab_id: Uuid) {
        let mut state = self.state.lock().await;
        state.closed_tabs.insert(tab_id);
        let was_running = state.running.remove(&tab_id).is_some();
        let session = state.tabs.remove(&tab_id);
        drop(state);
        if let (true, Some((_, cancel))) = (was_running, session) {
            cancel_all(vec![cancel]).await;
        }
    }

    pub async fn cancel_tab(&self, tab_id: Uuid) -> Option<Result<(), DbError>> {
        let cancel = {
            let state = self.state.lock().await;
            state.tabs.get(&tab_id).map(|(_, c)| Arc::clone(c))?
        };
        Some(cancel.cancel().await)
    }

    pub async fn list_children(
        &self,
        epoch: Epoch,
        parent: Option<&ObjectPath>,
    ) -> Result<Vec<MetadataNode>, DbError> {
        let session = self.explorer(epoch).await?;
        let result = session.lock().await.list_children(parent).await;
        match result {
            Err(DbError::Connection(_)) => {
                let session = self.reopen_explorer(epoch).await?;
                let retried = session.lock().await.list_children(parent).await;
                retried
            }
            other => other,
        }
    }

    pub async fn table_details(
        &self,
        epoch: Epoch,
        path: &ObjectPath,
    ) -> Result<TableDetails, DbError> {
        let session = self.explorer(epoch).await?;
        let result = session.lock().await.table_details(path).await;
        match result {
            Err(DbError::Connection(_)) => {
                let session = self.reopen_explorer(epoch).await?;
                let retried = session.lock().await.table_details(path).await;
                retried
            }
            other => other,
        }
    }

    async fn explorer(&self, epoch: Epoch) -> Result<SharedSession, DbError> {
        let state = self.state.lock().await;
        state.check(epoch)?;
        let (session, _) = state.explorer.as_ref().ok_or_else(no_connection)?;
        Ok(Arc::clone(session))
    }

    /// Servers drop idle connections; browsing the schema should recover by itself.
    async fn reopen_explorer(&self, epoch: Epoch) -> Result<SharedSession, DbError> {
        let config = self.state.lock().await.check(epoch)?.clone();
        let session = self.registry.open_session(&config).await?;
        let cancel = session.cancel_handle();
        let session: SharedSession = Arc::new(Mutex::new(session));
        let mut state = self.state.lock().await;
        state.check(epoch)?;
        state.explorer = Some((Arc::clone(&session), cancel));
        Ok(session)
    }
}

fn no_connection() -> DbError {
    DbError::Connection("no hay ninguna conexión activa".to_string())
}

async fn cancel_all(handles: Vec<Cancel>) {
    for handle in handles {
        tokio::spawn(async move {
            if let Err(err) = handle.cancel().await {
                tracing::warn!("no se pudo cancelar una consulta en curso: {err}");
            }
        });
    }
}
