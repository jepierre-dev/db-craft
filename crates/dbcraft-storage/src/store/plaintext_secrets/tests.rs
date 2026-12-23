use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use rusqlite::Connection;

use super::*;
use crate::secrets::{MemorySecretStore, SecretStore};

const SECRET: &str = "clave-inventada";

/// A vault that can fail for everyone or for one connection, and counts its uses.
#[derive(Default)]
struct Vault {
    inner: MemorySecretStore,
    down: AtomicBool,
    rejected: Option<Uuid>,
    uses: AtomicUsize,
}

impl Vault {
    fn check(&self, account: &str) -> Result<(), StorageError> {
        self.uses.fetch_add(1, Ordering::Relaxed);
        let rejected = self
            .rejected
            .is_some_and(|id| account.ends_with(&id.to_string()));
        match rejected || self.down.load(Ordering::Relaxed) {
            true => Err(StorageError::Secret("no disponible".into())),
            false => Ok(()),
        }
    }
}

impl SecretStore for Vault {
    fn set_secret(&self, account: &str, secret: &str) -> Result<(), StorageError> {
        self.check(account)?;
        self.inner.set_secret(account, secret)
    }

    fn get_secret(&self, account: &str) -> Result<Option<String>, StorageError> {
        self.check(account)?;
        self.inner.get_secret(account)
    }

