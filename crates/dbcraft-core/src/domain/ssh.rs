use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// SSH server used to reach a database that is not directly accessible. Holds no secrets: the
/// password or key passphrase is handed over separately when connecting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshConfig {
    pub host: String,
    #[serde(default = "default_ssh_port")]
    pub port: u16,
    pub username: String,
    pub auth: SshAuthMethod,
}

pub const DEFAULT_SSH_PORT: u16 = 22;

fn default_ssh_port() -> u16 {
    DEFAULT_SSH_PORT
}

/// How the user proves who they are to the SSH server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SshAuthMethod {
    Password,
    /// Private key in OpenSSH format. If it is encrypted, the secret is its passphrase.
    PrivateKey {
        path: PathBuf,
    },
    /// Keys held by the SSH agent of this computer.
    Agent,
}

impl SshConfig {
    pub fn validate(&self) -> Result<(), SshError> {
        let problem = if self.host.trim().is_empty() {
            "falta el servidor"
        } else if self.port == 0 {
            "el puerto debe estar entre 1 y 65535"
        } else if self.username.trim().is_empty() {
            "falta el usuario"
        } else if matches!(&self.auth, SshAuthMethod::PrivateKey { path } if path.as_os_str().is_empty())
        {
            "falta el archivo de la clave privada"
        } else {
            return Ok(());
        };
        Err(SshError::InvalidConfig(problem.to_string()))
    }
}

/// Public identity of an SSH server, in the format `ssh-keygen -l` shows.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct HostFingerprint {
    /// Key type, e.g. `ssh-ed25519`.
    pub algorithm: String,
    /// `SHA256:` followed by the digest in unpadded base64.
    pub sha256: String,
}

impl fmt::Display for HostFingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.sha256, self.algorithm)
    }
}

/// Port to the app's own list of trusted SSH servers, kept apart from the user's `known_hosts`.
///
/// Calls may block; the tunnel makes them outside the async runtime.
pub trait HostKeyStore: Send + Sync {
    fn trusted(&self, host: &str, port: u16) -> Result<Vec<HostFingerprint>, String>;

    /// Records a server the user has just accepted after `SshError::UnknownHost`. It must fail
    /// instead of replacing another fingerprint: a changed key is never accepted on the spot.
    fn trust(&self, host: &str, port: u16, fingerprint: &HostFingerprint) -> Result<(), String>;
}

/// Why an SSH tunnel failed. Each variant calls for a different reaction from the user.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SshError {
    #[error("Configuración SSH inválida: {0}")]
    InvalidConfig(String),

    #[error("No se pudo llegar al servidor SSH {host}:{port}: {reason}")]
    Network {
        host: String,
        port: u16,
        reason: String,
    },

    #[error(
        "No se conoce el servidor SSH {host}:{port}. Su huella es {fingerprint}: compárala con la \
         que te dé quien lo administra antes de confiar en él"
    )]
    UnknownHost {
        host: String,
        port: u16,
        fingerprint: HostFingerprint,
    },

    #[error(
        "La clave del servidor SSH {host}:{port} ha cambiado y se ha rechazado la conexión. \
         Alguien podría estar suplantándolo. Huella recibida: {received}. Si el cambio es \
         legítimo, confírmalo con quien lo administra y borra antes la huella guardada"
    )]
    HostKeyChanged {
        host: String,
        port: u16,
        received: HostFingerprint,
        known: Vec<HostFingerprint>,
    },

    #[error(
        "La clave del servidor SSH {host}:{port} está marcada como revocada en known_hosts y se \
         ha rechazado la conexión. Huella recibida: {received}"
    )]
    HostKeyRevoked {
        host: String,
        port: u16,
        received: HostFingerprint,
    },

    #[error("No se pudo comprobar la identidad del servidor SSH: {0}")]
    TrustUnavailable(String),

    #[error("La clave privada SSH está protegida: escribe su frase de contraseña")]
    PassphraseRequired,

    #[error("La frase de contraseña de la clave privada SSH no es correcta")]
    WrongPassphrase,

    #[error("No se pudo usar la clave privada SSH: {0}")]
    PrivateKey(String),

    #[error("No se pudo usar el agente SSH: {0}")]
    Agent(String),

    #[error("El servidor SSH rechazó al usuario «{username}»: {reason}")]
    Authentication { username: String, reason: String },

    #[error("El servidor SSH no pudo llegar a {host}:{port}: {reason}")]
    Destination {
        host: String,
        port: u16,
        reason: String,
    },

    #[error("Se perdió la conexión con el servidor SSH")]
    ConnectionLost,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(auth: SshAuthMethod) -> SshConfig {
        SshConfig {
            host: "bastion".into(),
            port: DEFAULT_SSH_PORT,
            username: "ana".into(),
            auth,
        }
    }

    #[test]
    fn incomplete_configurations_are_explained() {
        assert_eq!(config(SshAuthMethod::Agent).validate(), Ok(()));
        let mut no_host = config(SshAuthMethod::Agent);
        no_host.host = "  ".into();
        let mut no_user = config(SshAuthMethod::Password);
        no_user.username.clear();
        let mut no_port = config(SshAuthMethod::Password);
        no_port.port = 0;
        let no_key = config(SshAuthMethod::PrivateKey {
            path: PathBuf::new(),
        });
        for (cfg, expected) in [
            (no_host, "servidor"),
            (no_user, "usuario"),
            (no_port, "puerto"),
            (no_key, "clave privada"),
        ] {
            let message = cfg.validate().unwrap_err().to_string();
            assert!(message.contains(expected), "{message}");
        }
    }

    #[test]
    fn stored_configurations_round_trip_and_default_to_port_22() {
        let original = config(SshAuthMethod::PrivateKey {
            path: "id_ed25519".into(),
        });
        let json = serde_json::to_string(&original).unwrap();
        assert_eq!(serde_json::from_str::<SshConfig>(&json).unwrap(), original);

        let short = r#"{"host":"bastion","username":"ana","auth":"Password"}"#;
        assert_eq!(serde_json::from_str::<SshConfig>(short).unwrap().port, 22);
    }
}
