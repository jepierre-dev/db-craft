//! Several windows can show the same connection. What one of them does is only valid if the
//! connection is still the one it read: otherwise the server of one would end up with the
//! password of another.
//!
//! The database stays locked while the vault is used, so that nobody sees them halfway.

use dbcraft_core::services::MigrationGuard;
use dbcraft_core::ConnectionConfig;
use rusqlite::{params, OptionalExtension, Transaction, TransactionBehavior};
use uuid::Uuid;

use super::AppStore;
use crate::error::StorageError;

#[cfg(test)]
mod tests;

/// Which of the times that a connection has been saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectionVersion(pub(super) String);

impl AppStore {
    /// Like `save_connection`, but only if it is still as it was read, or if it does not exist
    /// and was never read.
    pub fn save_connection_over(
        &self,
        config: &ConnectionConfig,
        read: Option<&ConnectionVersion>,
    ) -> Result<(), StorageError> {
        // First, so that sessions already open obey a new restriction even if saving fails.
        MigrationGuard::connection_saved(config);
        self.if_unchanged(config.id, read, || self.write_connection(config))
    }

    /// The vault is not needed, nor is it known whether the rest is as it was read.
    pub fn move_connection_to_group(
        &self,
        id: Uuid,
        group: Option<&str>,
    ) -> Result<(), StorageError> {
        let now = chrono::Utc::now().to_rfc3339();
        self.conn.execute(
            "UPDATE connections SET group_name = ?2, updated_at = ?3 WHERE id = ?1",
            params![id.to_string(), group, now],
        )?;
        Ok(())
    }

    /// Like `resolve_with_secret`, but only if the password is the one of what was read.
    pub fn resolve_version(
        &self,
        config: &ConnectionConfig,
        read: Option<&ConnectionVersion>,
    ) -> Result<ConnectionConfig, StorageError> {
        if config.password.is_some() {
            return Ok(config.clone());
        }
        self.if_unchanged(config.id, read, || self.resolve_with_secret(config))
    }

    /// Like `delete_connection`, but only if it is still as it was read or it no longer exists.
    pub fn delete_connection_over(
        &self,
        id: Uuid,
        read: Option<&ConnectionVersion>,
    ) -> Result<(), StorageError> {
        let read = read.filter(|_| self.version(id).is_ok_and(|now| now.is_some()));
        self.if_unchanged(id, read, || self.delete_connection(id))
    }

    fn version(&self, id: Uuid) -> Result<Option<ConnectionVersion>, StorageError> {
        let sql = "SELECT updated_at FROM connections WHERE id = ?1";
        let version = self
            .conn
            .query_row(sql, params![id.to_string()], |row| row.get(0));
        Ok(version.optional()?.map(ConnectionVersion))
    }

    fn if_unchanged<T>(
        &self,
        id: Uuid,
        read: Option<&ConnectionVersion>,
        action: impl FnOnce() -> Result<T, StorageError>,
    ) -> Result<T, StorageError> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        if self.version(id)?.as_ref() != read {
            return Err(StorageError::ConnectionChanged);
        }
        let done = action()?;
        tx.commit()?;
        Ok(done)
    }
}
