use std::sync::atomic::{AtomicUsize, Ordering};

use dbcraft_core::SshAuthMethod;

use super::*;
use crate::{AppStore, MemorySecretStore};

/// It fails whenever it is asked for anything.
#[derive(Default)]
struct NoVault(AtomicUsize);

impl NoVault {
    fn fail<T>(&self) -> Result<T, StorageError> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Err(StorageError::Secret("cerrado".to_string()))
    }
}

impl SecretStore for NoVault {
    fn set_secret(&self, _: &str, _: &str) -> Result<(), StorageError> {
        self.fail()
    }
    fn get_secret(&self, _: &str) -> Result<Option<String>, StorageError> {
        self.fail()
    }
    fn delete_secret(&self, _: &str) -> Result<(), StorageError> {
        self.fail()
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

fn direct() -> ConnectionConfig {
    ConnectionConfig::postgres("pg", "db", 5432, "app", "ana", None)
}

#[test]
fn the_vault_is_only_needed_for_secrets_that_change() {
    let store = AppStore::open_in_memory().unwrap();
    let mut config = direct();
    let saved = |c: &ConnectionConfig| {
        let read = store.saved_at(c.id).unwrap();
        store
            .save_without_vault(c, read.as_ref())
            .unwrap()
            .is_some()
    };
    assert!(saved(&config));
    config.name = "otro nombre".to_string();
    assert!(saved(&config));
    config.password = Some("clave".to_string());
    assert!(!saved(&config), "a new password");
    config.password = None;
    config.ssh = tunnel(SshAuthMethod::Password);
    assert!(!saved(&config), "its password goes to another account");

    store.save_connection(&config).unwrap();
    config.name = "tercero".to_string();
    assert!(saved(&config), "the same tunnel");
    config.ssh = tunnel(SshAuthMethod::Agent);
    assert!(!saved(&config), "the secret of the tunnel goes away");
    store.save_connection(&config).unwrap();
    assert!(saved(&config));
    config.ssh = None;
    assert!(!saved(&config));
    assert_eq!(store.list_connections().unwrap()[0].name, "tercero");
}

#[test]
fn it_says_when_something_may_be_in_the_vault() {
    let missing = SecretReader::are_missing;
    assert!(!missing(&ConnectionConfig::sqlite_memory("x")));
    let mut config = direct();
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
fn a_password_in_the_url_is_a_password_that_changes() {
    let store = AppStore::open_in_memory().unwrap();
    let mut config = direct();
    config.url = Some("postgres://ana:s3cret@db/app".to_string());
    assert!(store.save_without_vault(&config, None).unwrap().is_none());
    assert!(store.list_connections().unwrap().is_empty());
    store.save_connection(&config).unwrap();
    let saved = store.list_connections().unwrap().remove(0);
    assert_eq!(saved.url.as_deref(), Some("postgres://ana@db/app"));
    let ready = store.resolve_saved(&saved).unwrap();
    assert_eq!(ready.password.as_deref(), Some("s3cret"));
}

#[test]
fn a_failing_vault_leaves_the_connection_as_it_was() {
    let dir = std::env::temp_dir().join(format!("dbcraft-secrets-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let vault = Arc::new(NoVault::default());
    let store = AppStore::open_at_path(&dir.join("app.sqlite"), vault.clone()).unwrap();
    let mut config = direct();
    store.save_connection(&config).unwrap();
    assert_eq!(vault.0.load(Ordering::Relaxed), 0);
    config.name = "nuevo".to_string();
    config.password = Some("clave".to_string());
    assert!(store.save_connection(&config).is_err());
    assert!(store.delete_connection(config.id).is_err());
    let saved = store.list_connections().unwrap();
    assert_eq!((saved.len(), saved[0].name.as_str()), (1, "pg"));
    assert!(store.connection_version(config.id).unwrap().is_settled());
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn deleting_empties_every_account() {
    let secrets = MemorySecretStore::new();
    let id = Uuid::new_v4();
    let accounts = [
        format!("conn:{id}"),
        format!("tunnel-database:{id}"),
        format!("ssh-password:{id}"),
        format!("ssh-passphrase:{id}"),
    ];
    for account in &accounts {
        secrets.set_secret(account, "clave").unwrap();
    }
    SecretChanges::to_delete(id, None).apply(&secrets).unwrap();
    for account in &accounts {
        assert_eq!(secrets.get_secret(account).unwrap(), None, "{account}");
    }
}
