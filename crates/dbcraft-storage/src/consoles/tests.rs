use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use super::*;
use crate::busy_tests::{has_ended, write_until_waited_for};
use crate::secrets::MemorySecretStore;
use crate::store::AppStore;

/// Vault that can be switched off, like a locked keyring.
#[derive(Default)]
pub(super) struct FlakyVault {
    inner: MemorySecretStore,
    down: AtomicBool,
    /// It can be read, but keeps nothing new.
    pub read_only: AtomicBool,
    /// Every account ever written, in order.
    pub written: Mutex<Vec<String>>,
}

impl FlakyVault {
    fn check(&self) -> Result<(), StorageError> {
        if self.down.load(Ordering::SeqCst) {
            return Err(StorageError::Secret("bloqueado".to_string()));
        }
        Ok(())
    }
}

impl SecretStore for FlakyVault {
    fn set_secret(&self, account: &str, secret: &str) -> Result<(), StorageError> {
        self.check()?;
        if self.read_only.load(Ordering::SeqCst) {
            return Err(StorageError::Secret("solo lectura".to_string()));
        }
        self.written.lock().unwrap().push(account.to_string());
        self.inner.set_secret(account, secret)
    }

    fn get_secret(&self, account: &str) -> Result<Option<String>, StorageError> {
        self.check()?;
        self.inner.get_secret(account)
    }

    fn delete_secret(&self, account: &str) -> Result<(), StorageError> {
        self.check()?;
        self.inner.delete_secret(account)
    }
}

pub(super) struct Fixture {
    pub dir: PathBuf,
    pub vault: Arc<FlakyVault>,
}

impl Fixture {
    pub fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("dbcraft-consoles-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        Self {
            dir,
            vault: Arc::new(FlakyVault::default()),
        }
    }

    pub fn vault_down(&self, down: bool) {
        self.vault.down.store(down, Ordering::SeqCst);
    }

    pub fn open(&self) -> ConsoleStore {
        let app = AppStore::open_at_path(&self.dir.join("db.sqlite"), self.vault.clone()).unwrap();
        ConsoleStore::open(&app.console_source().unwrap()).unwrap()
    }

    /// True if the text is in any file of the folder, the write-ahead log included.
    pub fn on_disk(&self, text: &str) -> bool {
        std::fs::read_dir(&self.dir).unwrap().any(|entry| {
            let bytes = std::fs::read(entry.unwrap().path()).unwrap();
            bytes.windows(text.len()).any(|w| w == text.as_bytes())
        })
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub(super) fn console(sql: &str) -> SavedConsole {
    SavedConsole {
        id: Uuid::new_v4(),
        title: "Consola 1".to_string(),
        sql: sql.to_string(),
        cursor: 3,
        connection_id: Some(Uuid::new_v4()),
        file: None,
    }
}

pub(super) fn batch(consoles: &[SavedConsole]) -> ConsoleBatch {
    ConsoleBatch {
        changed: consoles.to_vec(),
        closed: Vec::new(),
        order: consoles.iter().map(|c| c.id).collect(),
        active: consoles.last().map(|c| c.id),
    }
}

const SECRET_SQL: &str = "ALTER ROLE app PASSWORD 'hunter2-hunter2'";

#[test]
fn consoles_survive_and_nothing_readable_is_left_on_disk() {
    let fixture = Fixture::new();
    let mut first = console(SECRET_SQL);
    first.title = "Titulo-reservado".to_string();
    first.file = Some(ConsoleFile {
        path: "C:/ruta-reservada/año.sql".to_string(),
        bom: true,
        crlf: true,
        fingerprint: u64::MAX,
    });
    let second = console("SELECT 'texto-reservado'");
    let mut store = fixture.open();
    assert!(store.restore().unwrap().consoles.is_empty());
    let notices = store
        .save(&batch(&[first.clone(), second.clone()]))
        .unwrap();
    assert_eq!(notices, []);
    // Still open, as if the process had been killed right now.
    for text in [
        "hunter2",
        "Titulo-reservado",
        "ruta-reservada",
        "texto-reservado",
    ] {
        assert!(!fixture.on_disk(text), "{text}");
    }

    let restored = fixture.open().restore().unwrap();
    assert_eq!(restored.active, Some(second.id));
    assert_eq!(restored.consoles, [first, second]);
    assert_eq!(restored.notices, []);
}

#[test]
fn opening_without_writing_leaves_no_key_in_the_vault() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    assert_eq!(store.restore().unwrap().notices, []);
    store.save(&ConsoleBatch::default()).unwrap();
    let key = |store: &ConsoleStore| fixture.vault.get_secret(&store.key_account).unwrap();
    assert_eq!(key(&store), None);
    store.save(&batch(&[console("SELECT 1")])).unwrap();
    assert!(key(&store).is_some());
    assert_eq!(fixture.open().key_account, store.key_account);
}

