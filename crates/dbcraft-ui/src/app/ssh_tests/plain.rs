//! Tunnels without SSH, for what depends on their questions and not on how they are reached: the
//! handshake is slow without optimizations, and a busy computer can run out of time in it.

use std::sync::Arc;

use async_trait::async_trait;
use dbcraft_core::{
    ByteStream, HostFingerprint, SshAuthMethod, SshConfig, SshError, StreamConnector,
    TunnelProvider,
};
use tokio::net::TcpStream;

/// Trusts only `127.0.0.1`, and every private key has a passphrase.
pub struct PlainTunnels;

struct Direct;

#[async_trait]
impl StreamConnector for Direct {
    async fn open(&self, host: &str, port: u16) -> Result<Box<dyn ByteStream>, SshError> {
        let stream = TcpStream::connect((host, port)).await;
        Ok(Box::new(stream.map_err(|_| SshError::ConnectionLost)?))
    }
}

#[async_trait]
impl TunnelProvider for PlainTunnels {
    async fn connect(
        &self,
        config: &SshConfig,
        secret: Option<&str>,
    ) -> Result<Arc<dyn StreamConnector>, SshError> {
        if config.host != "127.0.0.1" {
            return Err(SshError::UnknownHost {
                host: config.host.clone(),
                port: config.port,
                fingerprint: HostFingerprint {
                    algorithm: "ssh-ed25519".to_string(),
                    sha256: "SHA256:inventada".to_string(),
                },
            });
        }
        match (&config.auth, secret) {
            (SshAuthMethod::PrivateKey { .. }, None) => Err(SshError::PassphraseRequired),
            _ => Ok(Arc::new(Direct)),
        }
    }

    async fn existing(&self, _: &SshConfig) -> Option<Arc<dyn StreamConnector>> {
        Some(Arc::new(Direct))
    }

    async fn shared(
        &self,
        config: &SshConfig,
        secret: Option<&str>,
    ) -> Result<Arc<dyn StreamConnector>, SshError> {
        self.connect(config, secret).await
    }
}
