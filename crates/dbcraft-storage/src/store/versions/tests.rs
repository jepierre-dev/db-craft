use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread::{spawn, JoinHandle};

use super::*;
use crate::secrets::{MemorySecretStore, SecretStore};

type Other = Box<dyn FnOnce() -> JoinHandle<()> + Send>;

/// Another window starts doing something just after a password is saved or read.
#[derive(Default)]
struct Vault {
    inner: MemorySecretStore,
    other: Mutex<Option<Other>>,
    started: Mutex<Option<JoinHandle<()>>>,
}

impl Vault {
    fn start_other(&self) {
        if let Some(other) = self.other.lock().unwrap().take() {
            *self.started.lock().unwrap() = Some(other());
            // Time to do it wrong, if it could.
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
}

impl SecretStore for Vault {
    fn set_secret(&self, account: &str, secret: &str) -> Result<(), StorageError> {
        self.inner.set_secret(account, secret)?;
        self.start_other();
        Ok(())
    }
    fn get_secret(&self, account: &str) -> Result<Option<String>, StorageError> {
        self.start_other();
        self.inner.get_secret(account)
    }
    fn delete_secret(&self, account: &str) -> Result<(), StorageError> {
        self.inner.delete_secret(account)
    }
}

struct Bench(PathBuf, Arc<Vault>);

impl Bench {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("dbcraft-versions-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir, Arc::default())
    }

    fn window(&self) -> AppStore {
        AppStore::open_at_path(&self.0.join("db.sqlite"), self.1.clone()).unwrap()
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn connection(host: &str) -> ConnectionConfig {
    let password = Some(format!("para-{host}"));
    ConnectionConfig::postgres("pg", host, 5432, "app", "ana", password)
}

fn read(store: &AppStore) -> (ConnectionConfig, ConnectionVersion) {
    store.saved_connections().unwrap().remove(0)
}

fn is_changed<T: std::fmt::Debug>(result: Result<T, StorageError>) -> bool {
    matches!(result, Err(StorageError::ConnectionChanged))
}

#[test]
fn only_what_was_read_last_can_be_saved_resolved_or_deleted() {
    let bench = Bench::new();
    let (a, b) = (bench.window(), bench.window());
    let mut config = connection("viejo");
    a.save_connection_over(&config, None).unwrap();
    assert!(is_changed(b.save_connection_over(&config, None)));
    let (shown, old) = read(&a);
    config.host = Some("nuevo".into());
    config.password = Some("para-nuevo".into());
    b.save_connection_over(&config, Some(&old)).unwrap();

    assert!(is_changed(a.save_connection_over(&shown, Some(&old))));
    assert!(is_changed(a.resolve_version(&shown, Some(&old))));
    assert!(is_changed(a.delete_connection_over(config.id, Some(&old))));
    let (now, version) = read(&a);
    let ready = a.resolve_version(&now, Some(&version)).unwrap();
    assert_eq!(ready.host.as_deref(), Some("nuevo"));
    assert_eq!(ready.password.as_deref(), Some("para-nuevo"));

    a.move_connection_to_group(config.id, Some("Local"))
        .unwrap();
    let (moved, after) = read(&b);
    assert_eq!(
        (moved.group.as_deref(), &moved.host),
        (Some("Local"), &now.host)
    );
    assert!(after != version, "the other windows notice it");
    b.delete_connection_over(config.id, Some(&after)).unwrap();
    a.delete_connection_over(config.id, Some(&after)).unwrap();
    assert!(is_changed(a.save_connection_over(&moved, Some(&after))));
}

#[test]
fn nobody_sees_the_new_password_with_the_old_server() {
    let bench = Bench::new();
    let store = bench.window();
    store.save_connection(&connection("viejo")).unwrap();
    let (shown, old) = read(&store);
    let mut edited = shown.clone();
    edited.host = Some("nuevo".into());
    edited.password = Some("para-nuevo".into());

    // The other window connects with the password already changed and the server not yet.
    let (window, again, version) = (bench.window(), shown.clone(), old.clone());
    let connect =
        move || spawn(move || assert!(is_changed(window.resolve_version(&again, Some(&version)))));
    *bench.1.other.lock().unwrap() = Some(Box::new(connect));
    store.save_connection_over(&edited, Some(&old)).unwrap();
    let other = bench.1.started.lock().unwrap().take();
    other.unwrap().join().unwrap();

    // And the other way round: it saves while the password is being read.
    let (shown, version) = read(&store);
    let mut third = shown.clone();
    third.password = Some("para-otro".into());
    let (window, before) = (bench.window(), version.clone());
    let save = move || spawn(move || window.save_connection_over(&third, Some(&before)).unwrap());
    *bench.1.other.lock().unwrap() = Some(Box::new(save));
    let ready = store.resolve_version(&shown, Some(&version)).unwrap();
    assert_eq!(ready.password.as_deref(), Some("para-nuevo"));
    let other = bench.1.started.lock().unwrap().take();
    other.unwrap().join().unwrap();
}
