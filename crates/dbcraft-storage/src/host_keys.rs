use std::path::PathBuf;

use chrono::Utc;
use dbcraft_core::{HostFingerprint, HostKeyStore};
use rusqlite::{params, Connection, OptionalExtension};

use crate::error::StorageError;

pub(crate) const HOST_KEYS_SCHEMA: &str = r#"
    CREATE TABLE IF NOT EXISTS ssh_host_keys (
        host TEXT NOT NULL,
        port INTEGER NOT NULL,
        algorithm TEXT NOT NULL,
        sha256 TEXT NOT NULL,
        created_at TEXT NOT NULL,
        PRIMARY KEY (host, port)
    );
"#;

/// SSH servers the user has accepted, one fingerprint per host and port. They are public data:
/// what matters is that nobody replaces them unnoticed.
///
/// It opens the database on each call, so it can be used from any thread but the one of the UI.
#[derive(Debug, Clone)]
pub struct SshHostKeys {
    path: PathBuf,
}

impl SshHostKeys {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self { path }
    }

    /// Forgets a server whose key has changed for a legitimate reason. The next connection asks
    /// again whether to trust it. Returns whether there was anything to forget.
    pub fn forget(&self, host: &str, port: u16) -> Result<bool, StorageError> {
        let deleted = self.open()?.execute(
            "DELETE FROM ssh_host_keys WHERE host = ?1 AND port = ?2",
            params![normalized(host), port],
        )?;
        Ok(deleted > 0)
    }

    fn open(&self) -> Result<Connection, StorageError> {
        Ok(Connection::open(&self.path)?)
    }

    fn find(&self, host: &str, port: u16) -> Result<Option<HostFingerprint>, StorageError> {
        let found = self.open()?.query_row(
            "SELECT algorithm, sha256 FROM ssh_host_keys WHERE host = ?1 AND port = ?2",
            params![normalized(host), port],
            |row| {
                Ok(HostFingerprint {
                    algorithm: row.get(0)?,
                    sha256: row.get(1)?,
                })
            },
        );
        Ok(found.optional()?)
    }

    fn add(&self, host: &str, port: u16, key: &HostFingerprint) -> Result<(), StorageError> {
        // Never an update: two windows may be accepting different keys at the same time.
        self.open()?.execute(
            "INSERT INTO ssh_host_keys (host, port, algorithm, sha256, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (host, port) DO NOTHING",
            params![
                normalized(host),
                port,
                key.algorithm,
                key.sha256,
                Utc::now().to_rfc3339()
            ],
        )?;
        Ok(())
    }
}

impl HostKeyStore for SshHostKeys {
    fn trusted(&self, host: &str, port: u16) -> Result<Vec<HostFingerprint>, String> {
        let found = self.find(host, port).map_err(|e| e.to_string())?;
        Ok(found.into_iter().collect())
    }

    fn trust(&self, host: &str, port: u16, fingerprint: &HostFingerprint) -> Result<(), String> {
        self.add(host, port, fingerprint)
            .map_err(|e| e.to_string())?;
        match self.find(host, port).map_err(|e| e.to_string())? {
            Some(saved) if saved == *fingerprint => Ok(()),
            _ => Err(format!(
                "ya hay otra huella guardada para {host}:{port}. Bórrala antes si el cambio es \
                 legítimo"
            )),
        }
    }
}

fn normalized(host: &str) -> String {
    host.trim().to_lowercase()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::{AppStore, MemorySecretStore};

    fn key(sha256: &str) -> HostFingerprint {
        HostFingerprint {
            algorithm: "ssh-ed25519".to_string(),
            sha256: sha256.to_string(),
        }
    }

    #[test]
    fn a_saved_fingerprint_is_never_replaced() {
        let dir = std::env::temp_dir().join(format!("dbcraft-hosts-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app.sqlite");
        let app = AppStore::open_at_path(&path, Arc::new(MemorySecretStore::new())).unwrap();
        let hosts = app.host_keys().unwrap();

        assert_eq!(hosts.trusted("bastion", 22).unwrap(), []);
        hosts.trust("Bastion", 22, &key("SHA256:uno")).unwrap();
        hosts.trust("bastion", 22, &key("SHA256:uno")).unwrap();
        let error = hosts.trust("bastion", 22, &key("SHA256:dos")).unwrap_err();
        assert!(error.contains("ya hay otra huella"), "{error}");

        // It survives, and only applies to that port.
        let hosts = SshHostKeys::new(path);
        assert_eq!(hosts.trusted("BASTION", 22).unwrap(), [key("SHA256:uno")]);
        assert_eq!(hosts.trusted("bastion", 2222).unwrap(), []);

        assert!(hosts.forget("Bastion", 22).unwrap());
        assert!(!hosts.forget("bastion", 22).unwrap());
        hosts.trust("bastion", 22, &key("SHA256:dos")).unwrap();
        assert_eq!(hosts.trusted("bastion", 22).unwrap(), [key("SHA256:dos")]);

        drop(app);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_store_in_memory_has_nowhere_to_keep_them() {
        assert!(AppStore::open_in_memory().unwrap().host_keys().is_none());
    }
}
