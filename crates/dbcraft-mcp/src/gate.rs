use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use dbcraft_core::{AgentAccess, ConnectionConfig, DbError, EngineKind};
use dbcraft_storage::{AgentCall, AgentOutcome, AppStore, ConnectionVersion, StorageError};
use thiserror::Error;
use tokio::time::{sleep, timeout, Instant};
use uuid::Uuid;

use crate::desk::Desk;
use crate::ssh_errors::explain;
use crate::vault::Vault;

/// Nobody saves a connection this many times in a row while it is being opened.
const UNLOCK_ATTEMPTS: usize = 3;
/// Saving takes an instant, unless the vault asks the user something.
const SAVING_WAIT: Duration = Duration::from_secs(2);
const SAVING_POLL: Duration = Duration::from_millis(50);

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
    #[error(
        "El llavero del sistema no respondió a tiempo. Puede estar esperando a que el usuario dé \
         permiso o lo desbloquee: pídeselo y vuelve a intentarlo."
    )]
    Vault,
    /// Or it was, and the application ended halfway.
    #[error(
        "La conexión se está guardando en DB Craft, o se quedó a medias. Si sigue así, pide al \
         usuario que la abra, escriba de nuevo sus contraseñas y la guarde."
    )]
    BeingSaved,
    /// This process may have been started in any folder, so it would be anybody's file.
    #[error(
        "La conexión no guarda la ruta completa de su archivo. Pide al usuario que la abra y la \
         guarde de nuevo en DB Craft."
    )]
    RelativePath,
}

impl CallError {
    pub fn outcome(&self) -> AgentOutcome {
        match self {
            Self::Disabled
            | Self::UnknownConnection
            | Self::AmbiguousConnection
            | Self::NotAllowed(_) => AgentOutcome::Denied,
            Self::Blocked(_) => AgentOutcome::Blocked,
            Self::TimedOut | Self::Vault => AgentOutcome::TimedOut,
            Self::Cancelled => AgentOutcome::Cancelled,
            Self::Invalid(_)
            | Self::Engine(_)
            | Self::Tunnel(_)
            | Self::Lost
            | Self::Busy
            | Self::Storage
            | Self::BeingSaved
            | Self::RelativePath => AgentOutcome::Failed,
        }
    }

    /// `config` has the secrets in use: no driver should mention them, and this makes sure.
    pub fn from_engine(err: DbError, config: &ConnectionConfig) -> Self {
        match err {
            DbError::Cancelled => Self::TimedOut,
            DbError::Blocked(reason) => Self::Blocked(reason),
            DbError::UnsupportedOperation(reason) => Self::Invalid(format!("Rechazada: {reason}.")),
            DbError::Ssh(error) => Self::Tunnel(explain(&error)),
            // The detail names the server.
            DbError::Certificate { reason, .. } => Self::Engine(reason),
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
    /// Apart from the store, which everybody needs.
    vault: Vault,
    /// Always locked after the store.
    desk: Arc<Mutex<Desk>>,
}

impl Gate {
    pub fn new(store: AppStore) -> Self {
        Self {
            vault: Vault::new(store.secret_reader()),
            store: Arc::new(Mutex::new(store)),
            desk: Arc::new(Mutex::new(Desk::new())),
        }
    }

    pub fn desk(&self) -> Arc<Mutex<Desk>> {
        Arc::clone(&self.desk)
    }

    /// The store reads files: never on the async thread. It must not ask the vault here, because
    /// everybody else would have to wait for its answer.
    pub async fn with<T: Send + 'static>(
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

    /// Finds a connection by identifier or by exact name, with what it allows.
    pub async fn look_up(
        &self,
        reference: &str,
    ) -> Result<(ConnectionConfig, AgentAccess), CallError> {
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
        matches.pop().ok_or(CallError::UnknownConnection)
    }

    /// The same, only if it allows what is needed.
    pub async fn find(
        &self,
        reference: &str,
        needed: AgentAccess,
    ) -> Result<ConnectionConfig, CallError> {
        let (config, access) = self.look_up(reference).await?;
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

    /// Adds the password. It always belongs to the connection it is given with: if the user saves
    /// it halfway, everything is checked again. All of it, however many times, within `limit`.
    pub async fn unlock(
        &self,
        config: &ConnectionConfig,
        needed: AgentAccess,
        limit: Duration,
    ) -> Result<ConnectionConfig, CallError> {
        if config.engine == EngineKind::Sqlite {
            // A file has no password, and the vault may not even exist.
            return Ok(config.clone());
        }
        let unlocking = timeout(limit, self.unlock_settled(config, needed));
        unlocking.await.unwrap_or(Err(CallError::Vault))
    }

    async fn unlock_settled(
        &self,
        config: &ConnectionConfig,
        needed: AgentAccess,
    ) -> Result<ConnectionConfig, CallError> {
        let id = config.id;
        for _ in 0..UNLOCK_ATTEMPTS {
            let version = self.settled_version(id).await?;
            let now = self.current(config, needed).await?;
            let ready = self.vault.unlock(now, version.clone()).await?;
            if self.with(move |store| store.connection_version(id)).await? == version {
                return Ok(ready);
            }
        }
        Err(CallError::UnknownConnection)
    }

    /// Waits a moment for whoever is saving it: until then, its secrets may be of another version.
    async fn settled_version(&self, id: Uuid) -> Result<ConnectionVersion, CallError> {
        let begin = Instant::now();
        loop {
            let version = self.with(move |store| store.connection_version(id)).await?;
            if version.is_settled() {
                return Ok(version);
            }
            if begin.elapsed() >= SAVING_WAIT {
                return Err(CallError::BeingSaved);
            }
            sleep(SAVING_POLL).await;
        }
    }

    /// Whether it is clear which database it is. Only asked once the call is on record.
    pub fn check_path(config: &ConnectionConfig) -> Result<(), CallError> {
        let is_file = config.engine == EngineKind::Sqlite;
        if is_file && !Path::new(config.database.trim()).is_absolute() {
            return Err(CallError::RelativePath);
        }
        Ok(())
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
