use thiserror::Error;

use crate::domain::ssh::SshError;
use crate::domain::EngineKind;
use crate::services::sql_safety::tries_to_write;

/// Unified error type returned by all database drivers and core operations.
#[derive(Debug, Error)]
pub enum DbError {
    #[error("Error de conexión: {0}")]
    Connection(String),

    /// The server could not prove who it is. `detail` names it, and the names in its certificate,
    /// so it is not for those who may not know the address.
    #[error("Error de conexión: {reason} ({detail})")]
    Certificate { reason: String, detail: String },

    /// Kept typed: the user must be asked about an unknown server or a missing passphrase.
    #[error(transparent)]
    Ssh(#[from] SshError),

    #[error("Error ejecutando consulta: {0}")]
    Query(String),

    /// The answer about something that could already be saved never came.
    #[error(
        "No se sabe si los cambios quedaron guardados, porque el servidor no lo confirmó ({0}).\n\
         No se ha repetido nada: comprueba los datos antes de volver a intentarlo"
    )]
    Unconfirmed(String),

    /// The server accepts the `COMMIT` of a failed transaction, but what it does is undo it.
    #[error(
        "La transacción se deshizo y no se guardó nada: ya había fallado antes, y en ese caso el \
         servidor descarta todos sus cambios aunque se le pida confirmarlos"
    )]
    Undone,

    #[error("Consulta cancelada por el usuario")]
    Cancelled,

    #[error("Motor no soportado: {0}")]
    UnsupportedEngine(String),

    #[error("Operación no soportada por este motor: {0}")]
    UnsupportedOperation(String),

    /// A guarded read stopped something that is not reading. A mistake in the SQL is not this.
    #[error("Operación no permitida: {0}")]
    Blocked(String),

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
    /// Names the real reason when a guarded read of `sql` failed because it wanted to write. The
    /// engine may have answered with a syntax error, as a write does not fit where a query goes.
    pub fn or_blocked_write(self, sql: &str, engine: EngineKind) -> Self {
        match self {
            Self::Query(_) | Self::UnsupportedOperation(_) if tries_to_write(sql, engine) => {
                Self::Blocked("la sentencia escribe y aquí solo se puede leer".to_string())
            }
            other => other,
        }
    }

    /// For a write that ended well: if only the rows it returned could not be kept, the user must
    /// not take it for a failed one and repeat it. Any other error stays as it is.
    pub fn after_a_done_write(self) -> Self {
        match self {
            Self::Storage(reason) => Self::Storage(format!(
                "La sentencia terminó bien y sus cambios sí se hicieron: no la repitas. Solo no \
                 se pudieron mostrar las filas que devolvió ({reason})"
            )),
            other => other,
        }
    }

    /// Somebody asked for more rows of a read that is not open any more.
    pub fn read_ended() -> Self {
        DbError::ReadEnded("pasó un tiempo sin usarse o se ejecutó otra cosa".to_string())
    }
}
