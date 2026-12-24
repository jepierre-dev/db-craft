//! A connection and its secrets are saved in two places, and the vault may take as long as the
//! user does to answer. The database is never locked meanwhile. Instead, a mark says that they
//! may not match, until the row is saved too. It stays there if the program ends halfway.
//! Meanwhile nobody else can save it (see `lock.rs`), except the versions before 0.3.0. Those
//! are found out because the row is no longer the one that was read.
use std::sync::atomic::{AtomicBool, Ordering};

use chrono::Utc;
use dbcraft_core::{ConnectionConfig, TlsMode};
use rusqlite::{params, Connection, Transaction, TransactionBehavior};
use uuid::Uuid;

use super::{engine_to_str, tunnel_target, AppStore};
use crate::connection_secrets::{SecretChanges, Stored};
use crate::error::StorageError;
use crate::secrets::SecretStore;
use crate::ssh;

#[cfg(test)]
mod steps_tests;
#[cfg(test)]
mod tests;

const MARKS: &str = "
    CREATE TABLE IF NOT EXISTS connection_saves (
        save_id TEXT PRIMARY KEY,
        connection_id TEXT NOT NULL
    );";

const MARK: &str =
    "INSERT OR IGNORE INTO connection_saves (save_id, connection_id) VALUES (?1, ?2)";
const UNMARK: &str = "DELETE FROM connection_saves WHERE save_id = ?1";
const UNMARK_ALL: &str = "DELETE FROM connection_saves WHERE connection_id = ?1";

pub(super) fn init(conn: &Connection) -> Result<(), StorageError> {
    Ok(conn.execute_batch(MARKS)?)
}

/// Which of the times that a connection has been saved. A window keeps the one it read, and what
/// it does later is only valid if it is still that one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedAt(pub(super) String);

/// How a connection was saved.
#[derive(Debug)]
pub struct Saved {
    pub at: SavedAt,
    /// The vault still keeps a password that is no longer used. The next start deletes it.
    pub has_leftovers: bool,
    /// Nobody knew which server the stored secrets were for, and they were not typed.
    pub forgot_secrets: bool,
}

/// What was saved of a connection when it was read. If it is settled, and still the same after
/// reading its secrets, they belong to it.
#[derive(Clone, Debug, PartialEq)]
pub struct ConnectionVersion {
    saved_at: Option<String>,
    is_being_saved: bool,
    /// `None` if it was never saved.
    pub(crate) stored: Option<Stored>,
}

impl ConnectionVersion {
    /// `false` while its secrets may be the ones of another version.
    pub fn is_settled(&self) -> bool {
        !self.is_being_saved
    }
}

/// The vault, and whether something has changed in it.
pub(super) struct Watched<'a> {
    secrets: &'a dyn SecretStore,
    changed: AtomicBool,
    /// Whether it matters if there was anything to delete.
    looks_first: bool,
}

impl<'a> Watched<'a> {
    pub fn new(secrets: &'a dyn SecretStore) -> Self {
        Self {
            secrets,
            changed: AtomicBool::new(false),
            looks_first: false,
        }
    }

    /// Deleting what was not there is not a change: nobody has lost anything.
    pub fn deleting(secrets: &'a dyn SecretStore) -> Self {
        Self {
            looks_first: true,
            ..Self::new(secrets)
        }
    }

    pub fn has_changed(&self) -> bool {
        self.changed.load(Ordering::Relaxed)
    }

    fn note(&self, result: Result<(), StorageError>) -> Result<(), StorageError> {
        self.changed.fetch_or(result.is_ok(), Ordering::Relaxed);
        result
    }
}

impl SecretStore for Watched<'_> {
    fn set_secret(&self, account: &str, secret: &str) -> Result<(), StorageError> {
        self.note(self.secrets.set_secret(account, secret))
    }

    fn get_secret(&self, account: &str) -> Result<Option<String>, StorageError> {
        self.secrets.get_secret(account)
    }

    fn delete_secret(&self, account: &str) -> Result<(), StorageError> {
        let is_missing = self.looks_first
            && !self.has_changed()
            && matches!(self.secrets.get_secret(account), Ok(None));
        let deleted = self.secrets.delete_secret(account);
        match is_missing {
            true => deleted,
            false => self.note(deleted),
        }
    }
}

