use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::thread::{sleep as sleep_thread, spawn};
use std::time::Duration;

use dbcraft_storage::{MemorySecretStore, SecretStore};

use super::*;

const LIMIT: Duration = Duration::from_secs(15);

type Act = Box<dyn FnOnce() + Send>;

/// The vault of both programs. It can do something right before giving a secret, and stop in
/// the middle of saving one.
#[derive(Default)]
struct Vault {
    inner: MemorySecretStore,
    before_reading: Mutex<Vec<Act>>,
    pause_after_saving: Mutex<Option<(Sender<()>, Duration)>>,
}

impl SecretStore for Vault {
    fn set_secret(&self, account: &str, secret: &str) -> Result<(), StorageError> {
        self.inner.set_secret(account, secret)?;
        if let Some((saved, pause)) = self.pause_after_saving.lock().unwrap().take() {
            saved.send(()).unwrap();
            sleep_thread(pause);
        }
        Ok(())
    }

    fn get_secret(&self, account: &str) -> Result<Option<String>, StorageError> {
        let act = self.before_reading.lock().unwrap().pop();
        if let Some(act) = act {
            act();
        }
        self.inner.get_secret(account)
    }

    fn delete_secret(&self, account: &str) -> Result<(), StorageError> {
        self.inner.delete_secret(account)
    }
}

struct Bench {
    folder: PathBuf,
    vault: Arc<Vault>,
    config: ConnectionConfig,
}

