use std::collections::HashMap;
use std::sync::Arc;

use crate::domain::{
    ConnectionConfig, DbError, EngineCapabilities, EngineKind, ServerInfo, SshError,
};
use crate::ports::{
    DatabaseDriver, DatabaseSession, Foresight, StreamConnector, TunnelProvider, WriteSession,
};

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
        match self.tunnel(config).await? {
            Some(tunnel) => driver.open_session_through(config, tunnel).await,
            None => driver.open_session(config).await,
        }
    }

    /// For a change that an agent proposed and the user approved. The connections where agents may
    /// not write are refused here, before going anywhere, so no caller can forget it.
    pub async fn open_writer(
        &self,
        config: &ConnectionConfig,
    ) -> Result<Box<dyn WriteSession>, DbError> {
        if let Some(refusal) = config.refuses_agent_writes() {
            return Err(DbError::Blocked(refusal.to_string()));
        }
        let driver = self.driver(config)?;
        match self.tunnel(config).await? {
            Some(tunnel) => driver.open_writer_through(config, tunnel).await,
            None => driver.open_writer(config).await,
        }
    }

    /// Whether `foresee` needs the secrets of the connection.
    pub fn connects_to_foresee(&self, config: &ConnectionConfig, statements: &[&str]) -> bool {
        self.driver(config)
            .is_ok_and(|driver| driver.connects_to_foresee(statements))
    }

    /// Before asking the user about a change. Nobody has asked for it yet, so it never logs in to
    /// an SSH server: it only uses a tunnel that is already open.
    pub async fn foresee(
        &self,
        config: &ConnectionConfig,
        statements: &[&str],
    ) -> Result<Foresight, DbError> {
        if let Some(refusal) = config.refuses_agent_writes() {
            return Err(DbError::Blocked(refusal.to_string()));
        }
        let driver = self.driver(config)?;
        let Some(ssh) = config
            .ssh
            .as_ref()
            .filter(|_| driver.connects_to_foresee(statements))
        else {
            return driver.foresee(config, statements).await;
        };
        match self.tunnels()?.existing(ssh).await {
            Some(tunnel) => driver.foresee_through(config, tunnel, statements).await,
            None => Err(SshError::ConnectionLost.into()),
        }
    }

    /// For work in the background. After a cut, only what somebody does opens a tunnel again.
    pub async fn open_session_in_background(
        &self,
        config: &ConnectionConfig,
    ) -> Result<Box<dyn DatabaseSession>, DbError> {
        let driver = self.driver(config)?;
        let Some(ssh) = &config.ssh else {
            return driver.open_session(config).await;
        };
        match self.tunnels()?.existing(ssh).await {
            Some(tunnel) => driver.open_session_through(config, tunnel).await,
            None => Err(SshError::ConnectionLost.into()),
        }
    }

    /// The way to the database, shared with its other sessions. `None` only if the connection
    /// has no tunnel: whoever gets it must not connect directly in any other case.
    pub async fn tunnel(
        &self,
        config: &ConnectionConfig,
    ) -> Result<Option<Arc<dyn StreamConnector>>, DbError> {
        let Some(ssh) = &config.ssh else {
            return Ok(None);
        };
        let secret = config.ssh_secret.as_deref();
        Ok(Some(self.tunnels()?.shared(ssh, secret).await?))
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
