//! The statements of the earlier versions are the ones in their code, so these tests see what
//! they would read and leave what they would write.
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use dbcraft_core::{SshAuthMethod, SshConfig};

use super::*;
use crate::connection_secrets::tunnel_password_account;
use crate::secrets::{MemorySecretStore, SecretStore};

const PASSWORD: &str = "clave-de-la-base";

#[derive(Default)]
struct Vault {
    inner: MemorySecretStore,
    down: AtomicBool,
}

impl Vault {
    fn check(&self) -> Result<(), StorageError> {
        match self.down.load(Ordering::Relaxed) {
            true => Err(StorageError::Secret("no disponible".into())),
            false => Ok(()),
        }
    }
}

impl SecretStore for Vault {
    fn set_secret(&self, account: &str, secret: &str) -> Result<(), StorageError> {
        self.check()?;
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

#[derive(Clone, Copy, Debug, PartialEq)]
enum Earlier {
    V0_1_0,
    V0_2_0,
}

const EARLIER: [Earlier; 2] = [Earlier::V0_1_0, Earlier::V0_2_0];

/// What an earlier version knows of a connection.
#[derive(Clone, Debug)]
struct Known {
    id: String,
    name: String,
    engine: String,
    host: Option<String>,
    port: Option<i64>,
    database: String,
    username: Option<String>,
    url: Option<String>,
    read_only: i64,
}

impl Known {
    fn cannot_connect(&self) {
        assert!(self.host.as_deref().unwrap().ends_with(".invalid"));
        assert_eq!((self.port, &self.url), (Some(0), &None));
    }
}

struct Folder {
    dir: PathBuf,
    vault: Arc<Vault>,
}

impl Folder {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("dbcraft-target-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let vault = Arc::default();
        Self { dir, vault }
    }

    fn open(&self) -> AppStore {
        AppStore::open_at_path(&self.dir.join("db.sqlite"), self.vault.clone()).unwrap()
    }

    fn open_as_guest(&self) -> AppStore {
        AppStore::open_as_guest(&self.dir.join("db.sqlite"), self.vault.clone()).unwrap()
    }

    fn raw(&self) -> Connection {
        Connection::open(self.dir.join("db.sqlite")).unwrap()
    }

    fn list(&self, version: Earlier) -> Vec<Known> {
        let order = match version {
            Earlier::V0_1_0 => "created_at ASC, name ASC",
            Earlier::V0_2_0 => "COALESCE(group_name, ''), created_at ASC, name ASC",
        };
        let sql = format!(
            "SELECT id, name, engine, host, port, database_name, username, url, read_only
             FROM connections ORDER BY {order}"
        );
        let conn = self.raw();
        let mut stmt = conn.prepare(&sql).unwrap();
        let known = stmt.query_map([], |row| {
            Ok(Known {
                id: row.get(0)?,
                name: row.get(1)?,
                engine: row.get(2)?,
                host: row.get(3)?,
                port: row.get(4)?,
                database: row.get(5)?,
                username: row.get(6)?,
                url: row.get(7)?,
                read_only: row.get(8)?,
            })
        });
        known.unwrap().map(Result::unwrap).collect()
    }

    fn save(&self, version: Earlier, known: &Known, password: Option<&str>) {
        let id = Uuid::parse_str(&known.id).unwrap();
        if let Some(password) = password {
            self.vault.set_password(id, password).unwrap();
        }
        let has_password = self.vault.get_password(id).unwrap().is_some();
        let (columns, values, updates) = match version {
            Earlier::V0_1_0 => ("", "", ""),
            Earlier::V0_2_0 => (
                "group_name, color_tag, tls_mode,",
                "NULL, 'dev', NULL,",
                "group_name = excluded.group_name, color_tag = excluded.color_tag,
                 tls_mode = excluded.tls_mode,",
            ),
        };
        let sql = format!(
            "INSERT INTO connections (
                 id, name, engine, host, port, database_name, username, url,
                 read_only, has_password, {columns} created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, {values} ?11, ?11)
             ON CONFLICT(id) DO UPDATE SET
                 name = excluded.name, engine = excluded.engine, host = excluded.host,
                 port = excluded.port, database_name = excluded.database_name,
                 username = excluded.username, url = excluded.url,
                 read_only = excluded.read_only, has_password = excluded.has_password,
                 {updates} updated_at = excluded.updated_at"
        );
        let row = params![
            known.id,
            known.name,
            known.engine,
            known.host,
            known.port,
            known.database,
            known.username,
            known.url,
            known.read_only,
            i64::from(has_password),
            "2026-12-23T00:00:00+00:00",
        ];
        self.raw().execute(&sql, row).unwrap();
    }

    fn direct_password(&self, id: Uuid) -> Option<String> {
        self.vault.get_password(id).unwrap()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn tunnelled() -> ConnectionConfig {
    let mut config = ConnectionConfig::postgres("pg", "db.interna", 5432, "app", "ana", None);
    config.password = Some(PASSWORD.to_string());
    config.ssh = Some(SshConfig {
        host: "bastion".to_string(),
        port: 22,
        username: "ana".to_string(),
        auth: SshAuthMethod::Password,
    });
    config.ssh_secret = Some("clave-ssh".to_string());
    config
}

fn only(store: &AppStore) -> ConnectionConfig {
    let mut all = store.list_connections().unwrap();
    assert_eq!(all.len(), 1);
    all.remove(0)
}

/// The tunnel, its destination and its secrets are the ones the user gave to this version.
fn check_intact(store: &AppStore, saved: &ConnectionConfig) {
    let read = only(store);
    assert_eq!(read.ssh, saved.ssh);
    assert_eq!(
        (&read.host, read.port, &read.url),
        (&saved.host, saved.port, &saved.url)
    );
    let ready = store.resolve_with_secret(&read).unwrap();
    assert_eq!(ready.password.as_deref(), Some(PASSWORD));
    assert_eq!(ready.ssh_secret.as_deref(), Some("clave-ssh"));
}

#[test]
fn an_earlier_version_finds_no_destination_and_no_password() {
    for version in EARLIER {
        for url in [None, Some("postgres://ana@db.interna:5432/app")] {
            let folder = Folder::new();
            let store = folder.open();
            let mut config = tunnelled();
            config.url = url.map(str::to_string);
            store.save_connection(&config).unwrap();

            folder.list(version)[0].cannot_connect();
            assert_eq!(folder.direct_password(config.id), None);
            check_intact(&store, &config);
            check_intact(&folder.open_as_guest(), &config);
        }
    }
}

#[test]
fn what_an_earlier_version_saves_never_loses_the_tunnel() {
    type Edit = fn(&mut Known);
    let edits: [(&str, Edit); 4] = [
        ("nada", |_| {}),
        ("host", |k| {
            k.host = Some("otro.example".into());
            k.port = Some(5432);
        }),
        ("url", |k| {
            k.url = Some("postgres://ana:otra-clave@db.interna:5432/app".into())
        }),
        ("sin destino", |k| (k.host, k.port) = (None, None)),
    ];
    for version in EARLIER {
        for (what, edit) in edits {
            for typed in [None, Some("otra-clave")] {
                let folder = Folder::new();
                let config = tunnelled();
                folder.open().save_connection(&config).unwrap();
                let mut known = folder.list(version).remove(0);
                edit(&mut known);
                known.name = "renombrada".into();
                known.username = Some("eva".into());
                folder.save(version, &known, typed);

                // The guest does not put anything back, and still knows where to go.
                check_intact(&folder.open_as_guest(), &config);
                let store = folder.open();
                check_intact(&store, &config);
                let read = only(&store);
                assert_eq!(
                    (read.name.as_str(), read.username.as_deref()),
                    ("renombrada", Some("eva")),
                    "{version:?} {what}"
                );
                folder.list(version)[0].cannot_connect();
                assert_eq!(folder.direct_password(config.id), None);
            }
        }
    }
}

#[test]
fn a_copy_made_by_an_earlier_version_cannot_connect_either() {
    let folder = Folder::new();
    folder.open().save_connection(&tunnelled()).unwrap();
    let mut copy = folder.list(Earlier::V0_2_0).remove(0);
    copy.id = Uuid::new_v4().to_string();
    folder.save(Earlier::V0_2_0, &copy, None);
    let all = folder.open().list_connections().unwrap();
    let copy = all.iter().find(|c| c.id.to_string() == copy.id).unwrap();
    assert_eq!((copy.host.as_deref(), copy.port), (Some(NO_HOST), Some(0)));
}

#[test]
fn connections_saved_with_the_destination_in_sight_are_updated() {
    let folder = Folder::new();
    let config = tunnelled();
    folder.open().save_connection(&config).unwrap();
    folder
        .raw()
        .execute_batch(
            "UPDATE connections SET host = 'db.interna', port = 5432, has_password = 1,
             tunnel_target = NULL",
        )
        .unwrap();
    let vault = &folder.vault;
    vault
        .delete_secret(&tunnel_password_account(config.id))
        .unwrap();
    vault.set_password(config.id, PASSWORD).unwrap();

    // Without a vault it stays as it was, instead of losing the password.
    vault.down.store(true, Ordering::Relaxed);
    folder.open();
    vault.down.store(false, Ordering::Relaxed);
    assert_eq!(folder.direct_password(config.id).as_deref(), Some(PASSWORD));

    check_intact(&folder.open_as_guest(), &config);
    let store = folder.open();
    check_intact(&store, &config);
    folder.list(Earlier::V0_2_0)[0].cannot_connect();
    assert_eq!(folder.direct_password(config.id), None);
}

#[test]
fn a_password_that_cannot_be_deleted_is_deleted_on_a_later_start() {
    let folder = Folder::new();
    let config = tunnelled();
    folder.open().save_connection(&config).unwrap();
    let mut known = folder.list(Earlier::V0_1_0).remove(0);
    known.host = Some("db.interna".into());
    folder.save(Earlier::V0_1_0, &known, Some("otra-clave"));

    folder.vault.down.store(true, Ordering::Relaxed);
    folder.open();
    folder.list(Earlier::V0_1_0)[0].cannot_connect();
    folder.vault.down.store(false, Ordering::Relaxed);
    assert!(folder.direct_password(config.id).is_some());
    folder.open();
    assert_eq!(folder.direct_password(config.id), None);
}

#[test]
fn the_password_follows_the_connection_when_the_tunnel_is_added_or_removed() {
    let folder = Folder::new();
    let store = folder.open();
    let with_tunnel = tunnelled();
    let mut direct = with_tunnel.clone();
    (direct.ssh, direct.ssh_secret) = (None, None);
    store.save_connection(&direct).unwrap();
    let hidden = || {
        folder
            .vault
            .get_secret(&tunnel_password_account(direct.id))
            .unwrap()
    };
    let password = || {
        let ready = store.resolve_with_secret(&only(&store)).unwrap();
        ready.password
    };
    assert_eq!(folder.direct_password(direct.id).as_deref(), Some(PASSWORD));

    // Editing leaves the password blank.
    let mut edited = with_tunnel.clone();
    edited.password = None;
    store.save_connection(&edited).unwrap();
    assert_eq!(folder.direct_password(direct.id), None);
    assert_eq!(password().as_deref(), Some(PASSWORD));

    direct.password = None;
    store.save_connection(&direct).unwrap();
    assert_eq!((hidden(), password().as_deref()), (None, Some(PASSWORD)));
    assert_eq!(only(&store).host.as_deref(), Some("db.interna"));

    // If the vault cannot move it, nothing changes.
    folder.vault.down.store(true, Ordering::Relaxed);
    store.save_connection(&edited).unwrap_err();
    folder.vault.down.store(false, Ordering::Relaxed);
    assert_eq!(only(&store).ssh, None);
    assert_eq!(password().as_deref(), Some(PASSWORD));
}

#[test]
fn deleting_leaves_no_secret_whichever_version_does_it() {
    let folder = Folder::new();
    let config = tunnelled();
    let secrets = || {
        let accounts = [
            tunnel_password_account(config.id),
            format!("ssh-password:{}", config.id),
            format!("conn:{}", config.id),
        ];
        accounts.map(|account| folder.vault.get_secret(&account).unwrap())
    };
    let store = folder.open();
    store.save_connection(&config).unwrap();
    store.delete_connection(config.id).unwrap();
    assert_eq!(secrets(), [None, None, None]);

    store.save_connection(&config).unwrap();
    let conn = folder.raw();
    conn.execute("DELETE FROM connections", []).unwrap();
    assert!(secrets()[0].is_some());
    folder.open();
    assert_eq!(secrets(), [None, None, None]);
    let left = "SELECT COUNT(*) FROM deleted_tunnels";
    let left: i64 = conn.query_row(left, [], |row| row.get(0)).unwrap();
    assert_eq!(left, 0);
}

#[test]
fn an_unreadable_destination_is_an_error_and_not_another_destination() {
    let folder = Folder::new();
    let store = folder.open();
    store.save_connection(&tunnelled()).unwrap();
    let sql = "UPDATE connections SET tunnel_target = '{', host = 'otro.example'";
    folder.raw().execute(sql, []).unwrap();
    let error = store.list_connections().unwrap_err();
    assert!(matches!(error, StorageError::CorruptData(_)), "{error}");
}
