use std::path::PathBuf;

use dbcraft_core::{SshAuthMethod, SshConfig};
use dbcraft_ssh::HostTrust;

/// Server set up by `server.sh`, described by the folder it leaves behind.
pub struct RealServer {
    pub dir: PathBuf,
    port: u16,
}

impl RealServer {
    pub fn from_env() -> Option<Self> {
        let dir = PathBuf::from(std::env::var_os("DBCRAFT_TEST_SSH_DIR")?);
        let port = std::env::var("DBCRAFT_TEST_SSH_PORT").expect("DBCRAFT_TEST_SSH_PORT");
        let port = port.parse().unwrap();
        Some(Self { dir, port })
    }

    pub fn config(&self, username: &str, auth: SshAuthMethod) -> SshConfig {
        SshConfig {
            host: "127.0.0.1".into(),
            port: self.port,
            username: username.into(),
            auth,
        }
    }

    pub fn key(&self, name: &str) -> SshAuthMethod {
        SshAuthMethod::PrivateKey {
            path: self.dir.join(name),
        }
    }

    /// Hashed file written by `ssh-keyscan`.
    pub fn trust(&self) -> HostTrust {
        HostTrust::new(vec![self.dir.join("known_hosts")], None)
    }
}
