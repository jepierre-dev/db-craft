//! The part of a saved connection that goes to the vault, apart from the rest. The vault may wait
//! for the user as long as it likes, so a program with a window uses it from another thread.

use std::sync::Arc;

use dbcraft_core::{ConnectionConfig, EngineKind};
use uuid::Uuid;

use crate::error::StorageError;
use crate::secrets::{password_account, SecretStore};
use crate::ssh;

/// Reads the secrets of the connections, and nothing else.
#[derive(Clone)]
pub struct SecretReader(Arc<dyn SecretStore>);

/// Saves and deletes them.
#[derive(Clone)]
pub struct SecretWriter(Arc<dyn SecretStore>);

/// What the vault has to do to save or delete a connection.
#[derive(Default)]
pub struct SecretChanges {
    set: Vec<(String, String)>,
    delete: Vec<String>,
}

impl SecretChanges {
    /// `used` are the accounts of the tunnels that the connection has had until now.
    pub fn to_save(config: &ConnectionConfig, mut used: Vec<String>) -> Self {
        fn typed(secret: &Option<String>) -> Option<&str> {
            secret.as_deref().filter(|s| !s.is_empty())
        }
        let current = config.ssh.as_ref().and_then(|s| ssh::account(config.id, s));
        let mut changes = Self::default();
        if let Some(password) = typed(&config.password) {
            let account = password_account(config.id);
            changes.set.push((account, password.to_string()));
        }
        if let (Some(account), Some(secret)) = (&current, typed(&config.ssh_secret)) {
            changes.set.push((account.clone(), secret.to_string()));
        }
        used.retain(|account| current.as_ref() != Some(account));
        changes.delete = used;
        changes
    }

    pub fn to_delete(id: Uuid) -> Self {
        let mut delete = ssh::accounts(id).to_vec();
        delete.push(password_account(id));
        Self {
            set: Vec::new(),
            delete,
        }
    }

    /// The vault does not have to be bothered.
    pub fn is_empty(&self) -> bool {
        self.set.is_empty() && self.delete.is_empty()
    }
}

impl SecretWriter {
    pub fn new(secrets: Arc<dyn SecretStore>) -> Self {
        Self(secrets)
    }

    pub fn apply(&self, changes: &SecretChanges) -> Result<(), StorageError> {
        for (account, secret) in &changes.set {
            self.0.set_secret(account, secret)?;
        }
        let mut unused = changes.delete.iter();
        unused.try_for_each(|account| self.0.delete_secret(account))
    }
}

impl SecretReader {
    pub fn new(secrets: Arc<dyn SecretStore>) -> Self {
        Self(secrets)
    }

    /// Whether `config` lacks something that may be in the vault.
    pub fn are_missing(config: &ConnectionConfig) -> bool {
        let tunnel = config.ssh.as_ref();
        let uses_secret = tunnel.is_some_and(|s| ssh::account(config.id, s).is_some());
        config.engine != EngineKind::Sqlite && config.password.is_none()
            || uses_secret && config.ssh_secret.is_none()
    }

    /// Adds the stored secrets that `config` does not bring.
    pub fn resolve(&self, config: &ConnectionConfig) -> Result<ConnectionConfig, StorageError> {
        let mut hydrated = config.clone();
        // It is still in the URL until the application can move it. Here it is only told apart,
        // so that it is treated as a password: never shown, nor quoted in an error.
        if hydrated.move_url_password_to_secret() && hydrated.password.as_deref() == Some("") {
            hydrated.password = None;
        }
        if hydrated.password.is_none() {
            hydrated.password = self.0.get_password(config.id)?;
        }
        let tunnel = config.ssh.as_ref();
        let account = tunnel.and_then(|s| ssh::account(config.id, s));
        if let (None, Some(account)) = (&hydrated.ssh_secret, account) {
            hydrated.ssh_secret = self.0.get_secret(&account)?;
        }
        Ok(hydrated)
    }
}

#[cfg(test)]
mod tests {
    use dbcraft_core::SshAuthMethod;

    use super::*;
    use crate::{AppStore, MemorySecretStore};

    /// It fails whenever it is asked for anything.
    struct NoVault;

