use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use dbcraft_core::{SshAuthMethod, SshConfig};

use super::*;
use crate::secrets::{MemorySecretStore, SecretStore};

type Halfway = Box<dyn FnOnce() + Send>;

/// The program can end just after it changes a secret, and something can happen just after one
/// is read.
#[derive(Default)]
struct Vault {
    inner: MemorySecretStore,
    ends: AtomicBool,
    after_reading: Mutex<Option<Halfway>>,
}

impl SecretStore for Vault {
    fn set_secret(&self, account: &str, secret: &str) -> Result<(), StorageError> {
        self.inner.set_secret(account, secret)?;
        if self.ends.load(Ordering::Relaxed) {
            std::panic::resume_unwind(Box::new("the program ends"));
        }
        Ok(())
    }

    fn get_secret(&self, account: &str) -> Result<Option<String>, StorageError> {
        let secret = self.inner.get_secret(account);
        let halfway = self.after_reading.lock().unwrap().take();
        if let Some(halfway) = halfway {
            halfway();
        }
        secret
    }

    fn delete_secret(&self, account: &str) -> Result<(), StorageError> {
        self.inner.delete_secret(account)
    }
}

struct Bench {
    folder: PathBuf,
    vault: Arc<Vault>,
}

impl Bench {
    fn new() -> Self {
        let folder = std::env::temp_dir().join(format!("dbcraft-resolving-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&folder).unwrap();
        let vault = Arc::default();
        Self { folder, vault }
    }

    fn start(&self) -> AppStore {
        AppStore::open_at_path(&self.folder.join("db.sqlite"), self.vault.clone()).unwrap()
    }

    fn save_and_end(&self, config: &ConnectionConfig) {
        self.vault.ends.store(true, Ordering::Relaxed);
        let store = self.start();
        catch_unwind(AssertUnwindSafe(|| store.save_connection(config))).unwrap_err();
        self.vault.ends.store(false, Ordering::Relaxed);
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn direct() -> ConnectionConfig {
    let password = Some("de-antes".to_string());
    ConnectionConfig::postgres("pg", "de-antes", 5432, "app", "ana", password)
}

fn tunnelled() -> ConnectionConfig {
    let mut config = direct();
    config.ssh = Some(SshConfig {
        host: "bastion".to_string(),
        port: 22,
        username: "ana".to_string(),
        auth: SshAuthMethod::Agent,
    });
    config
}

/// The same connection as the window lists it, without what was typed.
fn listed(config: &ConnectionConfig) -> ConnectionConfig {
    let mut listed = config.clone();
    listed.forget_secrets();
    listed
}

#[test]
fn a_save_that_ends_halfway_sends_no_password_anywhere() {
    for (saved, with_tunnel) in [
        (direct(), false),
        (direct(), true),
        (tunnelled(), false),
        (tunnelled(), true),
    ] {
        let bench = Bench::new();
        bench.start().save_connection(&saved).unwrap();
        let mut edited = if with_tunnel { tunnelled() } else { direct() };
        edited.id = saved.id;
        edited.host = Some("nuevo".into());
        edited.password = Some("nueva".into());
        bench.save_and_end(&edited);

        // The next start. The destination is still the one before, and so is the tunnel.
        let store = bench.start();
        let row = store.list_connections().unwrap().remove(0);
        assert_eq!((&row.ssh, &row.host), (&saved.ssh, &saved.host));
        for config in [&row, &listed(&edited)] {
            let error = store.resolve_saved(config).unwrap_err();
            assert!(matches!(error, StorageError::ConnectionUnsettled));
            let error = store.resolve_with_secret(config).unwrap_err();
            assert!(matches!(error, StorageError::ConnectionUnsettled));
        }

        // Saving without typing the password forgets the one that nobody knows whose it is.
        let read = store.saved_at(row.id).unwrap();
        let quick = store.save_without_vault(&row, read.as_ref()).unwrap();
        assert!(quick.is_none());
        let saved = store.save_connection_over(&row, read.as_ref()).unwrap();
        assert!(saved.forgot_secrets, "the user is told");
        assert_eq!(store.resolve_saved(&row).unwrap().password, None);
        edited.password = Some("tercera".into());
        store.save_connection(&edited).unwrap();
        let ready = store.resolve_saved(&listed(&edited)).unwrap();
        assert_eq!(ready.password.as_deref(), Some("tercera"));
        assert_eq!((ready.host, ready.ssh), (edited.host, edited.ssh));
    }
}

#[test]
fn a_saved_connection_goes_where_it_was_saved_and_not_where_the_window_says() {
    let bench = Bench::new();
    let store = bench.start();
    let saved = tunnelled();
    store.save_connection(&saved).unwrap();
    // What this window shows was changed by another one, or could not be saved.
    let mut shown = listed(&direct());
    shown.id = saved.id;
    shown.host = Some("otro".into());
    let ready = store.resolve_saved(&shown).unwrap();
    assert_eq!((ready.host, ready.ssh), (saved.host, saved.ssh));
    assert_eq!(ready.password.as_deref(), Some("de-antes"));

    // What was typed for one destination never goes to the other.
    shown.ssh_secret = Some("tecleada".into());
    let error = store.resolve_saved(&shown).unwrap_err();
    assert!(matches!(error, StorageError::ConnectionChanged));
}

#[test]
fn a_connection_saved_while_its_password_is_read_is_read_again() {
    let bench = Bench::new();
    let store = bench.start();
    let saved = direct();
    store.save_connection(&saved).unwrap();
    let mut edited = saved.clone();
    edited.host = Some("nuevo".into());
    edited.password = Some("nueva".into());
    let window = bench.start();
    let save = move || window.save_connection(&edited).unwrap();
    *bench.vault.after_reading.lock().unwrap() = Some(Box::new(save));

    let ready = store.resolve_saved(&listed(&saved)).unwrap();
    assert_eq!(ready.host.as_deref(), Some("nuevo"));
    assert_eq!(ready.password.as_deref(), Some("nueva"));
}
