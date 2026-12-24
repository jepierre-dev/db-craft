use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{spawn, JoinHandle};
use std::time::{Duration, Instant};

use dbcraft_core::{ConnectionConfig, SshAuthMethod, SshConfig};

use super::*;
use crate::secrets::MemorySecretStore;

/// SQLite gives up at 5 seconds: anything close to that means waiting for the vault.
const PROMPT: Duration = Duration::from_secs(2);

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

    let begin = Instant::now();
    window.set_setting("theme", "light").unwrap();
    window.save_connection(&connection("suya")).unwrap();
    drop(bench.window());
    assert!(begin.elapsed() < PROMPT, "{:?}", begin.elapsed());
    assert!(!is_settled(&window, config.id));

    answer.send(()).unwrap();
    saving.join().unwrap().unwrap();
    assert!(is_settled(&window, config.id));
}

#[test]
fn of_two_windows_saving_the_same_the_second_to_end_has_to_look_again() {
    let bench = Bench::new();
    let window = bench.window();
    let mut config = connection("una");
    window.save_connection(&config).unwrap();
    let mut other = config.clone();
    (other.host, other.password) = (Some("otra".into()), Some("de-otra".into()));
    let (answer, saving) = bench.save_until_asked(&other);
    config.password = Some("mia".into());
    window.save_connection(&config).unwrap();

    answer.send(()).unwrap();
    let error = saving.join().unwrap().unwrap_err();
    assert!(matches!(error, StorageError::ConnectionChanged), "{error}");
    // The password is the one of the other window, and the server is not.
    let saved = window.list_connections().unwrap().remove(0);
    assert_eq!(saved.host.as_deref(), Some("db"));
    assert!(!is_settled(&window, config.id));
    window.save_connection(&other).unwrap();
    assert!(is_settled(&window, config.id));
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
