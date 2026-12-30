use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{spawn, JoinHandle};

use dbcraft_core::{ConnectionConfig, SshAuthMethod, SshConfig};

use super::*;
use crate::secrets::MemorySecretStore;

/// Asks the user before saving a secret: it says so, and waits for the answer.
#[derive(Default)]
struct Asking {
    inner: MemorySecretStore,
    question: Mutex<Option<(Sender<()>, Receiver<()>)>>,
    refused: Mutex<Option<&'static str>>,
}

impl SecretStore for Asking {
    fn set_secret(&self, account: &str, secret: &str) -> Result<(), StorageError> {
        let question = self.question.lock().unwrap().take();
        if let Some((asked, answer)) = question {
            asked.send(()).unwrap();
            answer.recv().unwrap();
        }
        let refused = *self.refused.lock().unwrap();
        if refused.is_some_and(|start| account.starts_with(start)) {
            return Err(StorageError::Secret("denegado".into()));
        }
        self.inner.set_secret(account, secret)
    }

    fn get_secret(&self, account: &str) -> Result<Option<String>, StorageError> {
        self.inner.get_secret(account)
    }

    fn delete_secret(&self, account: &str) -> Result<(), StorageError> {
        self.inner.delete_secret(account)
    }
}

struct Bench {
    folder: PathBuf,
    vault: Arc<Asking>,
}

