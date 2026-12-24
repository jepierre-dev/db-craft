//! A connection and its secrets are saved in two places, and the vault may take as long as the
//! user does to answer. The database is never locked meanwhile. Instead, a mark says that they
//! may not match, until the row is saved too. It stays there if the program ends halfway.
use std::sync::atomic::{AtomicBool, Ordering};

use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use uuid::Uuid;

use super::tunnel_target::Stored;
use super::AppStore;
use crate::error::StorageError;
use crate::secrets::SecretStore;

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
    pub(super) stored: Option<Stored>,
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
        let sql = "SELECT updated_at, ssh_config IS NOT NULL, tunnel_target IS NOT NULL,
                       has_password,
                       EXISTS (SELECT 1 FROM connection_saves WHERE connection_id = ?1)
                   FROM connections WHERE id = ?1";
        let row = self.conn.query_row(sql, params![id.to_string()], |row| {
            Ok(ConnectionVersion {
                saved_at: row.get(0)?,
                is_being_saved: row.get(4)?,
                stored: Some(Stored::new(row.get(1)?, row.get(2)?, row.get(3)?)),
            })
        });
        Ok(row.optional()?.unwrap_or(ConnectionVersion {
            saved_at: None,
            is_being_saved: false,
            stored: None,
        }))
    }

    pub(super) fn forget_saves(&self, id: Uuid) -> Result<(), StorageError> {
        self.conn.execute(UNMARK_ALL, params![id.to_string()])?;
        Ok(())
    }

    /// Changes the secrets with `write_secrets` and then the row with `write_row`, in the same
    /// transaction that takes the mark away.
    pub(super) fn save_in_steps<T>(
        &self,
        id: Uuid,
        write_secrets: impl FnOnce(&dyn SecretStore, Option<Stored>) -> Result<T, StorageError>,
        write_row: impl FnOnce(&Transaction<'_>, Option<Stored>, T) -> Result<(), StorageError>,
    ) -> Result<Option<Stored>, StorageError> {
        let save = Uuid::new_v4().to_string();
        let before = self.connection_version(id)?;
        self.conn.execute(MARK, params![save, id.to_string()])?;
        let watched = Watched {
            secrets: self.secrets.as_ref(),
            changed: AtomicBool::new(false),
        };
        let steps = || {
            let written = write_secrets(&watched, before.stored)?;
            let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
            if self.connection_version(id)?.saved_at != before.saved_at {
                // Both have changed the secrets, and nobody knows which ones are left.
                return Err(StorageError::ConnectionChanged);
            }
            write_row(&tx, before.stored, written)?;
            // Also the ones left by saves that never ended. One that goes on in another window
            // finds out that this one went first, and puts its mark back.
            tx.execute(UNMARK_ALL, params![id.to_string()])?;
            Ok(tx.commit()?)
        };
        let result = steps();
        if result.is_err() {
            // Another save may have taken the mark away in the meantime.
            let _ = match watched.changed.load(Ordering::Relaxed) {
                true => self.conn.execute(MARK, params![save, id.to_string()]),
                false => self.conn.execute(UNMARK, params![save]),
            };
        }
        result.map(|()| before.stored)
    }
}