#[test]
fn every_write_uses_a_new_nonce() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let tab = console("SELECT 1");
    let payload = |store: &ConsoleStore| -> Vec<u8> {
        store
            .conn
            .query_row("SELECT payload FROM consoles", [], |r| r.get(0))
            .unwrap()
    };
    store.save(&batch(std::slice::from_ref(&tab))).unwrap();
    let before = payload(&store);
    store.save(&batch(&[tab])).unwrap();
    assert_ne!(before[..12], payload(&store)[..12]);
}

#[test]
fn closing_a_console_forgets_it() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let (a, b) = (console("SELECT 1"), console("SELECT 2"));
    store.save(&batch(&[a.clone(), b.clone()])).unwrap();
    store
        .save(&ConsoleBatch {
            closed: vec![a.id],
            order: vec![b.id],
            ..ConsoleBatch::default()
        })
        .unwrap();
    assert_eq!(fixture.open().restore().unwrap().consoles, [b]);
}

#[test]
fn a_lost_key_is_not_replaced_and_its_rows_are_kept() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    store.save(&batch(&[console("SELECT 1")])).unwrap();
    let account = store.key_account.as_str();
    let key = fixture.vault.get_secret(account).unwrap().unwrap();
    fixture.vault.delete_secret(account).unwrap();

    let mut reopened = fixture.open();
    let restored = reopened.restore().unwrap();
    assert!(restored.consoles.is_empty());
    assert_eq!(
        restored.notices,
        [
            ConsoleNotice::KeyUnavailable { consoles: 1 },
            ConsoleNotice::NotEncrypted
        ]
    );
    reopened.save(&batch(&[console("SELECT 2")])).unwrap();
    assert_eq!(fixture.vault.get_secret(account).unwrap(), None);

    // The key comes back, for example from a backup: nothing was lost.
    fixture.vault.set_secret(account, &key).unwrap();
    let restored = fixture.open().restore().unwrap();
    assert_eq!(restored.consoles.len(), 2);
    assert_eq!(
        restored.notices,
        [ConsoleNotice::NowEncrypted { consoles: 1 }]
    );
}

#[test]
fn a_failing_vault_never_creates_nor_overwrites_anything_encrypted() {
    let fixture = Fixture::new();
    let old = console("SELECT 'viejo'");
    fixture
        .open()
        .save(&batch(std::slice::from_ref(&old)))
        .unwrap();

    fixture.vault_down(true);
    let mut store = fixture.open();
    let restored = store.restore().unwrap();
    assert_eq!(
        restored.notices[0],
        ConsoleNotice::KeyUnavailable { consoles: 1 }
    );
    // Even with the same identifier, the new text goes to its own row.
    let mut new = old.clone();
    new.sql = "SELECT 'nuevo'".to_string();
    store.save(&batch(&[new])).unwrap();

    fixture.vault_down(false);
    let mut texts: Vec<String> = fixture
        .open()
        .restore()
        .unwrap()
        .consoles
        .into_iter()
        .map(|c| c.sql)
        .collect();
    texts.sort();
    assert_eq!(texts, ["SELECT 'nuevo'", "SELECT 'viejo'"]);
}

#[test]
fn without_a_vault_a_console_with_a_password_keeps_its_last_clean_version() {
    let fixture = Fixture::new();
    fixture.vault_down(true);
    let mut store = fixture.open();
    assert_eq!(
        store.restore().unwrap().notices,
        [ConsoleNotice::NotEncrypted]
    );
    let mut tab = console("ALTER ROLE app");
    assert_eq!(store.save(&batch(std::slice::from_ref(&tab))).unwrap(), []);
    tab.sql = SECRET_SQL.to_string();
    let notices = store.save(&batch(std::slice::from_ref(&tab))).unwrap();
    assert_eq!(
        notices,
        [ConsoleNotice::SecretNotSaved {
            title: tab.title.clone()
        }]
    );
    assert_eq!(store.save(&batch(&[tab])).unwrap(), [], "warned only once");
    assert!(!fixture.on_disk("hunter2"));
    let restored = fixture.open().restore().unwrap();
    assert_eq!(restored.consoles[0].sql, "ALTER ROLE app");
}

/// It reads the rows and then writes them. If it failed, the consoles would not be restored.
#[test]
fn encrypting_plain_rows_waits_for_another_program() {
    let fixture = Fixture::new();
    fixture.vault_down(true);
    let tab = console("SELECT 1");
    let mut store = fixture.open();
    store.save(&batch(std::slice::from_ref(&tab))).unwrap();
    drop(store);

    fixture.vault_down(false);
    let mut store = fixture.open();
    write_until_waited_for(&fixture.dir.join("db.sqlite"), &mut store.conn);
    let restored = store.restore().unwrap();
    assert!(has_ended());
    assert_eq!(restored.consoles, [tab]);
    let encrypted = ConsoleNotice::NowEncrypted { consoles: 1 };
    assert_eq!(restored.notices, [encrypted]);
}

