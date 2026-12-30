//! Only one save, deletion or conversion of a connection at a time, whichever window does it. The
//! vault may keep one waiting for as long as the user likes, so the others do not wait: they are
//! told. The system lets the lock go when a program ends, however it ends. That is how a mark
//! left halfway is told from the one of a save that goes on.

use std::fs::{File, TryLockError};
use std::io::ErrorKind;
use std::path::PathBuf;

use uuid::Uuid;

use super::AppStore;
use crate::error::StorageError;

/// Until it is dropped. `None` if the store is in memory, where nobody else can be.
pub(super) struct ConnectionLock {
    file: Option<File>,
}

impl Drop for ConnectionLock {
    fn drop(&mut self) {
        // Closing the file is not enough: on Unix, a program that another thread is starting has a
        // copy of it until it runs, and that copy would keep the connection busy.
        if let Some(file) = &self.file {
            let _ = file.unlock();
        }
    }
}

impl AppStore {
    pub(super) fn lock_connection(&self, id: Uuid) -> Result<ConnectionLock, StorageError> {
        let Some(path) = self.lock_path(id) else {
            return Ok(ConnectionLock { file: None });
        };
        let mut options = File::options();
        let file = options
            .create(true)
            .write(true)
            .truncate(false)
            .open(path)?;
        match file.try_lock() {
            Ok(()) => Ok(ConnectionLock { file: Some(file) }),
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

    fn lock_path(&self, id: Uuid) -> Option<PathBuf> {
        self.lock_named(&id.to_string())
    }

    fn lock_named(&self, name: &str) -> Option<PathBuf> {
        let mut path = self.db_path.clone()?.into_os_string();
        path.push(format!("-{name}.lock"));
        Some(path.into())
    }
}

const APPROVER: &str = "approver";

/// Held by the one window that asks the user about the proposals of the agents.
pub(crate) struct ApproverLock {
    file: File,
}

impl Drop for ApproverLock {
    fn drop(&mut self) {
        // As above. And Windows may take its time after closing it.
        let _ = self.file.unlock();
    }
}

impl AppStore {
    /// `None` if somebody else has it, or if the store is in memory.
    pub(crate) fn lock_approver(&self) -> Result<Option<ApproverLock>, StorageError> {
        let Some(path) = self.lock_named(APPROVER) else {
            return Ok(None);
        };
        let mut options = File::options();
        let file = options
            .create(true)
            .write(true)
            .truncate(false)
            .open(path)?;
        match file.try_lock() {
            Ok(()) => Ok(Some(ApproverLock { file })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(err)) => Err(err.into()),
        }
    }

    /// Whether some window has it now. Several may ask at once.
    pub(crate) fn has_approver(&self) -> Result<bool, StorageError> {
        let Some(path) = self.lock_named(APPROVER) else {
            return Ok(false);
        };
        let file = match File::open(path) {
            Ok(file) => file,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(false),
            Err(err) => return Err(err.into()),
        };
        match file.try_lock_shared() {
            Ok(()) => {
                let _ = file.unlock();
                Ok(false)
            }
            Err(TryLockError::WouldBlock) => Ok(true),
            Err(TryLockError::Error(err)) => Err(err.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::secrets::MemorySecretStore;

    /// Another thread may be starting a program: until it is running, it has a copy of every open
    /// file, and whoever has already finished must not go on being in the way.
    #[test]
    fn a_copy_of_the_file_does_not_keep_a_connection_busy() {
        let folder = std::env::temp_dir().join(format!("dbcraft-lock-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&folder).unwrap();
        let vault = Arc::new(MemorySecretStore::default());
        let store = AppStore::open_at_path(&folder.join("db.sqlite"), vault).unwrap();
        let id = Uuid::new_v4();

        let first = store.lock_connection(id).unwrap();
        let copy = first.file.as_ref().unwrap().try_clone().unwrap();
        let second = store.lock_connection(id);
        assert!(matches!(second, Err(StorageError::ConnectionBusy)));
        drop(first);
        drop(store.lock_connection(id).unwrap());

        drop((copy, store));
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
