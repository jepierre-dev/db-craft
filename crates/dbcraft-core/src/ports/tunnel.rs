use std::sync::Arc;

use async_trait::async_trait;
use tokio::io::{AsyncRead, AsyncWrite};

use crate::domain::{SshConfig, SshError};

/// Two-way connection to a server, whatever it travels through.
pub trait ByteStream: AsyncRead + AsyncWrite + Send + Unpin {}

impl<T: AsyncRead + AsyncWrite + Send + Unpin> ByteStream for T {}

/// Reaches servers this computer cannot see. A driver opens one stream per connection it needs.
#[async_trait]
pub trait StreamConnector: Send + Sync {
    /// The name is resolved at the other end: `localhost` is not this computer.
    async fn open(&self, host: &str, port: u16) -> Result<Box<dyn ByteStream>, SshError>;
}

/// Port that logs in to SSH servers. `secret` is the password or the key passphrase.
#[async_trait]
pub trait TunnelProvider: Send + Sync {
    /// Always logs in, so it proves that the configuration and the secret are right.
    async fn connect(
        &self,
        config: &SshConfig,
        secret: Option<&str>,
    ) -> Result<Arc<dyn StreamConnector>, SshError>;

    /// Reuses the tunnel that other sessions already have open with the same configuration.
    async fn shared(
        &self,
        config: &SshConfig,
        secret: Option<&str>,
    ) -> Result<Arc<dyn StreamConnector>, SshError>;
}