/// Restoring only reads if there is nothing to encrypt.
#[test]
fn restoring_does_not_need_others_to_stop_writing() {
    let fixture = Fixture::new();
    let tab = console("SELECT 1");
    let mut store = fixture.open();
    store.save(&batch(std::slice::from_ref(&tab))).unwrap();
    drop(store);

    let mut store = fixture.open();
    store.conn.busy_timeout(Duration::ZERO).unwrap();
    let writer = Connection::open(fixture.dir.join("db.sqlite")).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    assert_eq!(store.restore().unwrap().consoles, [tab]);
}

#[test]
fn plain_rows_are_encrypted_when_the_vault_comes_back() {
    let fixture = Fixture::new();
    fixture.vault_down(true);
    let mut store = fixture.open();
    let tab = console(&"SELECT 'texto-en-claro';\n".repeat(2_000));
    store.save(&batch(std::slice::from_ref(&tab))).unwrap();
    assert!(fixture.on_disk("texto-en-claro"));

    fixture.vault_down(false);
    store.last_vault_attempt = None;
    let notices = store.save(&batch(std::slice::from_ref(&tab))).unwrap();
    assert_eq!(notices, [ConsoleNotice::NowEncrypted { consoles: 1 }]);
    assert!(!fixture.on_disk("texto-en-claro"));
    assert_eq!(fixture.open().restore().unwrap().consoles, [tab]);
}

#[test]
fn altered_or_swapped_rows_are_reported_and_left_alone() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let tabs = [
        console("SELECT 1"),
        console("SELECT 2"),
        console("SELECT 3"),
    ];
    store.save(&batch(&tabs)).unwrap();
    let [a, b, c] = tabs.each_ref().map(|t| t.id.to_string());
    store
        .conn
        .execute(
            "UPDATE consoles SET payload = (SELECT payload FROM consoles WHERE id = ?1) WHERE id = ?2",
            params![a, b],
        )
        .unwrap();
    store
        .conn
        .execute(
            "UPDATE consoles SET payload = zeroblob(40) WHERE id = ?1",
            params![c],
        )
        .unwrap();

    let mut reopened = fixture.open();
    let restored = reopened.restore().unwrap();
    assert_eq!(restored.consoles, [tabs[0].clone()]);
    assert_eq!(
        restored.notices,
        [ConsoleNotice::Unreadable { consoles: 2 }]
    );
    reopened.save(&batch(&[console("SELECT 4")])).unwrap();
    assert_eq!(reopened.count(ENCRYPTED_FORMAT).unwrap(), 4);
}

#[test]
fn two_windows_never_overwrite_each_other() {
    let fixture = Fixture::new();
    let mut tab = console("SELECT 0");
    fixture
        .open()
        .save(&batch(std::slice::from_ref(&tab)))
        .unwrap();
    let (mut left, mut right) = (fixture.open(), fixture.open());
    left.restore().unwrap();
    right.restore().unwrap();
    for (store, sql) in [(&mut left, "SELECT 'izq'"), (&mut right, "SELECT 'der'")] {
        tab.sql = sql.to_string();
        store.save(&batch(std::slice::from_ref(&tab))).unwrap();
        store.save(&batch(std::slice::from_ref(&tab))).unwrap();
    }
    let restored = fixture.open().restore().unwrap();
    assert_eq!(restored.consoles.len(), 2);
}

#[test]
fn an_old_local_database_gains_the_table_and_keeps_its_data() {
    let fixture = Fixture::new();
    let path = fixture.dir.join("db.sqlite");
    // Schema of version 0.1.0, before consoles were saved.
    Connection::open(&path)
        .unwrap()
        .execute_batch(
            "CREATE TABLE connections (id TEXT PRIMARY KEY, name TEXT NOT NULL, engine TEXT NOT NULL,
                host TEXT, port INTEGER, database_name TEXT NOT NULL, username TEXT, url TEXT,
                read_only INTEGER NOT NULL DEFAULT 0, has_password INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
             CREATE TABLE app_settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO connections (id, name, engine, database_name, created_at, updated_at)
             VALUES ('5b1f0c4e-3f4b-4f43-9d0c-0f6f6a1f0a01', 'vieja', 'sqlite', 'a.db', '', '');
             INSERT INTO app_settings VALUES ('theme', 'light');
             PRAGMA user_version = 1;",
        )
        .unwrap();

    let app = AppStore::open_at_path(&path, fixture.vault.clone()).unwrap();
    let mut store = ConsoleStore::open(&app.console_source().unwrap()).unwrap();
    assert!(store.restore().unwrap().consoles.is_empty());
    let tab = console("SELECT 1");
    store.save(&batch(std::slice::from_ref(&tab))).unwrap();
    assert_eq!(fixture.open().restore().unwrap().consoles, [tab]);
    assert_eq!(app.list_connections().unwrap()[0].name, "vieja");
    assert_eq!(app.get_setting("theme").unwrap().as_deref(), Some("light"));
}
