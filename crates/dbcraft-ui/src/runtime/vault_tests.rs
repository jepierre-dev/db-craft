use std::sync::atomic::{AtomicUsize, Ordering};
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
        if ["conn:", "ssh-"]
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
        self.kept.set_secret(account, secret)
    }
    fn get_secret(&self, account: &str) -> Result<Option<String>, StorageError> {
        self.ask(account);
        self.kept.get_secret(account)
    }
    fn delete_secret(&self, account: &str) -> Result<(), StorageError> {
        self.ask(account);
        self.kept.delete_secret(account)
    }
}

const LONGEST: Duration = Duration::from_secs(20);

struct Scene {
    slow: Arc<SlowVault>,
    secrets: SecretReader,
    vault: Vault,
}

fn scene() -> Scene {
    let slow = Arc::new(SlowVault::default());
    Scene {
        secrets: SecretReader::new(slow.clone()),
        slow,
        vault: Vault::new(egui::Context::default()),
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
    let secrets = s.secrets.clone();
    let first = s.vault.resolve(secrets.clone(), stuck);
    let second = s.vault.resolve(secrets, other);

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
    let secrets = s.secrets.clone();
    let changes = SecretChanges::to_save(&config, Vec::new());
    s.vault
        .change(config.id, SecretWriter::new(s.slow.clone()), changes);
    let mut asking = config.clone();
    asking.password = None;
    let _read = s.vault.resolve(secrets, asking);
    s.slow.wait_until_asked(1);
    s.slow.answer();
    let saved = s.vault.wait_for_event(LONGEST);
    assert!(matches!(saved, Some(VaultEvent::Changed { result, .. }) if result.is_ok()));
    match s.vault.wait_for_event(LONGEST) {
        Some(VaultEvent::Resolved { result, .. }) => {
            assert_eq!(result.unwrap().password, config.password);
        }
        _ => panic!("no answer"),
    }
}

#[test]
fn a_read_given_up_before_its_turn_never_asks_the_user() {
    let mut s = scene();
    let config = connection(None);
    s.slow.hold(config.id);
    let secrets = s.secrets.clone();
    let _first = s.vault.resolve(secrets.clone(), config.clone());
    let second = s.vault.resolve(secrets.clone(), config.clone());
    let third = s.vault.resolve(secrets, config);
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