impl AppStore {
    pub fn connection_version(&self, id: Uuid) -> Result<ConnectionVersion, StorageError> {
        // One statement, so that everything is from the same moment.
        let sql = "SELECT updated_at, ssh_config, tunnel_target IS NOT NULL, has_password,
                       EXISTS (SELECT 1 FROM connection_saves WHERE connection_id = ?1)
                   FROM (SELECT 1) LEFT JOIN connections ON id = ?1";
        let version = self.conn.query_row(sql, params![id.to_string()], |row| {
            let saved_at: Option<String> = row.get(0)?;
            let stored = match saved_at {
                Some(_) => {
                    let ssh: Option<String> = row.get(1)?;
                    Some(Stored::new(id, ssh.as_deref(), row.get(2)?, row.get(3)?))
                }
                None => None,
            };
            Ok(ConnectionVersion {
                saved_at,
                is_being_saved: row.get(4)?,
                stored,
            })
        });
        Ok(version?)
    }

    pub(super) fn forget_saves(&self, id: Uuid) -> Result<(), StorageError> {
        self.conn.execute(UNMARK_ALL, params![id.to_string()])?;
        Ok(())
    }

    pub(crate) fn saved_at(&self, id: Uuid) -> Result<Option<SavedAt>, StorageError> {
        Ok(self.connection_version(id)?.saved_at.map(SavedAt))
    }

    /// The row and its secrets, for whoever has already told the open sessions, and only if the
    /// connection is still as it was `read`, or if it does not exist and was never read. The
    /// secrets go first: if the vault fails, what was saved before stays as it was.
    pub fn save_connection_over(
        &self,
        config: &ConnectionConfig,
        read: Option<&SavedAt>,
    ) -> Result<Saved, StorageError> {
        let _lock = self.lock_connection(config.id)?;
        let before = self.version_read(config.id, read)?;
        self.save_in_steps(config, &before)
    }

    pub(super) fn save_connection_over_any(
        &self,
        config: &ConnectionConfig,
    ) -> Result<Saved, StorageError> {
        let _lock = self.lock_connection(config.id)?;
        let before = self.connection_version(config.id)?;
        self.save_in_steps(config, &before)
    }

    /// Like `save_connection_over`, but if the vault has to be used it returns `None` and saves
    /// nothing.
    pub fn save_without_vault(
        &self,
        config: &ConnectionConfig,
        read: Option<&SavedAt>,
    ) -> Result<Option<Saved>, StorageError> {
        let _lock = self.lock_connection(config.id)?;
        let before = self.version_read(config.id, read)?;
        let (config, changes) = prepare(config, &before);
        if changes.need_vault() {
            return Ok(None);
        }
        self.save_details(&config, &before, &changes).map(Some)
    }

    /// Nothing else changes: neither what another window may have saved, nor the mark of a save
    /// left halfway. Returns which one it was and which one it is now, or `None` if it is gone.
    pub fn move_connection_to_group(
        &self,
        id: Uuid,
        group: Option<&str>,
    ) -> Result<Option<(SavedAt, SavedAt)>, StorageError> {
        let _lock = self.lock_connection(id)?;
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let Some(before) = self.saved_at(id)? else {
            return Ok(None);
        };
        let now = Utc::now().to_rfc3339();
        tx.execute(
            "UPDATE connections SET group_name = ?2, updated_at = ?3 WHERE id = ?1",
            params![id.to_string(), group, now],
        )?;
        tx.commit()?;
        Ok(Some((before, SavedAt(now))))
    }

    pub(super) fn version_read(
        &self,
        id: Uuid,
        read: Option<&SavedAt>,
    ) -> Result<ConnectionVersion, StorageError> {
        let now = self.connection_version(id)?;
        match now.saved_at.as_deref() == read.map(|read| read.0.as_str()) {
            true => Ok(now),
            false => Err(StorageError::ConnectionChanged),
        }
    }