    impl SecretStore for NoVault {
        fn set_secret(&self, _: &str, _: &str) -> Result<(), StorageError> {
            Err(StorageError::Secret("cerrado".to_string()))
        }
        fn get_secret(&self, _: &str) -> Result<Option<String>, StorageError> {
            Err(StorageError::Secret("cerrado".to_string()))
        }
        fn delete_secret(&self, _: &str) -> Result<(), StorageError> {
            Err(StorageError::Secret("cerrado".to_string()))
        }
    }

    fn tunnel(auth: SshAuthMethod) -> Option<dbcraft_core::SshConfig> {
        Some(dbcraft_core::SshConfig {
            host: "bastion".to_string(),
            port: 22,
            username: "ana".to_string(),
            auth,
        })
    }

    #[test]
    fn the_vault_is_only_needed_for_secrets_that_change() {
        let store = AppStore::open_in_memory().unwrap();
        let mut config = ConnectionConfig::postgres("pg", "db", 5432, "app", "ana", None);
        let changes = |c: &ConnectionConfig, before| store.changes_to_save(c, before).unwrap();
        assert!(changes(&config, None).is_empty());

        config.password = Some("clave".to_string());
        assert_eq!(changes(&config, None).set.len(), 1);
        config.password = None;
        config.ssh = tunnel(SshAuthMethod::Password);
        store.save_details(&config).unwrap();
        config.name = "otro nombre".to_string();
        assert!(changes(&config, None).is_empty(), "the same tunnel");

        // The secret of a tunnel that is no longer used goes away, also if it is not saved yet.
        let before = config.clone();
        config.ssh = tunnel(SshAuthMethod::Agent);
        assert_eq!(changes(&config, None).delete.len(), 1);
        store.save_details(&config).unwrap();
        assert!(changes(&config, None).is_empty());
        assert_eq!(changes(&config, Some(&before)).delete.len(), 1);
    }

    #[test]
    fn it_says_when_something_may_be_in_the_vault() {
        let missing = SecretReader::are_missing;
        assert!(!missing(&ConnectionConfig::sqlite_memory("x")));
        let mut config = ConnectionConfig::postgres("pg", "db", 5432, "app", "ana", None);
        assert!(missing(&config));
        config.password = Some("clave".to_string());
        assert!(!missing(&config));
        config.ssh = tunnel(SshAuthMethod::Agent);
        assert!(!missing(&config));
        config.ssh = tunnel(SshAuthMethod::Password);
        assert!(missing(&config));
        config.ssh_secret = Some("otra".to_string());
        assert!(!missing(&config));
    }

    #[test]
    fn the_details_never_carry_a_secret_nor_need_the_vault() {
        let secrets = SecretReader::new(Arc::new(MemorySecretStore::new()));
        let store = AppStore::open_in_memory().unwrap();
        let mut config = ConnectionConfig::postgres("pg", "db", 5432, "app", "ana", None);
        config.url = Some("postgres://ana:s3cret@db/app".to_string());
        store.save_details(&config).unwrap();
        let saved = store.list_connections().unwrap().remove(0);
        assert_eq!(saved.url.as_deref(), Some("postgres://ana@db/app"));
        assert_eq!(secrets.resolve(&saved).unwrap().password, None);
        store.delete_details(config.id).unwrap();
        assert!(store.list_connections().unwrap().is_empty());
    }

    #[test]
    fn a_failing_vault_leaves_the_connection_as_it_was() {
        let dir = std::env::temp_dir().join(format!("dbcraft-secrets-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = AppStore::open_at_path(&dir.join("app.sqlite"), Arc::new(NoVault)).unwrap();
        let mut config = ConnectionConfig::postgres("pg", "db", 5432, "app", "ana", None);
        store.save_connection(&config).unwrap();
        config.name = "nuevo".to_string();
        config.password = Some("clave".to_string());
        assert!(store.save_connection(&config).is_err());
        assert!(store.delete_connection(config.id).is_err());
        let saved = store.list_connections().unwrap();
        assert_eq!((saved.len(), saved[0].name.as_str()), (1, "pg"));
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
