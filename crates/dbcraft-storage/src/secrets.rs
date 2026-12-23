use std::collections::HashMap;
use std::sync::Mutex;

use uuid::Uuid;

use crate::error::StorageError;

const SERVICE_NAME: &str = "db-craft";

/// Abstraction over secret storage (OS credential vault in production, in-memory in tests).
pub trait SecretStore: Send + Sync {
    fn set_password(&self, connection_id: Uuid, password: &str) -> Result<(), StorageError>;
    fn get_password(&self, connection_id: Uuid) -> Result<Option<String>, StorageError>;
    fn delete_password(&self, connection_id: Uuid) -> Result<(), StorageError>;
}

/// Stores database passwords in the OS native credential vault
/// (Windows Credential Manager, macOS Keychain, Linux Secret Service).
#[derive(Debug, Default)]
pub struct KeyringSecretStore;

impl KeyringSecretStore {
    pub fn new() -> Self {
        Self
    }

    fn entry(connection_id: Uuid) -> Result<keyring::Entry, StorageError> {
        let account = format!("conn:{connection_id}");
        keyring::Entry::new(SERVICE_NAME, &account).map_err(|e| StorageError::Secret(e.to_string()))
    }
}

impl SecretStore for KeyringSecretStore {
    fn set_password(&self, connection_id: Uuid, password: &str) -> Result<(), StorageError> {
        let entry = Self::entry(connection_id)?;
        entry
            .set_password(password)
            .map_err(|e| StorageError::Secret(e.to_string()))
    }

    fn get_password(&self, connection_id: Uuid) -> Result<Option<String>, StorageError> {
        let entry = Self::entry(connection_id)?;
        match entry.get_password() {
            Ok(pwd) => Ok(Some(pwd)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(StorageError::Secret(e.to_string())),
        }
    }

    fn delete_password(&self, connection_id: Uuid) -> Result<(), StorageError> {
        let entry = Self::entry(connection_id)?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(StorageError::Secret(e.to_string())),
        }
    }
}

/// In-memory secret store for deterministic unit tests without touching the OS keychain.
#[derive(Debug, Default)]
pub struct MemorySecretStore {
    secrets: Mutex<HashMap<Uuid, String>>,
}

impl MemorySecretStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl SecretStore for MemorySecretStore {
    fn set_password(&self, connection_id: Uuid, password: &str) -> Result<(), StorageError> {
        self.secrets
            .lock()
            .unwrap()
            .insert(connection_id, password.to_string());
        Ok(())
    }

    fn get_password(&self, connection_id: Uuid) -> Result<Option<String>, StorageError> {
        Ok(self.secrets.lock().unwrap().get(&connection_id).cloned())
    }

    fn delete_password(&self, connection_id: Uuid) -> Result<(), StorageError> {
        self.secrets.lock().unwrap().remove(&connection_id);
        Ok(())
    }
}
