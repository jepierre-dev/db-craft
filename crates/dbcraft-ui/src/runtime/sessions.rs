pub mod design_work;
mod schema_read;
mod turn;
mod visits;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use dbcraft_core::services::SchemaCache;
use dbcraft_core::{
    ConnectionConfig, DatabaseSession, DbError, DriverRegistry, MetadataNode, ObjectPath,
    TableDetails,
};
use tokio::sync::Mutex;
use uuid::Uuid;

pub use turn::Turn;
use visits::{Visit, Visits};

use crate::runtime::Epoch;

pub type SharedSession = Arc<Mutex<Box<dyn DatabaseSession>>>;

#[derive(Default)]
struct State {
    epoch: Epoch,
    config: Option<ConnectionConfig>,
    explorer: Option<SharedSession>,
    tabs: HashMap<Uuid, SharedSession>,
    /// Operations in progress of each tab: a page may still be arriving when a query starts.
    running: HashMap<Uuid, Vec<Arc<Turn>>>,
    closed_tabs: HashSet<Uuid>,
    schema_reads: schema_read::SchemaReads,
    /// Of this connection only, like its visits.
    schema: Arc<SchemaCache>,
    visits: Arc<Visits>,
}

impl State {
    fn check(&self, epoch: Epoch) -> Result<&ConnectionConfig, DbError> {
        match &self.config {
            Some(config) if self.epoch == epoch => Ok(config),
            _ => Err(connection_changed()),
        }
    }

    /// Drops every session and stops whatever was using them.
    fn reset(&mut self) {
        self.epoch += 1;
        self.config = None;
        self.explorer = None;
        self.tabs.clear();
        self.schema_reads.cancel_all();
        self.schema = Arc::default();
        std::mem::take(&mut self.visits).close();
        cancel_all(self.running.drain().flat_map(|(_, turns)| turns));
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
        let mut state = self.state.lock().await;
        state.reset();
        state.config = Some(config);
        state.explorer = Some(Arc::new(Mutex::new(session)));
        state.epoch
    }

    pub async fn disconnect(&self) {
        self.state.lock().await.reset();
    }

    /// Session of a console, opened on first use.
    pub async fn for_tab(&self, epoch: Epoch, tab_id: Uuid) -> Result<SharedSession, DbError> {
        let config = {
            let mut state = self.state.lock().await;
            let config = state.check(epoch)?.clone();
            if let Some(session) = state.tabs.get(&tab_id) {
                return Ok(Arc::clone(session));
            }
            // Each `:memory:` connection is a different database, so all tabs share one.
            if config.is_in_memory() {
                let shared = state.explorer.clone().ok_or_else(no_connection)?;
                state.tabs.insert(tab_id, Arc::clone(&shared));
                return Ok(shared);
            }
            config
        };

        let session = self.registry.open_session(&config).await?;
        let session: SharedSession = Arc::new(Mutex::new(session));

        // The user may have switched connection or closed the tab while this one was opening.
        let mut state = self.state.lock().await;
        state.check(epoch)?;
        if !state.closed_tabs.contains(&tab_id) {
            state.tabs.insert(tab_id, Arc::clone(&session));
        }
        Ok(session)
    }

    /// Announces an operation of a console, which from here on can be cancelled.
    pub async fn start(&self, tab_id: Uuid) -> Arc<Turn> {
        let turn = Arc::new(Turn::default());
        let mut state = self.state.lock().await;
        let turns = state.running.entry(tab_id).or_default();
        turns.push(Arc::clone(&turn));
        turn
    }

    pub async fn finish(&self, tab_id: Uuid, turn: &Arc<Turn>) {
        let mut state = self.state.lock().await;
        if let Some(turns) = state.running.get_mut(&tab_id) {
            turns.retain(|other| !Arc::ptr_eq(other, turn));
            if turns.is_empty() {
                state.running.remove(&tab_id);
            }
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
        let reason = match result {
            Err(DbError::Connection(reason)) => reason,
            // Its text already says all that is known.
            Err(DbError::Unconfirmed(_)) => {
                let mut state = self.state.lock().await;
                if state.epoch == epoch {
                    state.tabs.remove(&tab_id);
                }
                return result;
            }
            _ => return result,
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
        state.tabs.remove(&tab_id);
        cancel_all(state.running.remove(&tab_id).unwrap_or_default());
    }

    /// `None` when the console has nothing in progress.
    pub async fn cancel_tab(&self, tab_id: Uuid) -> Option<Result<(), DbError>> {
        let turns = self.state.lock().await.running.get(&tab_id)?.clone();
        let mut result = Ok(());
        for turn in turns {
            result = result.and(turn.cancel().await);
        }
        Some(result)
    }

    /// To be held while using the explorer for somebody who is waiting. A read in the background
    /// either sees the visit before it starts, or is already there to be cancelled.
    async fn visit(&self, epoch: Epoch) -> Result<Visit, DbError> {
        let mut state = self.state.lock().await;
        state.check(epoch)?;
        let visit = state.visits.start();
        state.schema_reads.give_way();
        Ok(visit)
    }

    pub async fn list_children(
        &self,
        epoch: Epoch,
        parent: Option<&ObjectPath>,
    ) -> Result<Vec<MetadataNode>, DbError> {
        let visit = self.visit(epoch).await?;
        let work = async {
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
        };
        visit.while_open(work).await
    }

    pub async fn table_details(
        &self,
        epoch: Epoch,
        path: &ObjectPath,
    ) -> Result<TableDetails, DbError> {
        let visit = self.visit(epoch).await?;
        let work = async {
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
        };
        visit.while_open(work).await
    }

    async fn explorer(&self, epoch: Epoch) -> Result<SharedSession, DbError> {
        let state = self.state.lock().await;
        state.check(epoch)?;
        state.explorer.clone().ok_or_else(no_connection)
    }

    /// Servers drop idle connections; browsing the schema should recover by itself.
    async fn reopen_explorer(&self, epoch: Epoch) -> Result<SharedSession, DbError> {
        let config = self.state.lock().await.check(epoch)?.clone();
        let session = self.registry.open_session(&config).await?;
        self.replace_explorer(epoch, session).await
    }

    /// The same for something nobody asked for: it never opens a tunnel.
    async fn reopen_explorer_in_background(&self, epoch: Epoch) -> Result<SharedSession, DbError> {
        let config = self.state.lock().await.check(epoch)?.clone();
        let session = self.registry.open_session_in_background(&config).await?;
        self.replace_explorer(epoch, session).await
    }

    async fn replace_explorer(
        &self,
        epoch: Epoch,
        session: Box<dyn DatabaseSession>,
    ) -> Result<SharedSession, DbError> {
        let session: SharedSession = Arc::new(Mutex::new(session));
        let mut state = self.state.lock().await;
        state.check(epoch)?;
        state.explorer = Some(Arc::clone(&session));
        Ok(session)
    }
}

fn connection_changed() -> DbError {
    DbError::Connection("la conexión cambió mientras tanto; vuelve a intentarlo".to_string())
}

fn no_connection() -> DbError {
    DbError::Connection("no hay ninguna conexión activa".to_string())
}

/// Without waiting: a server may take its time to answer.
fn cancel_all(turns: impl IntoIterator<Item = Arc<Turn>>) {
    for turn in turns {
        tokio::spawn(async move {
            if let Err(err) = turn.cancel().await {
                tracing::warn!("no se pudo cancelar una operación en curso: {err}");
            }
        });
    }
}

#[cfg(test)]
mod lost_tests;
