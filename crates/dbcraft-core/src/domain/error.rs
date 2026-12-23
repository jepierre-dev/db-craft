use thiserror::Error;

use crate::domain::ssh::SshError;

/// Unified error type returned by all database drivers and core operations.
#[derive(Debug, Error)]
pub enum DbError {
    #[error("Error de conexión: {0}")]
    Connection(String),

    /// Kept typed: the user must be asked about an unknown server or a missing passphrase.
    #[error(transparent)]
    Ssh(#[from] SshError),

    #[error("Error ejecutando consulta: {0}")]
    Query(String),

    #[error("Consulta cancelada por el usuario")]
    Cancelled,

    #[error("Motor no soportado: {0}")]
    UnsupportedEngine(String),

    #[error("Operación no soportada por este motor: {0}")]
    UnsupportedOperation(String),

    #[error("Configuración inválida: {0}")]
    InvalidConfig(String),

    #[error("Error interno: {0}")]
    Internal(String),
}
