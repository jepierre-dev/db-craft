use std::sync::{Arc, Mutex, PoisonError};

use dbcraft_core::{AgentAccess, ConnectionConfig, DbError, EngineKind};
use dbcraft_storage::{AgentCall, AgentOutcome, AppStore, StorageError};
use thiserror::Error;
use uuid::Uuid;

use crate::ssh_errors::explain;

/// Nobody saves a connection this many times in a row while it is being opened.
const UNLOCK_ATTEMPTS: usize = 3;

/// Why a call ends without a result. The text is for the agent.
#[derive(Debug, Error)]
pub(crate) enum CallError {
    #[error("El acceso de agentes está desactivado en DB Craft. Solo puede activarlo el usuario.")]
    Disabled,
    /// The same whether the connection does not exist or is not allowed.
    #[error("No hay ninguna conexión permitida con ese nombre o identificador.")]
    UnknownConnection,
    #[error("Hay varias conexiones permitidas con ese nombre: usa el identificador.")]
    AmbiguousConnection,
    #[error("{0}")]
    NotAllowed(String),
    /// It was not a read.
    #[error("Rechazada: {0}.")]
    Blocked(String),
    #[error("{0}")]
    Invalid(String),
    /// What the engine answered. It may quote data, so it is shown as such.
    #[error("La base de datos no pudo completar la operación.")]
    Engine(String),
    /// The database was never reached.
    #[error("{0}")]
    Tunnel(&'static str),
    #[error(
        "Se perdió la conexión con la base de datos durante la operación. No se ha repetido: \
         puedes volver a intentarlo."
    )]
    Lost,
    #[error("La operación superó el tiempo máximo y se canceló en la base de datos.")]
    TimedOut,
    #[error("Operación cancelada.")]
    Cancelled,
    #[error("Hay demasiadas operaciones a la vez. Espera a que termine alguna.")]
    Busy,
    #[error("No se pudieron leer los datos locales de DB Craft.")]
    Storage,
}

impl CallError {
    pub fn outcome(&self) -> AgentOutcome {
        match self {
            Self::Disabled
            | Self::UnknownConnection
            | Self::AmbiguousConnection
            | Self::NotAllowed(_) => AgentOutcome::Denied,
            Self::Blocked(_) => AgentOutcome::Blocked,
            Self::TimedOut => AgentOutcome::TimedOut,
            Self::Cancelled => AgentOutcome::Cancelled,
            Self::Invalid(_)
            | Self::Engine(_)
            | Self::Tunnel(_)
            | Self::Lost
            | Self::Busy
            | Self::Storage => AgentOutcome::Failed,
        }
    }

    /// `config` has the secrets in use: no driver should mention them, and this makes sure.
    pub fn from_engine(err: DbError, config: &ConnectionConfig) -> Self {
        match err {
            DbError::Cancelled => Self::TimedOut,
            DbError::Blocked(reason) => Self::Blocked(reason),
            DbError::UnsupportedOperation(reason) => Self::Invalid(format!("Rechazada: {reason}.")),
            DbError::Ssh(error) => Self::Tunnel(explain(&error)),
            other => {
                let secrets = [&config.password, &config.ssh_secret];
                let secrets = secrets.into_iter().flatten().filter(|s| !s.is_empty());
                Self::Engine(secrets.fold(other.to_string(), |text, secret| {
                    text.replace(secret.as_str(), "***")
                }))
            }
        }
    }
}

/// The only way to a connection. Permissions are read from disk every time, so what the user
/// changes in the app applies to the next call and even to the ones already running.
#[derive(Clone)]
pub(crate) struct Gate {
    store: Arc<Mutex<AppStore>>,
}

impl Gate {
    pub fn new(store: AppStore) -> Self {
        Self {
            store: Arc::new(Mutex::new(store)),
        }
    }

