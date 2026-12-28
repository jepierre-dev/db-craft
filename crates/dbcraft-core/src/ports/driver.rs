use std::sync::Arc;

use async_trait::async_trait;

use crate::domain::{ConnectionConfig, DbError, EngineCapabilities, EngineKind, ServerInfo};
use crate::ports::approved_write::WriteSession;
use crate::ports::foresight::Foresight;
use crate::ports::session::DatabaseSession;
use crate::ports::tunnel::StreamConnector;

/// Stateless factory port for a database engine, registered in `DriverRegistry`.
///
/// `config.ssh` is the registry's business: it opens the tunnel and calls `*_through`. A network
/// driver must refuse such a configuration in the other two methods, never connect directly.
#[async_trait]
pub trait DatabaseDriver: Send + Sync {
    fn kind(&self) -> EngineKind;

    fn capabilities(&self) -> EngineCapabilities;

    async fn test_connection(&self, config: &ConnectionConfig) -> Result<ServerInfo, DbError>;

    async fn open_session(
        &self,
        config: &ConnectionConfig,
    ) -> Result<Box<dyn DatabaseSession>, DbError>;

    async fn test_connection_through(
        &self,
        _config: &ConnectionConfig,
        _tunnel: Arc<dyn StreamConnector>,
    ) -> Result<ServerInfo, DbError> {
        Err(no_tunnels(self.kind()))
    }

    /// Every connection of the session, also the ones to cancel, goes through `tunnel`.
    async fn open_session_through(
        &self,
        _config: &ConnectionConfig,
        _tunnel: Arc<dyn StreamConnector>,
    ) -> Result<Box<dyn DatabaseSession>, DbError> {
        Err(no_tunnels(self.kind()))
    }

    /// For a change that an agent proposed and the user approved. Always a new connection: what
    /// others left in theirs must not change what it does.
    async fn open_writer(
        &self,
        _config: &ConnectionConfig,
    ) -> Result<Box<dyn WriteSession>, DbError> {
        Err(no_writer(self.kind()))
    }

    async fn open_writer_through(
        &self,
        _config: &ConnectionConfig,
        _tunnel: Arc<dyn StreamConnector>,
    ) -> Result<Box<dyn WriteSession>, DbError> {
        Err(no_writer(self.kind()))
    }

    /// Looks at what the statements of a proposed change would do in tables that they do not
    /// name, before asking the user. It only reads, and soon gives up: then it says that it is
    /// incomplete. Without anything to say, the answer is an empty one.
    async fn foresee(
        &self,
        _config: &ConnectionConfig,
        _statements: &[&str],
    ) -> Result<Foresight, DbError> {
        Ok(Foresight::default())
    }

    async fn foresee_through(
        &self,
        _config: &ConnectionConfig,
        _tunnel: Arc<dyn StreamConnector>,
        _statements: &[&str],
    ) -> Result<Foresight, DbError> {
        Err(no_tunnels(self.kind()))
    }

    /// Whether `foresee` has to open a connection for these, and so needs the password.
    fn connects_to_foresee(&self, _statements: &[&str]) -> bool {
        false
    }
}

fn no_writer(engine: EngineKind) -> DbError {
    DbError::UnsupportedOperation(format!("{engine} no admite cambios propuestos por agentes"))
}

fn no_tunnels(engine: EngineKind) -> DbError {
    DbError::UnsupportedOperation(format!(
        "{engine} no se puede usar a través de un túnel SSH"
    ))
}
