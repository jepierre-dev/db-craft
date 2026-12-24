use rusqlite::params;
use uuid::Uuid;

use super::saving::Watched;
use super::{AppStore, SavedAt};
use crate::connection_secrets::SecretChanges;
use crate::error::StorageError;

impl AppStore {
    /// Deletes a connection and its secrets.
    pub fn delete_connection(&self, id: Uuid) -> Result<(), StorageError> {
        let _lock = self.lock_connection(id)?;
        self.delete(id)
    }

    /// The same, but only if it is still as it was `read`, or if somebody has already deleted it.
    pub fn delete_connection_over(
        &self,
        id: Uuid,
        read: Option<&SavedAt>,
    ) -> Result<(), StorageError> {
        let _lock = self.lock_connection(id)?;
        if self.saved_at(id)?.is_some() {
            self.version_read(id, read)?;
        }
        self.delete(id)
    }

    fn delete(&self, id: Uuid) -> Result<(), StorageError> {
        let before = self.connection_version(id)?;
        // Secrets first: if the vault fails, the row survives and the user can retry.
        let watched = Watched::deleting(self.secrets.as_ref());
        let changes = SecretChanges::to_delete(id, before.stored.as_ref());
        let deleted = changes.apply(&watched).and_then(|_| {
            let sql = "DELETE FROM connections WHERE id = ?1";
            Ok(self.conn.execute(sql, params![id.to_string()])?)
        });
        if let Err(err) = deleted {
            let is_lost = before.stored.is_some() && watched.has_changed();
            return Err(match is_lost {
                true => StorageError::DeletedHalfway(Box::new(err)),
                false => err,
            });
        }
        self.forget_saves(id)?;
        self.forget_deleted_tunnel(&id.to_string())?;
        self.forget_lock(id);
        Ok(())
    }
}
