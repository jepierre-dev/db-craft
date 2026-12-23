pub mod agent;
pub mod keys;
pub mod postgres_client;
pub mod postgres_server;
pub mod server;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dbcraft_core::{HostFingerprint, HostKeyStore, SshAuthMethod, SshConfig, SshError};
use dbcraft_ssh::{HostTrust, SshTunnel, TunnelOptions};

use server::TestServer;

pub const USER: &str = "ana";
pub const PASSWORD: &str = "clave-secreta";

pub fn config(server: &TestServer, auth: SshAuthMethod) -> SshConfig {
    SshConfig {
        host: "127.0.0.1".into(),
        port: server.port,
        username: USER.into(),
        auth,
    }
}

/// Connects with the right password to a server that is already trusted.
pub async fn connect(server: &TestServer) -> SshTunnel {
    connect_with(server, SshAuthMethod::Password, Some(PASSWORD))
        .await
        .unwrap()
}

pub async fn connect_with(
    server: &TestServer,
    auth: SshAuthMethod,
    secret: Option<&str>,
) -> Result<SshTunnel, SshError> {
    let options = TunnelOptions::default();
    SshTunnel::connect(&config(server, auth), secret, &server.trust(), &options).await
}

pub fn error<T>(result: Result<T, SshError>) -> SshError {
    match result {
        Ok(_) => panic!("it should have failed"),
        Err(e) => e,
    }
}

/// Fails instead of hanging the whole run.
pub async fn soon<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(5), future)
        .await
        .expect("it took too long")
}

#[derive(Default)]
pub struct MemoryStore(Mutex<Vec<(String, u16, HostFingerprint)>>);

impl MemoryStore {
    pub fn trusting(host: &str, port: u16, key: HostFingerprint) -> HostTrust {
        let store = Self::default();
        store.trust(host, port, &key).unwrap();
        HostTrust::new(Vec::new(), Some(Arc::new(store)))
    }
}

impl HostKeyStore for MemoryStore {
    fn trusted(&self, host: &str, port: u16) -> Result<Vec<HostFingerprint>, String> {
        let saved = self.0.lock().unwrap();
        let of_host = saved.iter().filter(|(h, p, _)| h == host && *p == port);
        Ok(of_host.map(|(_, _, key)| key.clone()).collect())
    }

    fn trust(&self, host: &str, port: u16, key: &HostFingerprint) -> Result<(), String> {
        if !self.trusted(host, port)?.is_empty() {
            return Err("ya hay otra huella guardada".into());
        }
        let mut saved = self.0.lock().unwrap();
        saved.push((host.into(), port, key.clone()));
        Ok(())
    }
}

pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let unique = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("dbcraft-ssh-test-{}-{unique}", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn write(&self, name: &str, contents: &str) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, contents).unwrap();
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
