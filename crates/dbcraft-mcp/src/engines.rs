use std::collections::HashMap;
use std::sync::Arc;

use crate::schema_session::SchemaSession;
use dbcraft_core::{
    ConnectionConfig, DatabaseDriver, DbError, DriverRegistry, EngineKind, GuardedDriver,
    GuardedSession, TunnelProvider,
};

/// The drivers, registered by `main`. The rest of the crate does not know any of them.
#[derive(Default)]
pub struct Engines {
    registry: DriverRegistry,
    guarded: HashMap<EngineKind, Arc<dyn GuardedDriver>>,
}

impl Engines {
    pub fn register<D>(&mut self, driver: D)
    where
        D: DatabaseDriver + GuardedDriver + Clone + 'static,
    {
        let kind = DatabaseDriver::kind(&driver);
        self.guarded.insert(kind, Arc::new(driver.clone()));
        self.registry.register(driver);
    }

    /// Without them, the connections that need an SSH tunnel fail: they never go direct.
    pub fn set_tunnels(&mut self, tunnels: Arc<dyn TunnelProvider>) {
        self.registry.set_tunnels(tunnels);
    }

    /// Only for reading the structure, with statements written by DB Craft.
    pub(crate) async fn open_for_schema(
        &self,
        config: &ConnectionConfig,
    ) -> Result<SchemaSession, DbError> {
        SchemaSession::open(&self.registry, config).await
    }

    /// For statements written by the agent.
    pub(crate) async fn open_guarded(
        &self,
        config: &ConnectionConfig,
    ) -> Result<Box<dyn GuardedSession>, DbError> {
        let driver = self
            .guarded
            .get(&config.engine)
            .ok_or_else(|| DbError::UnsupportedEngine(config.engine.to_string()))?;
        match self.registry.tunnel(config).await? {
            Some(tunnel) => driver.open_guarded_through(config, tunnel).await,
            None => driver.open_guarded(config).await,
        }
    }
}
