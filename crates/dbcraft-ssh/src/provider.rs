use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError, Weak};

use async_trait::async_trait;
use dbcraft_core::{ByteStream, SshConfig, SshError, StreamConnector, TunnelProvider};

use crate::host_key::HostTrust;
use crate::tunnel::{SshTunnel, TunnelOptions};

/// Tunnels of the app. Those that are shared close by themselves with their last session.
pub struct SshTunnels {
    trust: HostTrust,
    options: TunnelOptions,
    open: Mutex<HashMap<SshConfig, Slot>>,
}

/// Locked while logging in: tabs opened at once wait for the same tunnel instead of repeating it.
type Slot = Arc<tokio::sync::Mutex<Weak<SshTunnel>>>;

impl SshTunnels {
    pub fn new(trust: HostTrust, options: TunnelOptions) -> Self {
        Self {
            trust,
            options,
            open: Mutex::default(),
        }
    }

    fn slot(&self, config: &SshConfig) -> Slot {
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(open.entry(config.clone()).or_default())
    }
}

#[async_trait]
impl TunnelProvider for SshTunnels {
    async fn connect(
        &self,
        config: &SshConfig,
        secret: Option<&str>,
    ) -> Result<Arc<dyn StreamConnector>, SshError> {
        let tunnel = SshTunnel::connect(config, secret, &self.trust, &self.options).await?;
        Ok(Arc::new(tunnel))
    }

    async fn existing(&self, config: &SshConfig) -> Option<Arc<dyn StreamConnector>> {
        let slot = self.slot(config);
        let tunnel = slot.lock().await.upgrade().filter(|t| !t.is_closed())?;
        Some(tunnel)
    }

    async fn shared(
        &self,
        config: &SshConfig,
        secret: Option<&str>,
    ) -> Result<Arc<dyn StreamConnector>, SshError> {
        let slot = self.slot(config);
        let mut current = slot.lock().await;
        if let Some(tunnel) = current.upgrade().filter(|t| !t.is_closed()) {
            return Ok(tunnel);
        }
        let tunnel = SshTunnel::connect(config, secret, &self.trust, &self.options).await?;
        let tunnel = Arc::new(tunnel);
        *current = Arc::downgrade(&tunnel);
        Ok(tunnel)
    }
}

#[async_trait]
impl StreamConnector for SshTunnel {
    async fn open(&self, host: &str, port: u16) -> Result<Box<dyn ByteStream>, SshError> {
        Ok(Box::new(SshTunnel::open(self, host, port).await?))
    }
}
