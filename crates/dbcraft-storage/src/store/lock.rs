//! Only one save, deletion or conversion of a connection at a time, whichever window does it. The
//! vault may keep one waiting for as long as the user likes, so the others do not wait: they are
//! told. The system lets the lock go when a program ends, however it ends. That is how a mark
//! left halfway is told from the one of a save that goes on.

use std::fs::{File, TryLockError};

use uuid::Uuid;

use super::AppStore;
use crate::error::StorageError;

/// Until it is dropped. `None` if the store is in memory, where nobody else can be.
pub(super) struct ConnectionLock {
    _file: Option<File>,
}

impl AppStore {
    pub(super) fn lock_connection(&self, id: Uuid) -> Result<ConnectionLock, StorageError> {
        let Some(path) = self.lock_path(id) else {
            return Ok(ConnectionLock { _file: None });
        };
        let mut options = File::options();
        let file = options
            .create(true)
            .write(true)
            .truncate(false)
            .open(path)?;
        match file.try_lock() {
            Ok(()) => Ok(ConnectionLock { _file: Some(file) }),
            Err(TryLockError::WouldBlock) => Err(StorageError::ConnectionBusy),
            Err(TryLockError::Error(err)) => Err(err.into()),
        }
    }

    /// For a connection that no longer exists.
    pub(super) fn forget_lock(&self, id: Uuid) {
        if let Some(path) = self.lock_path(id) {
            let _ = std::fs::remove_file(path);
        }
    }

    fn lock_path(&self, id: Uuid) -> Option<std::path::PathBuf> {
        let mut path = self.db_path.clone()?.into_os_string();
        path.push(format!("-{id}.lock"));
        Some(path.into())
    }
}
