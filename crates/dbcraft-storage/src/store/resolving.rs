//! A connection ready to be opened. Its secrets are always the ones of the destination they go
//! to: if somebody saves it while the vault is read, everything is read again.

use dbcraft_core::ConnectionConfig;
use uuid::Uuid;

use super::AppStore;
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
        self.resolve(config.id, || Ok(config.clone()))
    }

    /// To open a saved connection: with its details as they are saved now, whatever `config` says.
    /// It only counts for what the user has typed, or if it was never saved.
    pub fn resolve_saved(
        &self,
        config: &ConnectionConfig,
    ) -> Result<ConnectionConfig, StorageError> {
        self.resolve(config.id, || {
            let Some(mut saved) = self.saved_connection(config.id)? else {
                return Ok(config.clone());
            };
            let has_typed = config.password.is_some() || config.ssh_secret.is_some();
            let is_the_same = config.same_destination(&saved)
                && (&config.ssh, &config.username, config.tls)
                    == (&saved.ssh, &saved.username, saved.tls);
            if has_typed && !is_the_same {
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
        details: impl Fn() -> Result<ConnectionConfig, StorageError>,
    ) -> Result<ConnectionConfig, StorageError> {
        for _ in 0..ATTEMPTS {
            let version = self.connection_version(id)?;
            if !version.is_settled() {
                return Err(StorageError::ConnectionUnsettled);
            }
            let ready = self.secret_reader().resolve(&details()?, &version)?;
            if self.connection_version(id)? == version {
                return Ok(ready);
            }
        }
        Err(StorageError::ConnectionChanged)
    }

    pub fn saved_connection(&self, id: Uuid) -> Result<Option<ConnectionConfig>, StorageError> {
        // An identifier has nothing that could be mistaken for SQL.
        Ok(self.connections_where(&format!("id = '{id}'"))?.pop())
    }
}
