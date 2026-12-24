use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};

use dbcraft_storage::{MemorySecretStore, SecretStore};

use super::*;

/// Vault that shows a question and waits for somebody to answer it.
#[derive(Default)]
pub(crate) struct SlowVault {
    pub kept: MemorySecretStore,
    /// Accounts whose question nobody answers yet.
    unanswered: Mutex<Vec<String>>,
    answered: Condvar,
    /// The user says no to every change.
    pub refuses: AtomicBool,
    /// It deletes nothing.
    pub keeps: AtomicBool,
    /// Questions about connections. The consoles read their key whenever they need it.
    pub asked: AtomicUsize,
}

impl SlowVault {
    /// From now on, whatever has to do with `account` waits.
    pub fn hold(&self, account: impl ToString) {
        self.unanswered.lock().unwrap().push(account.to_string());
    }

    pub fn answer(&self) {
        self.unanswered.lock().unwrap().clear();
        self.answered.notify_all();
    }

    pub fn wait_until_asked(&self, times: usize) {
        while self.asked.load(Ordering::SeqCst) < times {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn ask(&self, account: &str) {
        if ["conn:", "tunnel-", "ssh-"]
            .iter()
            .any(|kind| account.starts_with(kind))
        {
            self.asked.fetch_add(1, Ordering::SeqCst);
        }
        let waits = |held: &mut Vec<String>| held.iter().any(|h| account.contains(h.as_str()));
        let held = self.unanswered.lock().unwrap();
        drop(self.answered.wait_while(held, waits).unwrap());
    }
}

impl SecretStore for SlowVault {
    fn set_secret(&self, account: &str, secret: &str) -> Result<(), StorageError> {
        self.ask(account);
        if self.refuses.load(Ordering::SeqCst) {
            return Err(StorageError::Secret("denegado".to_string()));
        }
        self.kept.set_secret(account, secret)
    }
    fn get_secret(&self, account: &str) -> Result<Option<String>, StorageError> {
        self.ask(account);
        self.kept.get_secret(account)
    }
    fn delete_secret(&self, account: &str) -> Result<(), StorageError> {
        self.ask(account);
        if self.keeps.load(Ordering::SeqCst) {
            return Err(StorageError::Secret("denegado".to_string()));
        }
        self.kept.delete_secret(account)
    }
}

const LONGEST: Duration = Duration::from_secs(20);

struct Scene {
    slow: Arc<SlowVault>,
    store: AppStore,
    source: StoreSource,
    vault: Vault,
    folder: std::path::PathBuf,
}

fn scene() -> Scene {
    let slow = Arc::new(SlowVault::default());
    let folder = std::env::temp_dir().join(format!("dbcraft-vault-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&folder).unwrap();
    let store = AppStore::open_at_path(&folder.join("db.sqlite"), slow.clone()).unwrap();
    Scene {
        slow,
        source: store.source().unwrap(),
        store,
        vault: Vault::new(egui::Context::default()),
        folder,
    }
}

impl Scene {
    fn read(&mut self, config: ConnectionConfig) -> PendingRead {
        let source = self.source.clone();
        self.vault.resolve(source, config, Details::Saved)
    }
}

impl Drop for Scene {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn connection(password: Option<&str>) -> ConnectionConfig {
    let password = password.map(str::to_string);
    ConnectionConfig::postgres("pg", "db", 5432, "app", "ana", password)
}

#[test]
fn a_question_without_an_answer_only_stops_its_connection() {
    let mut s = scene();
    let (stuck, other) = (connection(None), connection(None));
    s.slow.kept.set_password(stuck.id, "una").unwrap();
    s.slow.kept.set_password(other.id, "otra").unwrap();
    s.slow.hold(stuck.id);
    let first = s.read(stuck);
    let second = s.read(other);

    let next = |expected: &PendingRead, password: &str| match s.vault.wait_for_event(LONGEST) {
        Some(VaultEvent::Resolved { request, result }) => {
            assert_eq!(request, expected.request);
            assert_eq!(result.unwrap().password.as_deref(), Some(password));
        }
        _ => panic!("no answer"),
    };
    next(&second, "otra");
    s.slow.answer();
    next(&first, "una");
}

#[test]
fn what_is_read_after_saving_is_what_was_saved() {
    let mut s = scene();
    let config = connection(Some("nueva"));
    s.slow.hold(config.id);
    let (source, saving) = (s.source.clone(), config.clone());
    let save = move |store: &AppStore| Chain::default().save(store, &saving);
    s.vault.change(config.id, source, save);
    let mut asking = config.clone();
    asking.password = None;
    asking.host = Some("lo que muestra la ventana".to_string());
    let _read = s.read(asking);
    s.slow.wait_until_asked(1);
    // Nobody holds the database meanwhile.
    s.store.set_setting("theme", "light").unwrap();
    s.slow.answer();
    let saved = s.vault.wait_for_event(LONGEST);
    assert!(matches!(saved, Some(VaultEvent::Changed { result, .. }) if result.is_ok()));
    match s.vault.wait_for_event(LONGEST) {
        Some(VaultEvent::Resolved { result, .. }) => {
            let ready = result.unwrap();
            assert_eq!((ready.password, ready.host), (config.password, config.host));
        }
        _ => panic!("no answer"),
    }
}

#[test]
fn a_read_given_up_before_its_turn_never_asks_the_user() {
    let mut s = scene();
    let config = connection(None);
    s.slow.hold(config.id);
    let _first = s.read(config.clone());
    let second = s.read(config.clone());
    let third = s.read(config);
    s.slow.wait_until_asked(1);
    drop(second);
    s.slow.answer();
    s.vault.wait_for_event(LONGEST).expect("the first");
    match s.vault.wait_for_event(LONGEST) {
        Some(VaultEvent::Resolved { request, .. }) => assert_eq!(request, third.request),
        _ => panic!("no answer"),
    }
    assert_eq!(s.slow.asked.load(Ordering::SeqCst), 2);
}