impl Bench {
    fn new() -> Self {
        let folder = std::env::temp_dir().join(format!("dbcraft-saving-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&folder).unwrap();
        let vault = Arc::default();
        Self { folder, vault }
    }

    fn window(&self) -> AppStore {
        AppStore::open_at_path(&self.folder.join("db.sqlite"), self.vault.clone()).unwrap()
    }

    /// Another window starts saving it, and is left waiting for the user.
    fn save_until_asked(&self, config: &ConnectionConfig) -> (Sender<()>, Saving) {
        let (asked, wait) = channel();
        let (answer, answered) = channel();
        *self.vault.question.lock().unwrap() = Some((asked, answered));
        let (window, config) = (self.window(), config.clone());
        let saving = spawn(move || window.save_connection(&config));
        wait.recv().unwrap();
        (answer, saving)
    }
}

type Saving = JoinHandle<Result<(), StorageError>>;

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn connection(password: &str) -> ConnectionConfig {
    let password = Some(password.to_string());
    ConnectionConfig::postgres("pg", "db", 5432, "app", "ana", password)
}

fn is_settled(store: &AppStore, id: Uuid) -> bool {
    store.connection_version(id).unwrap().is_settled()
}

#[test]
fn a_vault_that_asks_blocks_nobody_else() {
    let bench = Bench::new();
    let window = bench.window();
    let mut config = connection("una");
    window.save_connection(&config).unwrap();
    config.password = Some("otra".into());
    let (answer, saving) = bench.save_until_asked(&config);

    // The vault is answered later, so if any of this had to wait for it, SQLite would give up.
    window.set_setting("theme", "light").unwrap();
    window.save_connection(&connection("suya")).unwrap();
    drop(bench.window());
    assert!(!is_settled(&window, config.id));

    answer.send(()).unwrap();
    saving.join().unwrap().unwrap();
    assert!(is_settled(&window, config.id));
}

#[test]
fn two_windows_never_save_the_same_at_once() {
    let bench = Bench::new();
    let window = bench.window();
    let mut config = connection("una");
    window.save_connection(&config).unwrap();
    let read = window.saved_at(config.id).unwrap();
    let mut other = config.clone();
    (other.host, other.password) = (Some("otra".into()), Some("de-otra".into()));
    let (answer, saving) = bench.save_until_asked(&other);

    config.password = Some("mia".into());
    let is_busy = |result| matches!(result, Err(StorageError::ConnectionBusy));
    assert!(is_busy(window.save_connection(&config)));
    assert!(is_busy(window.delete_connection(config.id)));
    let moved = window.move_connection_to_group(config.id, Some("Local"));
    assert!(is_busy(moved.map(drop)));
    config.password = None;
    assert!(is_busy(window.resolve_saved(&config).map(drop)));
    assert!(!is_settled(&window, config.id), "the mark is still there");

    answer.send(()).unwrap();
    saving.join().unwrap().unwrap();
    let ready = window.resolve_saved(&config).unwrap();
    assert_eq!(ready.host.as_deref(), Some("otra"));
    assert_eq!(ready.password.as_deref(), Some("de-otra"));
    // And what this window read is no longer valid.
    let result = window.save_connection_over(&config, read.as_ref());
    assert!(matches!(result, Err(StorageError::ConnectionChanged)));
}

/// Whoever has been waiting finds everything written, also what is undone after an error.
#[test]
fn the_turn_passes_only_when_nothing_is_left_to_write() {
    for refused in [None, Some("conn:")].repeat(10) {
        let bench = Bench::new();
        let window = bench.window();
        let mut config = connection("una");
        window.save_connection(&config).unwrap();
        config.host = Some("otra".into());
        config.password = Some("de-otra".into());
        let (answer, saving) = bench.save_until_asked(&config);
        *bench.vault.refused.lock().unwrap() = refused;
        assert!(window.lock_connection(config.id).is_err());

        answer.send(()).unwrap();
        let lock = loop {
            match window.lock_connection(config.id) {
                Err(StorageError::ConnectionBusy) => {}
                lock => break lock.unwrap(),
            }
        };
        assert!(is_settled(&window, config.id), "{refused:?}");
        let host = window.list_connections().unwrap().remove(0).host;
        let expected = if refused.is_some() { "db" } else { "otra" };
        assert_eq!(host.as_deref(), Some(expected));
        drop(lock);
        assert_eq!(saving.join().unwrap().is_err(), refused.is_some());
    }
}

#[test]
fn an_earlier_version_that_saves_meanwhile_is_noticed() {
    let bench = Bench::new();
    let window = bench.window();
    let mut config = connection("una");
    window.save_connection(&config).unwrap();
    config.host = Some("otra".into());
    config.password = Some("de-otra".into());
    let (answer, saving) = bench.save_until_asked(&config);
    let as_earlier = "UPDATE connections SET host = 'antigua', updated_at = 'despues'";
    window.conn.execute(as_earlier, []).unwrap();
    answer.send(()).unwrap();
    let error = saving.join().unwrap().unwrap_err();
    assert!(matches!(error, StorageError::SavedHalfway(_)), "{error}");
    let saved = window.list_connections().unwrap().remove(0);
    assert_eq!(saved.host.as_deref(), Some("antigua"));
    assert!(!is_settled(&window, config.id));
}

#[test]
fn moving_to_a_group_leaves_a_connection_left_halfway_as_it_was() {
    let bench = Bench::new();
    let window = bench.window();
    let config = connection("una");
    window.save_connection(&config).unwrap();
    let mark = "INSERT INTO connection_saves VALUES ('x', ?1)";
    let id = config.id.to_string();
    window.conn.execute(mark, [id]).unwrap();
    let (before, after) = window
        .move_connection_to_group(config.id, Some("Local"))
        .unwrap()
        .unwrap();
    assert!(before != after && !is_settled(&window, config.id));
    let kept = bench.vault.inner.get_password(config.id).unwrap();
    assert_eq!(kept.as_deref(), Some("una"));
    let saved = window.list_connections().unwrap().remove(0);
    assert_eq!(
        (saved.group.as_deref(), saved.host),
        (Some("Local"), config.host)
    );
    let error = window.resolve_saved(&listed(&window)).unwrap_err();
    assert!(matches!(error, StorageError::ConnectionUnsettled));
}

fn listed(store: &AppStore) -> ConnectionConfig {
    store.list_connections().unwrap().remove(0)
}

#[test]
fn only_a_save_that_changed_some_secret_stays_unsettled() {
    let bench = Bench::new();
    let window = bench.window();
    let mut config = connection("una");
    window.save_connection(&config).unwrap();
    config.password = Some("otra".into());
    config.ssh = Some(SshConfig {
        host: "bastion".to_string(),
        port: 22,
        username: "ana".to_string(),
        auth: SshAuthMethod::Password,
    });
    config.ssh_secret = Some("del-tunel".into());

    let refuse = |start| *bench.vault.refused.lock().unwrap() = start;
    refuse(Some("ssh-password"));
    window.save_connection(&config).unwrap_err();
    assert!(is_settled(&window, config.id), "nothing changed");
    refuse(Some("tunnel-database"));
    window.save_connection(&config).unwrap_err();
    assert!(!is_settled(&window, config.id), "half of it did");
    // Starting again does not make it right.
    assert!(!is_settled(&bench.window(), config.id));

    refuse(None);
    window.save_connection(&config).unwrap();
    assert!(is_settled(&window, config.id));
    window.delete_connection(config.id).unwrap();
    let left = "SELECT COUNT(*) FROM connection_saves";
    let left: i64 = window.conn.query_row(left, [], |r| r.get(0)).unwrap();
    assert_eq!(left, 0);
}
