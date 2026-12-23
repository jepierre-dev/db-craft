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

    /// The rows of a result could not be kept or recovered. Nothing is wrong with the query.
    #[error("{0}")]
    Storage(String),

    /// The rows already read are still valid, but the rest need a new execution.
    #[error("La lectura se cerró: {0}")]
    ReadEnded(String),
}

impl DbError {
    /// Somebody asked for more rows of a read that is not open any more.
    pub fn read_ended() -> Self {
        DbError::ReadEnded("pasó un tiempo sin usarse o se ejecutó otra cosa".to_string())
    }
}
