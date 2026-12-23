use std::collections::HashMap;
use std::sync::Arc;

use dbcraft_core::{
    ConnectionConfig, DatabaseDriver, DatabaseSession, DbError, DriverRegistry, EngineKind,
    GuardedDriver, GuardedSession,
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

    /// Only for reading the structure, with statements written by DB Craft.
    pub(crate) async fn open_for_schema(
        &self,
        config: &ConnectionConfig,
    ) -> Result<Box<dyn DatabaseSession>, DbError> {
        let mut config = config.clone();
        config.read_only = true;
        self.registry.open_session(&config).await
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
        driver.open_guarded(config).await
    }
}
