use async_trait::async_trait;

use crate::domain::{ConnectionConfig, DbError, EngineCapabilities, EngineKind, ServerInfo};
use crate::ports::session::DatabaseSession;

/// Stateless factory port for a database engine, registered in `DriverRegistry`.
#[async_trait]
pub trait DatabaseDriver: Send + Sync {
    fn kind(&self) -> EngineKind;

    fn capabilities(&self) -> EngineCapabilities;

    async fn test_connection(&self, config: &ConnectionConfig) -> Result<ServerInfo, DbError>;

    async fn open_session(
        &self,
        config: &ConnectionConfig,
    ) -> Result<Box<dyn DatabaseSession>, DbError>;
}
