//! A connection ready to be opened. Its secrets are always the ones of the destination they go
//! to: if somebody saves it while the vault is read, everything is read again.

use dbcraft_core::ConnectionConfig;
use uuid::Uuid;

use super::{AppStore, SavedAt};
use crate::error::StorageError;

#[cfg(test)]
mod tests;

/// Nobody saves a connection this many times in a row while it is being opened.
const ATTEMPTS: usize = 3;

impl AppStore {
    /// Adds the stored secrets to `config`, whose details are the ones the user has in front.
    pub fn resolve_with_secret(
        &self,
        config: &ConnectionConfig,
    ) -> Result<ConnectionConfig, StorageError> {
        self.resolve(config.id, None, || Ok(config.clone()))
    }

    /// The same, but only if the secrets are the ones of what was `read`.
    pub fn resolve_version(
        &self,
        config: &ConnectionConfig,
        read: Option<&SavedAt>,
    ) -> Result<ConnectionConfig, StorageError> {
        self.resolve(config.id, Some(read), || Ok(config.clone()))
    }

    /// To open a saved connection: with its details as they are saved now, whatever `config` says.
    /// It only counts for what the user has typed, or if it was never saved.
    pub fn resolve_saved(
        &self,
        config: &ConnectionConfig,
    ) -> Result<ConnectionConfig, StorageError> {
        self.resolve(config.id, None, || {
            let Some(mut saved) = self.saved_connection(config.id)? else {
                return Ok(config.clone());
            };
            let has_typed = config.password.is_some() || config.ssh_secret.is_some();
            if has_typed && !config.connects_like(&saved) {
                return Err(StorageError::ConnectionChanged);
            }
            saved.password.clone_from(&config.password);
            saved.ssh_secret.clone_from(&config.ssh_secret);
            Ok(saved)
        })
    }

    fn resolve(
        &self,
        id: Uuid,
        read: Option<Option<&SavedAt>>,
        details: impl Fn() -> Result<ConnectionConfig, StorageError>,
    ) -> Result<ConnectionConfig, StorageError> {
        for _ in 0..ATTEMPTS {
            let version = match read {
                Some(read) => self.version_read(id, read)?,
                None => self.connection_version(id)?,
            };
            if !version.is_settled() {
                // It says whether somebody is still saving it.
                self.lock_connection(id)?;
                return Err(StorageError::ConnectionUnsettled);
            }
            let ready = self.secret_reader().resolve(&details()?, &version)?;
            if self.connection_version(id)? == version {
                return Ok(ready);
            }
        }
        Err(StorageError::ConnectionChanged)
    }

    fn saved_connection(&self, id: Uuid) -> Result<Option<ConnectionConfig>, StorageError> {
        // An identifier has nothing that could be mistaken for SQL.
        let mut saved = self.connections_where(&format!("id = '{id}'"))?;
        Ok(saved.pop().map(|(config, _)| config))
    }
}
