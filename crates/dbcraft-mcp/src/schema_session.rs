use std::sync::Arc;

use dbcraft_core::domain::schema::SchemaModel;
use dbcraft_core::{CancelHandle, ConnectionConfig, DatabaseSession, DbError, DriverRegistry};

/// A session that can only read the structure. The one inside could also run SQL and apply
/// migrations, so it never leaves this file: see `tests/no_way_to_write.rs`.
pub(crate) struct SchemaSession(Box<dyn DatabaseSession>);

impl SchemaSession {
    pub async fn open(
        registry: &DriverRegistry,
        config: &ConnectionConfig,
    ) -> Result<Self, DbError> {
        let mut config = config.clone();
        // The engine refuses to write, and `MigrationPolicy` to apply any plan.
        config.read_only = true;
        registry.open_session(&config).await.map(Self)
    }

    pub fn cancel_handle(&self) -> Arc<dyn CancelHandle> {
        self.0.cancel_handle()
    }

    pub async fn read_schema(&mut self) -> Result<SchemaModel, DbError> {
        self.0.read_schema().await
    }

    pub async fn close(self) -> Result<(), DbError> {
        self.0.close().await
    }
}
