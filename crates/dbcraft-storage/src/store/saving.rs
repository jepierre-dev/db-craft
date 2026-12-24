//! A connection and its secrets are saved in two places, and the vault may take as long as the
//! user does to answer. The database is never locked meanwhile. Instead, a mark says that they
//! may not match, until the row is saved too. It stays there if the program ends halfway.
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
struct Watched<'a> {
    secrets: &'a dyn SecretStore,
    changed: AtomicBool,
}

impl Watched<'_> {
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
        self.note(self.secrets.delete_secret(account))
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

    /// The row and its secrets, for whoever has already told the open sessions. The secrets go
    /// first: if the vault fails, what was saved before stays as it was.
    pub fn save_connection_quietly(&self, config: &ConnectionConfig) -> Result<(), StorageError> {
        self.write(config, true).map(|_| ())
    }

    /// The same, but if the vault has to be used it returns `false` and saves nothing.
    pub fn save_without_vault(&self, config: &ConnectionConfig) -> Result<bool, StorageError> {
        self.write(config, false)
    }

    fn write(&self, config: &ConnectionConfig, may_use_vault: bool) -> Result<bool, StorageError> {
        let mut config = config.clone();
        config.move_url_password_to_secret();
        let before = self.connection_version(config.id)?;
        let changes = SecretChanges::to_save(&config, &before);
        if !changes.need_vault() {
            // A mark there now would be of somebody else, who still needs it.
            let has_password = changes.apply(self.secrets.as_ref())?;
            self.save_row(&config, &before, has_password, "")?;
        } else if may_use_vault {
            self.save_in_steps(&config, &before, &changes)?;
            self.forget_leftovers(&config, &changes)?;
        } else {
            return Ok(false);
        }
        Ok(true)
    }

    fn save_in_steps(
        &self,
        config: &ConnectionConfig,
        before: &ConnectionVersion,
        changes: &SecretChanges,
    ) -> Result<(), StorageError> {
        let (save, id) = (Uuid::new_v4().to_string(), config.id.to_string());
        self.conn.execute(MARK, params![save, id])?;
        let watched = Watched {
            secrets: self.secrets.as_ref(),
            changed: AtomicBool::new(false),
        };
        let result = changes.apply(&watched).and_then(|has_password| {
            // Also the marks left by saves that never ended. One that goes on in another window
            // finds out that this one went first, and puts its mark back.
            self.save_row(config, before, has_password, UNMARK_ALL)
        });
        if result.is_err() {
            // Another save may have taken the mark away in the meantime.
            let _ = match watched.changed.load(Ordering::Relaxed) {
                true => self.conn.execute(MARK, params![save, id]),
                false => self.conn.execute(UNMARK, params![save]),
            };
        }
        result
    }

    /// `unmark` is executed in the same transaction.
    fn save_row(
        &self,
        config: &ConnectionConfig,
        before: &ConnectionVersion,
        has_password: bool,
        unmark: &str,
    ) -> Result<(), StorageError> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        if self.connection_version(config.id)?.saved_at != before.saved_at {
            // Both may have changed the secrets, and nobody knows which ones are left.
            return Err(StorageError::ConnectionChanged);
        }
        write_row(&tx, config, has_password)?;
        if !unmark.is_empty() {
            tx.execute(unmark, params![config.id.to_string()])?;
        }
        Ok(tx.commit()?)
    }

    /// Only now: until the row is saved, this is where it says that they are.
    fn forget_leftovers(
        &self,
        config: &ConnectionConfig,
        changes: &SecretChanges,
    ) -> Result<(), StorageError> {
        if config.ssh.is_some() && !changes.leftovers.is_empty() {
            // If the vault fails, the next start tries again.
            let _ = self.forget_direct_password(config.id);
            return Ok(());
        }
        let mut leftovers = changes.leftovers.iter();
        leftovers.try_for_each(|account| self.secrets.delete_secret(account))
    }
}

fn write_row(
    conn: &Connection,
    config: &ConnectionConfig,
    has_password: bool,
) -> Result<(), StorageError> {
    let now = Utc::now().to_rfc3339();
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
