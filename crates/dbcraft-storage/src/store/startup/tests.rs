use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use dbcraft_core::{ConnectionConfig, SshAuthMethod, SshConfig};

use super::*;
use crate::secrets::{MemorySecretStore, SecretStore};

#[derive(Default)]
struct Counting {
    inner: MemorySecretStore,
    asked: AtomicUsize,
}

impl SecretStore for Counting {
    fn set_secret(&self, account: &str, secret: &str) -> Result<(), StorageError> {
        self.asked.fetch_add(1, Ordering::Relaxed);
        self.inner.set_secret(account, secret)
    }
    fn get_secret(&self, account: &str) -> Result<Option<String>, StorageError> {
        self.asked.fetch_add(1, Ordering::Relaxed);
        self.inner.get_secret(account)
    }
    fn delete_secret(&self, account: &str) -> Result<(), StorageError> {
        self.asked.fetch_add(1, Ordering::Relaxed);
        self.inner.delete_secret(account)
    }
}

struct Folder(PathBuf, Arc<Counting>);

impl Folder {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("dbcraft-startup-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir, Arc::default())
    }

    fn start(&self) -> AppStore {
        AppStore::open_unprotected(&self.0.join("db.sqlite"), self.1.clone()).unwrap()
    }

    fn asked(&self) -> usize {
        self.1.asked.swap(0, Ordering::Relaxed)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn connection(tunnel: bool) -> ConnectionConfig {
    let password = Some("clave".to_string());
    let mut config = ConnectionConfig::postgres("pg", "db", 5432, "app", "ana", password);
    config.ssh = tunnel.then(|| SshConfig {
        host: "bastion".to_string(),
        port: 22,
        username: "ana".to_string(),
        auth: SshAuthMethod::Agent,
    });
    config
}

#[test]
fn a_start_with_nothing_to_move_never_asks_the_vault() {
    let folder = Folder::new();
    let store = folder.start();
    assert_eq!(store.protect_without_vault(), None);
    store.save_connection(&connection(true)).unwrap();
    store.save_connection(&connection(false)).unwrap();
    // The history needs no vault.
    let dirty = "INSERT INTO query_history
         (connection_name, engine, sql, executed_at, elapsed_ms, success)
         VALUES ('x', 'postgres', 'CREATE ROLE x PASSWORD ''inventada''', '', 1, 1);
         PRAGMA user_version = 0;";
    store.conn.execute_batch(dirty).unwrap();
    drop(store);
    folder.asked();

    let store = folder.start();
    assert_eq!(store.protect_without_vault(), None);
    assert_eq!(folder.asked(), 0);
    let history = store.list_history(None, 10).unwrap();
    assert!(!history[0].sql.contains("inventada"));
}

#[test]
fn what_has_to_be_moved_is_listed_and_waits_for_another_thread() {
    type Dirty = fn(Uuid) -> String;
    let cases: [(bool, bool, Dirty); 6] = [
        (false, true, |id| {
            format!("UPDATE connections SET url = 'postgres://a:clave@db/app' WHERE id = '{id}'")
        }),
        (false, true, |id| {
            format!("UPDATE connections SET url = 'host=db password=clave' WHERE id = '{id}'")
        }),
        (true, true, |id| {
            format!("UPDATE connections SET tunnel_target = NULL WHERE id = '{id}'")
        }),
        (true, true, |id| {
            format!("UPDATE connections SET has_password = 1 WHERE id = '{id}'")
        }),
        // Its tunnel was removed, and a password of it stayed in the vault.
        (false, true, |id| {
            format!("INSERT INTO deleted_tunnels VALUES ('{id}')")
        }),
        (true, false, |id| {
            format!("DELETE FROM connections WHERE id = '{id}'")
        }),
    ];
    for (tunnel, is_listed, dirty) in cases {
        let folder = Folder::new();
        let config = connection(tunnel);
        let store = folder.start();
        store.save_connection(&config).unwrap();
        store.save_connection(&connection(true)).unwrap();
        store.conn.execute_batch(&dirty(config.id)).unwrap();
        drop(store);
        folder.asked();

        let store = folder.start();
        let waiting = store.protect_without_vault();
        assert_eq!(
            waiting,
            Some(is_listed.then_some(config.id).into_iter().collect())
        );
        assert_eq!(folder.asked(), 0);
        let source = store.source().unwrap();
        let other = std::thread::spawn(move || source.open().unwrap().protect_secrets());
        other.join().unwrap();
        assert!(folder.asked() > 0);
        assert_eq!(store.protect_without_vault(), None);
    }
}