    fn delete_secret(&self, account: &str) -> Result<(), StorageError> {
        self.check(account)?;
        self.inner.delete_secret(account)
    }
}

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("dbcraft-secrets-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn open(&self, vault: &Arc<Vault>) -> AppStore {
        AppStore::open_at_path(&self.0.join("db.sqlite"), vault.clone()).unwrap()
    }

    /// As version 0.1.0 opens it: without `secure_delete`.
    fn old_version(&self) -> Connection {
        let conn = Connection::open(self.0.join("db.sqlite")).unwrap();
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA secure_delete = OFF;")
            .unwrap();
        conn
    }

    /// Whether any file of the database, also its log, holds the plain text.
    fn has(&self, text: &str) -> bool {
        std::fs::read_dir(&self.0).unwrap().any(|entry| {
            let bytes = std::fs::read(entry.unwrap().path()).unwrap();
            bytes.windows(text.len()).any(|w| w == text.as_bytes())
        })
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write_connection(conn: &Connection, id: &str, engine: &str, url: &str) {
    conn.execute(
        "INSERT INTO connections (id, name, engine, database_name, url, created_at, updated_at)
         VALUES (?1, 'x', ?2, 'app', ?3, '', '')",
        params![id, engine, url],
    )
    .unwrap();
}

fn write_url(conn: &Connection, id: Uuid, url: &str) {
    write_connection(conn, &id.to_string(), "postgres", url);
}

fn write_history(conn: &Connection, sql: &str) {
    conn.execute(
        "INSERT INTO query_history (connection_name, engine, sql, executed_at, elapsed_ms, success)
         VALUES ('x', 'postgres', ?1, '', 1, 1)",
        params![sql],
    )
    .unwrap();
}

fn pragma(store: &AppStore, name: &str) -> i64 {
    let sql = format!("PRAGMA {name}");
    store.conn.query_row(&sql, [], |row| row.get(0)).unwrap()
}

fn url(store: &AppStore, id: Uuid) -> String {
    let sql = "SELECT url FROM connections WHERE id = ?1";
    let args = params![id.to_string()];
    store.conn.query_row(sql, args, |row| row.get(0)).unwrap()
}

fn dirty_url() -> String {
    format!("postgres://ana:{SECRET}@db/app")
}

#[test]
fn a_database_of_an_older_version_is_cleaned() {
    let (folder, vault, id) = (Folder::new(), Arc::new(Vault::default()), Uuid::new_v4());
    drop(folder.open(&vault));
    let old = folder.old_version();
    write_url(&old, id, &dirty_url());
    write_history(&old, &format!("CREATE ROLE x PASSWORD '{SECRET}'"));
    old.execute_batch("PRAGMA user_version = 0;").unwrap();
    drop(old);

    let store = folder.open(&vault);
    assert_eq!(vault.get_password(id).unwrap().as_deref(), Some(SECRET));
    assert!(!folder.has(SECRET));
    assert_eq!(pragma(&store, "user_version"), CLEAN);
}

#[test]
fn a_password_written_by_the_old_version_after_updating_is_moved() {
    let (folder, vault) = (Folder::new(), Arc::new(Vault::default()));
    let ids = [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()];
    drop(folder.open(&vault));
    vault.set_password(ids[0], "anterior").unwrap();
    let old = folder.old_version();
    write_url(&old, ids[0], &dirty_url());
    write_url(
        &old,
        ids[1],
        &format!("postgres://db/app?password={SECRET}"),
    );
    write_url(&old, ids[2], &format!("host=db password={SECRET} user=ana"));
    write_history(&old, &format!("ALTER ROLE x PASSWORD '{SECRET}'"));
    // Left in a free page too, as when the address is edited again.
    write_url(&old, Uuid::new_v4(), &dirty_url());
    old.execute_batch("DELETE FROM connections WHERE rowid = 4;")
        .unwrap();
    drop(old);
    assert!(folder.has(SECRET));

    let store = folder.open(&vault);
    for id in ids {
        assert_eq!(vault.get_password(id).unwrap().as_deref(), Some(SECRET));
        assert!(!url(&store, id).contains(SECRET));
    }
    assert_eq!(url(&store, ids[0]), "postgres://ana@db/app");
    let marked = "SELECT COUNT(*) FROM connections WHERE has_password = 1";
    let marked: i64 = store.conn.query_row(marked, [], |r| r.get(0)).unwrap();
    assert_eq!(marked, 3);
    // With the app still open: its log is clean too.
    assert!(!folder.has(SECRET));
    assert_eq!(pragma(&store, "user_version"), CLEAN);
}

#[test]
fn a_start_with_nothing_to_move_changes_nothing() {
    let (folder, vault) = (Folder::new(), Arc::new(Vault::default()));
    let store = folder.open(&vault);
    write_url(&store.conn, Uuid::new_v4(), "postgres://ana@db/app");
    drop(store);
    let file = folder.0.join("db.sqlite");
    let before = std::fs::read(&file).unwrap();

    let store = folder.open(&vault);
    // VACUUM changes the file and this counter, so neither would match.
    let cookie = i64::from(u32::from_be_bytes(before[40..44].try_into().unwrap()));
    assert_eq!(pragma(&store, "schema_version"), cookie);
    assert_eq!(store.conn.total_changes(), 0);
    drop(store);
    assert!(std::fs::read(&file).unwrap() == before);
    assert_eq!(vault.uses.load(Ordering::Relaxed), 0);
}

#[test]
fn without_a_vault_the_row_stays_as_it_was_until_there_is_one() {
    let (folder, vault, id) = (Folder::new(), Arc::new(Vault::default()), Uuid::new_v4());
    drop(folder.open(&vault));
    write_url(&folder.old_version(), id, &dirty_url());

    vault.down.store(true, Ordering::Relaxed);
    let store = folder.open(&vault);
    let cookie = pragma(&store, "schema_version");
    drop(store);
    let store = folder.open(&vault);
    assert_eq!(url(&store, id), dirty_url());
    assert_eq!(pragma(&store, "schema_version"), cookie, "no VACUUM");
    drop(store);

    vault.down.store(false, Ordering::Relaxed);
    let store = folder.open(&vault);
    assert_eq!(url(&store, id), "postgres://ana@db/app");
    assert_eq!(vault.get_password(id).unwrap().as_deref(), Some(SECRET));
    assert!(!folder.has(SECRET));
}

#[test]
fn a_connection_that_cannot_be_moved_does_not_stop_the_others() {
    let (folder, rejected, good) = (Folder::new(), Uuid::new_v4(), Uuid::new_v4());
    let vault = Arc::new(Vault {
        rejected: Some(rejected),
        ..Vault::default()
    });
    drop(folder.open(&vault));
    let old = folder.old_version();
    write_url(&old, rejected, "postgres://ana:otra@db/app");
    write_connection(&old, "dañada", "desconocido", "postgres://ana:mala@db/app");
    write_url(&old, good, &dirty_url());
    drop(old);

    let store = folder.open(&vault);
    assert_eq!(url(&store, rejected), "postgres://ana:otra@db/app");
    assert_eq!(url(&store, good), "postgres://ana@db/app");
    assert!(!folder.has(SECRET));
    assert_eq!(pragma(&store, "user_version"), PENDING);
}

#[test]
fn leftovers_of_an_interrupted_start_are_erased_by_the_next_one() {
    let (folder, vault, id) = (Folder::new(), Arc::new(Vault::default()), Uuid::new_v4());
    drop(folder.open(&vault));
    write_url(&folder.old_version(), id, &dirty_url());

    // Another program that reads keeps the log from being emptied. The app opens anyway.
    let reader = folder.old_version();
    reader
        .execute_batch("BEGIN; SELECT * FROM connections;")
        .unwrap();
    let store = folder.open(&vault);
    assert_eq!(url(&store, id), "postgres://ana@db/app");
    assert_eq!(pragma(&store, "user_version"), PENDING);
    assert!(folder.has(SECRET));
    drop(store);
    drop(reader);

    let store = folder.open(&vault);
    assert!(!folder.has(SECRET));
    assert_eq!(pragma(&store, "user_version"), CLEAN);
}

#[test]
fn a_guest_uses_the_password_without_moving_it_nor_rewriting_the_file() {
    let (folder, vault, id) = (Folder::new(), Arc::new(Vault::default()), Uuid::new_v4());
    drop(folder.open(&vault));
    write_url(&folder.old_version(), id, &dirty_url());

    let guest = AppStore::open_as_guest(&folder.0.join("db.sqlite"), vault.clone()).unwrap();
    assert_eq!(url(&guest, id), dirty_url());
    assert_eq!(guest.conn.total_changes(), 0);
    let config = guest.list_connections().unwrap().remove(0);
    let ready = guest.resolve_with_secret(&config).unwrap();
    // Known as a password, so whoever shows an error can hide it.
    assert_eq!(ready.password.as_deref(), Some(SECRET));
    assert_eq!(ready.url.as_deref(), Some("postgres://ana@db/app"));
    assert_eq!(vault.uses.load(Ordering::Relaxed), 0);
}