    fn save_in_steps(
        &self,
        config: &ConnectionConfig,
        before: &ConnectionVersion,
    ) -> Result<Saved, StorageError> {
        let (config, changes) = prepare(config, before);
        if !changes.need_vault() {
            return self.save_details(&config, before, &changes);
        }
        let (save, id) = (Uuid::new_v4().to_string(), config.id.to_string());
        self.conn.execute(MARK, params![save, id])?;
        let watched = Watched::new(self.secrets.as_ref());
        let saved = changes.apply(&watched).and_then(|has_password| {
            // Also the marks of saves that never ended. None of them goes on: this has the lock.
            self.save_row(&config, before, &changes, has_password, UNMARK_ALL)
        });
        match saved {
            Ok(at) => Ok(Saved {
                has_leftovers: self.forget_leftovers(&config, &changes, &at).is_err(),
                forgot_secrets: changes.forgets,
                at,
            }),
            // The mark stays.
            Err(err) if watched.has_changed() => Err(StorageError::SavedHalfway(Box::new(err))),
            Err(err) => {
                let _ = self.conn.execute(UNMARK, params![save]);
                Err(err)
            }
        }
    }

    fn save_details(
        &self,
        config: &ConnectionConfig,
        before: &ConnectionVersion,
        changes: &SecretChanges,
    ) -> Result<Saved, StorageError> {
        let has_password = changes.apply(self.secrets.as_ref())?;
        let at = self.save_row(config, before, changes, has_password, "")?;
        Ok(Saved {
            at,
            has_leftovers: false,
            forgot_secrets: false,
        })
    }

    /// `unmark` is executed in the same transaction.
    fn save_row(
        &self,
        config: &ConnectionConfig,
        before: &ConnectionVersion,
        changes: &SecretChanges,
        has_password: bool,
        unmark: &str,
    ) -> Result<SavedAt, StorageError> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        if self.connection_version(config.id)?.saved_at != before.saved_at {
            return Err(StorageError::ConnectionChanged);
        }
        let now = Utc::now().to_rfc3339();
        write_row(&tx, config, has_password, &now)?;
        if !unmark.is_empty() {
            tx.execute(unmark, params![config.id.to_string()])?;
        }
        if config.ssh.is_none() && !changes.leftovers.is_empty() {
            tunnel_target::remember_deleted_tunnel(&tx, config.id)?;
        }
        tx.commit()?;
        Ok(SavedAt(now))
    }

    /// Only now: until the row is saved, this is where it says that they are. And only if it is
    /// still that row, because the next one may use them.
    fn forget_leftovers(
        &self,
        config: &ConnectionConfig,
        changes: &SecretChanges,
        saved: &SavedAt,
    ) -> Result<(), StorageError> {
        let is_the_same = self.saved_at(config.id)?.as_ref() == Some(saved);
        if changes.leftovers.is_empty() || !is_the_same {
            return Ok(());
        }
        if config.ssh.is_some() {
            return self.forget_direct_password(config.id);
        }
        for account in &changes.leftovers {
            self.secrets.delete_secret(account)?;
        }
        self.forget_deleted_tunnel(&config.id.to_string())
    }
}

/// The password must not be in the URL any more.
fn prepare(
    config: &ConnectionConfig,
    before: &ConnectionVersion,
) -> (ConnectionConfig, SecretChanges) {
    let mut config = config.clone();
    config.move_url_password_to_secret();
    let changes = SecretChanges::to_save(&config, before);
    (config, changes)
}

fn write_row(
    conn: &Connection,
    config: &ConnectionConfig,
    has_password: bool,
    now: &str,
) -> Result<(), StorageError> {
    let destination = tunnel_target::Columns::of(config)?;

    conn.execute(
        r#"
            INSERT INTO connections (
                id, name, engine, host, port, database_name, username, url,
                read_only, has_password, group_name, color_tag, tls_mode, ssh_config,
                tunnel_target, created_at, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?16)
            ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                engine = excluded.engine,
                host = excluded.host,
                port = excluded.port,
                database_name = excluded.database_name,
                username = excluded.username,
                url = excluded.url,
                read_only = excluded.read_only,
                has_password = excluded.has_password,
                group_name = excluded.group_name,
                color_tag = excluded.color_tag,
                tls_mode = excluded.tls_mode,
                ssh_config = excluded.ssh_config,
                tunnel_target = excluded.tunnel_target,
                updated_at = excluded.updated_at
            "#,
        params![
            config.id.to_string(),
            config.name,
            engine_to_str(config.engine),
            destination.host,
            destination.port.map(i64::from),
            config.database,
            config.username,
            destination.url,
            i64::from(config.read_only),
            i64::from(has_password),
            config.group,
            config.color_tag,
            config.tls.map(TlsMode::as_str),
            ssh::encode(config.ssh.as_ref())?,
            destination.tunnel_target,
            now,
        ],
    )?;
    Ok(())
}
