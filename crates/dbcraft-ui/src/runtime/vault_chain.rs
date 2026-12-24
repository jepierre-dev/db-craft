//! Changes of the same connection, one after another.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use dbcraft_core::ConnectionConfig;
use dbcraft_storage::{AppStore, Saved, SavedAt, StorageError};
use uuid::Uuid;

/// What a change did.
#[derive(Debug)]
pub enum Done {
    Saved(Saved),
    /// Which one the connection was, and which one it is now. `None` if it no longer exists.
    Moved(Option<(SavedAt, SavedAt)>),
    Other,
}

/// Changes of a connection asked for one after another. Each one is only valid over the one
/// before, which may still be waiting for the vault.
#[derive(Clone, Default)]
pub struct Chain(Arc<Mutex<Link>>);

#[derive(Default)]
struct Link {
    read: Option<SavedAt>,
    has_failed: bool,
}

impl Chain {
    pub fn over(read: Option<SavedAt>) -> Self {
        Self(Arc::new(Mutex::new(Link {
            read,
            has_failed: false,
        })))
    }

    fn link(&self) -> MutexGuard<'_, Link> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn read(&self) -> Option<SavedAt> {
        self.link().read.clone()
    }

    pub fn save(&self, store: &AppStore, config: &ConnectionConfig) -> Result<Done, StorageError> {
        if self.link().has_failed {
            return Err(StorageError::EarlierSaveFailed);
        }
        let saved = store.save_connection_over(config, self.read().as_ref());
        let mut link = self.link();
        match saved {
            Ok(saved) => {
                link.read = Some(saved.at.clone());
                Ok(Done::Saved(saved))
            }
            Err(err) => {
                link.has_failed = true;
                Err(err)
            }
        }
    }

    pub fn move_to_group(
        &self,
        store: &AppStore,
        id: Uuid,
        group: Option<&str>,
    ) -> Result<Done, StorageError> {
        let moved = store.move_connection_to_group(id, group)?;
        let mut link = self.link();
        if let Some((_, after)) = moved.as_ref().filter(|m| link.read.as_ref() == Some(&m.0)) {
            link.read = Some(after.clone());
        }
        Ok(Done::Moved(moved))
    }

    pub fn delete(&self, store: &AppStore, id: Uuid) -> Result<Done, StorageError> {
        store.delete_connection_over(id, self.read().as_ref())?;
        Ok(Done::Other)
    }
}