impl Bench {
    fn new() -> Self {
        let folder = std::env::temp_dir().join(format!("dbcraft-gate-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&folder).unwrap();
        let mut config = ConnectionConfig::postgres("shop", "old", 5432, "app", "ana", None);
        config.password = Some("clave-1".to_string());
        let bench = Self {
            folder,
            vault: Arc::default(),
            config,
        };
        let app = bench.app();
        app.save_connection(&bench.config).unwrap();
        app.set_agents_enabled(true).unwrap();
        let level = AgentAccess::Schema;
        app.set_agent_access(bench.config.id, level).unwrap();
        bench
    }

    fn app(&self) -> AppStore {
        AppStore::open_at_path(&self.folder.join("db.sqlite"), self.vault.clone()).unwrap()
    }

    fn gate(&self) -> Gate {
        let path = self.folder.join("db.sqlite");
        Gate::new(AppStore::open_as_guest(&path, self.vault.clone()).unwrap())
    }

    async fn unlock(&self) -> Result<ConnectionConfig, CallError> {
        let gate = self.gate();
        gate.unlock(&self.config, AgentAccess::Schema, LIMIT).await
    }

    /// The connection as the user edits it for the time number `n`.
    fn edited(&self, n: u32, change: impl Fn(&mut ConnectionConfig)) -> ConnectionConfig {
        let mut config = self.config.clone();
        config.password = Some(format!("clave-{n}"));
        change(&mut config);
        config
    }

    fn save_before_reading(&self, configs: Vec<ConnectionConfig>) {
        let acts = configs.into_iter().rev().map(|config| {
            let app = self.app();
            Box::new(move || app.save_connection(&config).unwrap()) as Act
        });
        let acts = acts.collect();
        *self.vault.before_reading.lock().unwrap() = acts;
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn login(config: &ConnectionConfig) -> (Option<&str>, Option<&str>, Option<&str>) {
    let ConnectionConfig {
        host,
        username,
        password,
        ..
    } = config;
    (host.as_deref(), username.as_deref(), password.as_deref())
}

#[tokio::test]
async fn a_password_never_goes_to_another_version_of_the_connection() {
    let bench = Bench::new();
    let ready = bench.unlock().await.unwrap();
    assert_eq!(login(&ready), (Some("old"), Some("ana"), Some("clave-1")));

    // Another user of the same database: it starts again, with everything new.
    let change = |c: &mut ConnectionConfig| c.username = Some("eva".to_string());
    bench.save_before_reading(vec![bench.edited(2, change)]);
    let ready = bench.unlock().await.unwrap();
    assert_eq!(login(&ready), (Some("old"), Some("eva"), Some("clave-2")));

    // Another database is not the one that was checked.
    let change = |c: &mut ConnectionConfig| c.host = Some("new".to_string());
    bench.save_before_reading(vec![bench.edited(3, change)]);
    let error = bench.unlock().await.unwrap_err();
    assert!(matches!(error, CallError::UnknownConnection), "{error}");
}

#[tokio::test]
async fn a_connection_that_never_stops_changing_is_refused() {
    let bench = Bench::new();
    bench.save_before_reading((2..9).map(|n| bench.edited(n, |_| {})).collect());
    let error = bench.unlock().await.unwrap_err();
    assert!(matches!(error, CallError::UnknownConnection), "{error}");
}

/// The application saves the secret first and the row later.
#[tokio::test]
async fn a_connection_half_saved_is_waited_for() {
    let bench = Bench::new();
    let gate = bench.gate();
    let (saved, wait): (_, Receiver<()>) = channel();
    let pause = Duration::from_millis(400);
    *bench.vault.pause_after_saving.lock().unwrap() = Some((saved, pause));
    let app = bench.app();
    let config = bench.edited(2, |c| c.host = Some("new".to_string()));
    let saving = spawn(move || app.save_connection(&config).unwrap());
    wait.recv().unwrap();

    let error = gate.unlock(&bench.config, AgentAccess::Schema, LIMIT).await;
    let error = error.map(|ready| ready.password).unwrap_err();
    assert!(matches!(error, CallError::UnknownConnection), "{error}");
    saving.join().unwrap();
}

/// As when the system asks the user whether DB Craft may write in the vault.
#[tokio::test]
async fn a_save_that_waits_for_the_user_stops_nobody_else() {
    let bench = Bench::new();
    let gate = bench.gate();
    let (saved, wait): (_, Receiver<()>) = channel();
    let pause = SAVING_WAIT + Duration::from_secs(2);
    *bench.vault.pause_after_saving.lock().unwrap() = Some((saved, pause));
    let (app, config) = (bench.app(), bench.edited(2, |_| {}));
    let saving = spawn(move || app.save_connection(&config).unwrap());
    wait.recv().unwrap();

    let begin = Instant::now();
    assert_eq!(gate.connections().await.unwrap().len(), 1);
    // The activity record is written, not only read.
    let call = AgentCall {
        client: None,
        tool: "list_connections".to_string(),
        connection: None,
        sql: None,
    };
    let entry = gate.begin(call).await.unwrap();
    gate.finish(entry, AgentOutcome::Completed, None, 1).await;
    assert!(begin.elapsed() < Duration::from_secs(1));
    let error = bench.unlock().await.unwrap_err();
    assert!(matches!(error, CallError::BeingSaved), "{error}");
    assert!(!saving.is_finished(), "nothing waited for it");

    saving.join().unwrap();
    let ready = bench.unlock().await.unwrap();
    assert_eq!(ready.password.as_deref(), Some("clave-2"));
}

#[tokio::test]
async fn starting_again_does_not_add_time() {
    let bench = Bench::new();
    let slow = (2..9).map(|n| {
        let (app, config) = (bench.app(), bench.edited(n, |_| {}));
        Box::new(move || {
            sleep_thread(Duration::from_millis(300));
            app.save_connection(&config).unwrap();
        }) as Act
    });
    *bench.vault.before_reading.lock().unwrap() = slow.collect();
    let begin = Instant::now();
    let limit = Duration::from_millis(500);
    let gate = bench.gate();
    let result = gate.unlock(&bench.config, AgentAccess::Schema, limit).await;
    assert!(matches!(result, Err(CallError::Vault)));
    assert!(begin.elapsed() < Duration::from_millis(800));
}

#[test]
fn the_agent_does_not_get_the_names_of_a_certificate() {
    let config = ConnectionConfig::postgres("pg", "db.interna", 5432, "app", "ana", None);
    let err = DbError::Certificate {
        reason: "su certificado es de otro servidor".to_string(),
        detail: "not valid for name db.interna, only for otra.interna".to_string(),
    };
    let CallError::Engine(text) = CallError::from_engine(err, &config) else {
        panic!("it comes from the server");
    };
    assert_eq!(text, "su certificado es de otro servidor");
}
