use std::path::PathBuf;
use std::sync::Arc;

use dbcraft_core::{HostFingerprint, HostKeyStore, TunnelProvider};
use dbcraft_ssh::{HostTrust, SshTunnels, TunnelOptions};
use dbcraft_storage::{AppStore, SshHostKeys};

/// Tunnels to the servers the user already trusts, decided by the same code as in the app. There
/// is nobody here to ask about a new one, so it is an error.
pub fn tunnels(store: &AppStore, known_hosts: Option<PathBuf>) -> Arc<dyn TunnelProvider> {
    let saved = store.host_keys().map(ReadOnly);
    let saved = saved.map(|keys| Arc::new(keys) as Arc<dyn HostKeyStore>);
    let trust = HostTrust::new(known_hosts.into_iter().collect(), saved);
    Arc::new(SshTunnels::new(trust, TunnelOptions::default()))
}

/// The fingerprints accepted in the app, for someone who cannot add any.
struct ReadOnly(SshHostKeys);

impl HostKeyStore for ReadOnly {
    fn trusted(&self, host: &str, port: u16) -> Result<Vec<HostFingerprint>, String> {
        self.0.trusted(host, port)
    }

    fn trust(&self, _: &str, _: u16, _: &HostFingerprint) -> Result<(), String> {
        Err("solo se puede confiar en un servidor desde DB Craft".to_string())
    }
}
