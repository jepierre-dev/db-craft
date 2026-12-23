use std::collections::HashMap;
use std::sync::Arc;

use crate::domain::{ConnectionConfig, DbError, EngineCapabilities, EngineKind, ServerInfo};
use crate::ports::{DatabaseDriver, DatabaseSession};

/// Multi-engine registry mapping `EngineKind` to its concrete `DatabaseDriver` adapter.
#[derive(Default, Clone)]
pub struct DriverRegistry {
    drivers: HashMap<EngineKind, Arc<dyn DatabaseDriver>>,
}

impl DriverRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register<D: DatabaseDriver + 'static>(&mut self, driver: D) {
        self.drivers.insert(driver.kind(), Arc::new(driver));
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
        let driver = self
            .drivers
            .get(&config.engine)
            .ok_or_else(|| DbError::UnsupportedEngine(config.engine.to_string()))?;
        driver.test_connection(config).await
    }

    pub async fn open_session(
        &self,
        config: &ConnectionConfig,
    ) -> Result<Box<dyn DatabaseSession>, DbError> {
        let driver = self
            .drivers
            .get(&config.engine)
            .ok_or_else(|| DbError::UnsupportedEngine(config.engine.to_string()))?;
        driver.open_session(config).await
    }
}
