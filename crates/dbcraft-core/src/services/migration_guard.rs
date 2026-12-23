use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use uuid::Uuid;

use super::MigrationPolicy;
use crate::domain::schema::{MigrationError, MigrationRequest};
use crate::domain::{ConnectionConfig, TxState};

type SharedPolicy = Mutex<MigrationPolicy>;

/// What is known of a connection by everybody in this process.
#[derive(Default)]
struct Known {
    saved: Option<MigrationPolicy>,
    sessions: Vec<Weak<SharedPolicy>>,
}

static CONNECTIONS: Mutex<Option<HashMap<Uuid, Known>>> = Mutex::new(None);

/// The policy of an open session. Marking its connection as production or read-only applies at
/// once, even if the session is busy; removing the mark waits until somebody connects again.
#[derive(Debug)]
pub struct MigrationGuard(Arc<SharedPolicy>);

impl MigrationGuard {
    /// For a session that is about to open. `config` may be older than what was saved last, as
    /// when a console opens long after connecting, so the stricter of the two is used.
    pub fn open(config: &ConnectionConfig) -> Self {
        let mut policy = MigrationPolicy::new(config);
        let mut connections = lock(&CONNECTIONS);
        let connections = connections.get_or_insert_default();
        connections.retain(|_, known| {
            known.sessions.retain(|session| session.strong_count() > 0);
            known.saved.is_some() || !known.sessions.is_empty()
        });
        let known = connections.entry(config.id).or_default();
        if let Some(saved) = known.saved {
            policy = policy.stricter(saved);
        }
        let policy = Arc::new(Mutex::new(policy));
        known.sessions.push(Arc::downgrade(&policy));
        Self(policy)
    }

    /// Whoever saves a connection has to call this, which reaches every open session.
    pub fn connection_saved(config: &ConnectionConfig) {
        let saved = MigrationPolicy::new(config);
        let mut connections = lock(&CONNECTIONS);
        let known = connections.get_or_insert_default();
        let known = known.entry(config.id).or_default();
        known.saved = Some(saved);
        for session in known.sessions.iter().filter_map(Weak::upgrade) {
            let mut policy = lock(&session);
            *policy = policy.stricter(saved);
        }
    }

    pub fn authorize(
        &self,
        request: &MigrationRequest,
        tx_state: TxState,
    ) -> Result<(), MigrationError> {
        lock(&self.0).authorize(request, tx_state)
    }

    /// To be asked again just before making the changes final.
    pub fn allow_changes(&self) -> Result<(), String> {
        lock(&self.0).allow_changes()
    }
}

/// A policy is always complete, so one left by a thread that panicked is still valid.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tagged(config: &ConnectionConfig, tag: &str) -> ConnectionConfig {
        let mut config = config.clone();
        config.color_tag = Some(tag.to_string());
        config
    }

    #[test]
    fn restrictions_apply_at_once_and_go_away_on_reconnection() {
        let config = ConnectionConfig::sqlite_memory("x");
        let (production, local) = (tagged(&config, "prod"), tagged(&config, "local"));
        let session = MigrationGuard::open(&config);
        let other = MigrationGuard::open(&ConnectionConfig::sqlite_memory("y"));
        assert!(session.allow_changes().is_ok());

        MigrationGuard::connection_saved(&production);
        assert!(session.allow_changes().is_err());
        assert!(other.allow_changes().is_ok(), "it is another connection");
        // A console that opens now still carries the settings of when the user connected.
        let console = MigrationGuard::open(&config);
        assert!(console.allow_changes().is_err());

        MigrationGuard::connection_saved(&local);
        assert!(session.allow_changes().is_err());
        assert!(console.allow_changes().is_err());
        assert!(MigrationGuard::open(&production).allow_changes().is_err());
        assert!(MigrationGuard::open(&local).allow_changes().is_ok());

        let mut read_only = local.clone();
        read_only.read_only = true;
        let session = MigrationGuard::open(&local);
        MigrationGuard::connection_saved(&read_only);
        assert!(session
            .allow_changes()
            .unwrap_err()
            .contains("solo lectura"));
    }
}
