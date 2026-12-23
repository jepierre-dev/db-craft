use aws_lc_rs::aead::{Aad, Nonce, RandomizedNonceKey, AES_256_GCM, NONCE_LEN};
use uuid::Uuid;

use crate::error::StorageError;
use crate::secrets::SecretStore;

const KEY_LEN: usize = 32;

/// Version of the encrypted format. It is authenticated together with the row it belongs to.
pub(crate) const ENCRYPTED_FORMAT: i64 = 1;

/// Encrypts the text of the consoles with AES-256-GCM and a new random nonce on every write.
pub(crate) struct ConsoleCipher {
    key: RandomizedNonceKey,
}

/// What a vault that answers says about the key.
pub(crate) enum StoredKey {
    Ready(ConsoleCipher),
    Missing,
    /// There is something in its place that is not a key.
    Invalid,
}

impl StoredKey {
    pub fn cipher(self) -> Option<ConsoleCipher> {
        match self {
            Self::Ready(cipher) => Some(cipher),
            Self::Missing | Self::Invalid => None,
        }
    }
}

impl ConsoleCipher {
    /// Reads the key from the vault. An error always means that the vault itself failed.
    pub fn load(secrets: &dyn SecretStore, account: &str) -> Result<StoredKey, StorageError> {
        Ok(match secrets.get_secret(account)? {
            Some(encoded) => match Self::from_encoded(&encoded) {
                Ok(cipher) => StoredKey::Ready(cipher),
                Err(_) => StoredKey::Invalid,
            },
            None => StoredKey::Missing,
        })
    }

    /// Creates the key. Only valid when nothing was encrypted with a previous one.
    pub fn create(secrets: &dyn SecretStore, account: &str) -> Result<Self, StorageError> {
        let mut bytes = [0u8; KEY_LEN];
        aws_lc_rs::rand::fill(&mut bytes).map_err(|_| failure("no se pudo generar la clave"))?;
        let encoded: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        secrets.set_secret(account, &encoded)?;
        // Read back: it proves that the vault keeps it, and if another window has just created
        // one too, both end up using the same.
        Self::load(secrets, account)?
            .cipher()
            .ok_or_else(|| failure("el llavero no conservó la clave"))
    }

    fn from_encoded(encoded: &str) -> Result<Self, StorageError> {
        let invalid = || failure("la clave de las consolas no es válida");
        if encoded.len() != KEY_LEN * 2 || !encoded.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(invalid());
        }
        let mut bytes = [0u8; KEY_LEN];
        for (i, byte) in bytes.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&encoded[i * 2..i * 2 + 2], 16).map_err(|_| invalid())?;
        }
        let key = RandomizedNonceKey::new(&AES_256_GCM, &bytes).map_err(|_| invalid())?;
        Ok(Self { key })
    }

    /// Returns the nonce followed by the encrypted text and its tag.
    pub fn seal(&self, row: Uuid, plain: &[u8]) -> Result<Vec<u8>, StorageError> {
        let mut text = plain.to_vec();
        let nonce = self
            .key
            .seal_in_place_append_tag(Aad::from(associated_data(row)), &mut text)
            .map_err(|_| failure("no se pudo cifrar una consola"))?;
        let mut sealed = Vec::with_capacity(NONCE_LEN + text.len());
        sealed.extend_from_slice(nonce.as_ref());
        sealed.append(&mut text);
        Ok(sealed)
    }

    /// `None` when the row was altered, moved from another one or encrypted with another key.
    pub fn open(&self, row: Uuid, sealed: &[u8]) -> Option<Vec<u8>> {
        let (nonce, text) = sealed.split_first_chunk::<NONCE_LEN>()?;
        let mut text = text.to_vec();
        let aad = Aad::from(associated_data(row));
        let plain = self
            .key
            .open_in_place(Nonce::from(nonce), aad, &mut text)
            .ok()?;
        Some(plain.to_vec())
    }
}

/// Ties the text to its row and format, so rows cannot be swapped.
fn associated_data(row: Uuid) -> Vec<u8> {
    let mut data = b"db-craft/console/".to_vec();
    data.extend_from_slice(&ENCRYPTED_FORMAT.to_be_bytes());
    data.extend_from_slice(row.as_bytes());
    data
}

fn failure(reason: &str) -> StorageError {
    StorageError::Secret(reason.to_string())
}
