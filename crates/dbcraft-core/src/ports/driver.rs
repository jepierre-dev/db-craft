use std::sync::Arc;

use async_trait::async_trait;

use crate::domain::{ConnectionConfig, DbError, EngineCapabilities, EngineKind, ServerInfo};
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
}

fn no_tunnels(engine: EngineKind) -> DbError {
    DbError::UnsupportedOperation(format!(
        "{engine} no se puede usar a través de un túnel SSH"
    ))
}
