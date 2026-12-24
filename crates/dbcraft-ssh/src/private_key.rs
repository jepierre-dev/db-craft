use std::path::{Path, PathBuf};

use dbcraft_core::SshError;
use russh::keys::{decode_secret_key, Algorithm, PrivateKey};

/// Far above any real key: stops a file chosen by mistake from being loaded into memory.
const MAX_FILE_SIZE: u64 = 64 * 1024;

/// Reads and decrypts a private key. Deriving the encryption key is slow on purpose, so all of
/// it happens outside the async runtime.
pub(crate) async fn load(
    path: PathBuf,
    passphrase: Option<String>,
) -> Result<PrivateKey, SshError> {
    tokio::task::spawn_blocking(move || {
        let key = parse(&read(&path)?, passphrase.as_deref())?;
        check_type(key)
    })
    .await
    .map_err(|e| SshError::PrivateKey(e.to_string()))?
}

fn read(path: &Path) -> Result<String, SshError> {
    let failed = |e: std::io::Error| {
        SshError::PrivateKey(format!("no se pudo leer {} ({e})", path.display()))
    };
    if std::fs::metadata(path).map_err(failed)?.len() > MAX_FILE_SIZE {
        return Err(unsupported_format());
    }
    let bytes = std::fs::read(path).map_err(failed)?;
    String::from_utf8(bytes).map_err(|_| unsupported_format())
}

fn parse(text: &str, passphrase: Option<&str>) -> Result<PrivateKey, SshError> {
    if text.starts_with("ssh-") || text.starts_with("ecdsa-") {
        return Err(SshError::PrivateKey(
            "ese archivo es la clave pública. Elige el que se llama igual pero sin «.pub»".into(),
        ));
    }
    if !text.contains("BEGIN OPENSSH PRIVATE KEY") {
        return decode_secret_key(text, None).map_err(|_| unsupported_format());
    }
    let key = PrivateKey::from_openssh(text.trim_start()).map_err(|_| unsupported_format())?;
    if !key.is_encrypted() {
        return Ok(key);
    }
    match passphrase.filter(|p| !p.is_empty()) {
        None => Err(SshError::PassphraseRequired),
        Some(passphrase) => key.decrypt(passphrase).map_err(|e| match e {
            ssh_key::Error::Crypto => SshError::WrongPassphrase,
            _ => unsupported_format(),
        }),
    }
}

fn check_type(key: PrivateKey) -> Result<PrivateKey, SshError> {
    match key.algorithm() {
        Algorithm::Ed25519 | Algorithm::Ecdsa { .. } | Algorithm::Rsa { .. } => Ok(key),
        other => Err(SshError::PrivateKey(format!(
            "no se admiten claves de tipo {other}. Usa una Ed25519, ECDSA o RSA, o el agente SSH"
        ))),
    }
}

fn unsupported_format() -> SshError {
    SshError::PrivateKey(
        "el archivo no tiene un formato admitido. Conviértelo al de OpenSSH con \
         «ssh-keygen -p -f archivo»"
            .into(),
    )
}
