use std::collections::HashMap;
use std::sync::Arc;

use crate::domain::{ConnectionConfig, DbError, EngineCapabilities, EngineKind, ServerInfo};
use crate::ports::{DatabaseDriver, DatabaseSession, TunnelProvider};

/// Multi-engine registry mapping `EngineKind` to its concrete `DatabaseDriver` adapter.
#[derive(Default, Clone)]
pub struct DriverRegistry {
    drivers: HashMap<EngineKind, Arc<dyn DatabaseDriver>>,
    tunnels: Option<Arc<dyn TunnelProvider>>,
}

impl DriverRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register<D: DatabaseDriver + 'static>(&mut self, driver: D) {
        self.drivers.insert(driver.kind(), Arc::new(driver));
    }

    /// Without a provider, connections that need an SSH tunnel fail: they never go direct.
    pub fn set_tunnels(&mut self, tunnels: Arc<dyn TunnelProvider>) {
        self.tunnels = Some(tunnels);
    }

    pub fn get(&self, engine: EngineKind) -> Option<Arc<dyn DatabaseDriver>> {
        self.drivers.get(&engine).cloned()
    }

    pub fn registered_engines(&self) -> Vec<EngineKind> {
        let mut engines: Vec<_> = self.drivers.keys().copied().collect();
        engines.sort_by_key(|e| e.display_name());
        engines
    }

    pub fn capabilities(&self, engine: EngineKind) -> Option<EngineCapabilities> {
        self.drivers.get(&engine).map(|d| d.capabilities())
    }

    pub async fn test_connection(&self, config: &ConnectionConfig) -> Result<ServerInfo, DbError> {
        let driver = self.driver(config)?;
        let Some(ssh) = &config.ssh else {
            return driver.test_connection(config).await;
        };
        let secret = config.ssh_secret.as_deref();
        let tunnel = self.tunnels()?.connect(ssh, secret).await?;
        driver.test_connection_through(config, tunnel).await
    }

    pub async fn open_session(
        &self,
        config: &ConnectionConfig,
    ) -> Result<Box<dyn DatabaseSession>, DbError> {
        let driver = self.driver(config)?;
        let Some(ssh) = &config.ssh else {
            return driver.open_session(config).await;
        };
        let secret = config.ssh_secret.as_deref();
        let tunnel = self.tunnels()?.shared(ssh, secret).await?;
        driver.open_session_through(config, tunnel).await
    }

    fn driver(&self, config: &ConnectionConfig) -> Result<&Arc<dyn DatabaseDriver>, DbError> {
        self.drivers
            .get(&config.engine)
            .ok_or_else(|| DbError::UnsupportedEngine(config.engine.to_string()))
    }

    fn tunnels(&self) -> Result<&Arc<dyn TunnelProvider>, DbError> {
        self.tunnels.as_ref().ok_or_else(|| {
            DbError::UnsupportedOperation("esta versión no admite túneles SSH".to_string())
        })
    }
}

#[cfg(test)]
#[path = "registry_tests.rs"]
mod tests;
