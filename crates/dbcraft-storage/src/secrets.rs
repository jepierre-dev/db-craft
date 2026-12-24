use std::collections::HashMap;
use std::sync::Mutex;

use uuid::Uuid;

use crate::error::StorageError;

const SERVICE_NAME: &str = "db-craft";

/// Abstraction over secret storage (OS credential vault in production, in-memory in tests).
///
/// `get_secret` must tell "there is none" (`Ok(None)`) from "the vault failed" (`Err`): the
/// console key is only created in the first case.
pub trait SecretStore: Send + Sync {
    fn set_secret(&self, account: &str, secret: &str) -> Result<(), StorageError>;
    fn get_secret(&self, account: &str) -> Result<Option<String>, StorageError>;
    fn delete_secret(&self, account: &str) -> Result<(), StorageError>;

    fn set_password(&self, connection_id: Uuid, password: &str) -> Result<(), StorageError> {
        self.set_secret(&password_account(connection_id), password)
    }

    fn get_password(&self, connection_id: Uuid) -> Result<Option<String>, StorageError> {
        self.get_secret(&password_account(connection_id))
    }

    fn delete_password(&self, connection_id: Uuid) -> Result<(), StorageError> {
        self.delete_secret(&password_account(connection_id))
    }
}

pub(crate) fn password_account(connection_id: Uuid) -> String {
    format!("conn:{connection_id}")
}

/// Stores secrets in the OS native credential vault
/// (Windows Credential Manager, macOS Keychain, Linux Secret Service).
#[derive(Debug, Default)]
pub struct KeyringSecretStore;

impl KeyringSecretStore {
    pub fn new() -> Self {
        Self
    }

    fn entry(account: &str) -> Result<keyring::Entry, StorageError> {
        keyring::Entry::new(SERVICE_NAME, account).map_err(|e| StorageError::Secret(e.to_string()))
    }
}

impl SecretStore for KeyringSecretStore {
    fn set_secret(&self, account: &str, secret: &str) -> Result<(), StorageError> {
        Self::entry(account)?
            .set_password(secret)
            .map_err(|e| StorageError::Secret(e.to_string()))
    }

    fn get_secret(&self, account: &str) -> Result<Option<String>, StorageError> {
        match Self::entry(account)?.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(StorageError::Secret(e.to_string())),
        }
    }

    fn delete_secret(&self, account: &str) -> Result<(), StorageError> {
        match Self::entry(account)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(StorageError::Secret(e.to_string())),
        }
    }
}

/// In-memory secret store for deterministic unit tests without touching the OS keychain.
#[derive(Debug, Default)]
pub struct MemorySecretStore {
    secrets: Mutex<HashMap<String, String>>,
}

impl MemorySecretStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl SecretStore for MemorySecretStore {
    fn set_secret(&self, account: &str, secret: &str) -> Result<(), StorageError> {
        self.secrets
            .lock()
            .unwrap()
            .insert(account.to_string(), secret.to_string());
        Ok(())
    }

    fn get_secret(&self, account: &str) -> Result<Option<String>, StorageError> {
        Ok(self.secrets.lock().unwrap().get(account).cloned())
    }

    fn delete_secret(&self, account: &str) -> Result<(), StorageError> {
        self.secrets.lock().unwrap().remove(account);
        Ok(())
    }
}