    /// The store reads files and may ask the credential vault: never on the async thread.
    async fn with<T: Send + 'static>(
        &self,
        action: impl FnOnce(&AppStore) -> Result<T, StorageError> + Send + 'static,
    ) -> Result<T, CallError> {
        let store = Arc::clone(&self.store);
        let work = tokio::task::spawn_blocking(move || {
            action(&store.lock().unwrap_or_else(PoisonError::into_inner))
        });
        match work.await {
            Ok(Ok(value)) => Ok(value),
            _ => {
                eprintln!("dbcraft-mcp: fallo al usar los datos locales de DB Craft");
                Err(CallError::Storage)
            }
        }
    }

    /// What the agent may know that exists.
    pub async fn connections(&self) -> Result<Vec<(ConnectionConfig, AgentAccess)>, CallError> {
        let (enabled, connections) = self
            .with(|store| Ok((store.agents_enabled()?, store.connections_for_agents()?)))
            .await?;
        if enabled {
            Ok(connections)
        } else {
            Err(CallError::Disabled)
        }
    }

    /// Finds a connection by identifier or by exact name, if it allows what is needed.
    pub async fn find(
        &self,
        reference: &str,
        needed: AgentAccess,
    ) -> Result<ConnectionConfig, CallError> {
        let connections = self.connections().await?;
        let id = Uuid::parse_str(reference.trim()).ok();
        let mut matches: Vec<_> = connections
            .into_iter()
            .filter(|(c, _)| Some(c.id) == id || c.name == reference)
            .collect();
        if matches.len() > 1 {
            matches.retain(|(c, _)| Some(c.id) == id);
            if matches.is_empty() {
                return Err(CallError::AmbiguousConnection);
            }
        }
        let (config, access) = matches.pop().ok_or(CallError::UnknownConnection)?;
        if access >= needed {
            return Ok(config);
        }
        Err(CallError::NotAllowed(format!(
            "La conexión «{}» solo permite ver el esquema, no leer filas. Solo puede cambiarlo el \
             usuario, en DB Craft.",
            config.name
        )))
    }

    /// Whether a connection found earlier still allows it and still is the same database.
    pub async fn check_again(
        &self,
        config: &ConnectionConfig,
        needed: AgentAccess,
    ) -> Result<(), CallError> {
        self.current(config, needed).await.map(|_| ())
    }

    async fn current(
        &self,
        config: &ConnectionConfig,
        needed: AgentAccess,
    ) -> Result<ConnectionConfig, CallError> {
        let now = self.find(&config.id.to_string(), needed).await?;
        if config.same_destination(&now) {
            Ok(now)
        } else {
            Err(CallError::UnknownConnection)
        }
    }

    /// Checks it again and adds the password, right before connecting. Both belong to the same
    /// version of the connection: if the user saves it halfway, everything is checked again.
    pub async fn unlock(
        &self,
        config: &ConnectionConfig,
        needed: AgentAccess,
    ) -> Result<ConnectionConfig, CallError> {
        let id = config.id;
        for _ in 0..UNLOCK_ATTEMPTS {
            let checked = self.with(move |store| store.connection_version(id)).await?;
            let now = self.current(config, needed).await?;
            if now.engine == EngineKind::Sqlite {
                // A file has no password, and the vault may not even exist.
                return Ok(now);
            }
            let ready = self.with(move |store| store.resolve_with_secret(&now));
            let ready = ready.await?;
            let settled = self.with(move |store| store.settled_connection_version(id));
            if settled.await? == checked {
                return Ok(ready);
            }
        }
        Err(CallError::UnknownConnection)
    }

    pub async fn begin(&self, call: AgentCall) -> Result<i64, CallError> {
        self.with(move |store| store.begin_agent_call(&call)).await
    }

    pub async fn finish(&self, id: i64, outcome: AgentOutcome, rows: Option<u64>, elapsed_ms: u64) {
        let work = self.with(move |store| store.finish_agent_call(id, outcome, rows, elapsed_ms));
        // Already reported to the error stream. The entry stays as not finished.
        let _ = work.await;
    }
}

#[cfg(test)]
// Out of `src`, where nothing may open the local data as the application does.
#[path = "../tests/unit/gate.rs"]
mod tests;
