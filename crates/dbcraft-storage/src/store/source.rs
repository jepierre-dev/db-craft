use std::path::PathBuf;
use std::sync::Arc;

use super::{AppStore, Role};
use crate::error::StorageError;
use crate::secrets::SecretStore;

/// What another thread needs to open the same database. Whatever uses the vault goes there: it
/// may wait for the user, and an `AppStore` cannot be shared.
#[derive(Clone)]
pub struct StoreSource {
    path: PathBuf,
    secrets: Arc<dyn SecretStore>,
}

impl StoreSource {
    pub fn open(&self) -> Result<AppStore, StorageError> {
        AppStore::open_as(&self.path, Arc::clone(&self.secrets), Role::Guest)
    }
}

impl AppStore {
    /// `None` when the store is in memory. Its vault is in memory too, and never waits.
    pub fn source(&self) -> Option<StoreSource> {
        Some(StoreSource {
            path: self.db_path.clone()?,
            secrets: Arc::clone(&self.secrets),
        })
    }
}
