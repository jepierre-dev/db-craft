use dbcraft_core::WriteRefusal;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("Error de base de datos local: {0}")]
    Database(#[from] rusqlite::Error),

    #[error("Error de sistema de archivos: {0}")]
    Io(#[from] std::io::Error),

    #[error("Error en el almacén de credenciales del SO: {0}")]
    Secret(String),

    #[error("No se pudo determinar el directorio de datos de la aplicación")]
    DataDirUnavailable,

    #[error(
        "otra ventana de DB Craft ha cambiado las consolas guardadas. No se ha borrado nada: \
         vuelve a intentarlo"
    )]
    ConsolesChanged,

    /// Nothing was touched.
    #[error("otra ventana de DB Craft ha cambiado esta conexión")]
    ConnectionChanged,

    /// Nothing was touched.
    #[error(
        "se está guardando en otra ventana de DB Craft, que puede estar esperando tu permiso para \
         usar el llavero. Vuelve a intentarlo cuando termine"
    )]
    ConnectionBusy,

    /// The destination and the secrets may be of different versions.
    #[error(
        "la última vez no terminó de guardarse, y no se sabe de qué servidor son sus contraseñas. \
         Ábrela, escríbelas de nuevo y guárdala"
    )]
    ConnectionUnsettled,

    #[error(
        "{0}. Alguna contraseña ya ha cambiado en el llavero, así que la conexión no se podrá \
         usar hasta que escribas de nuevo sus contraseñas y la guardes"
    )]
    SavedHalfway(Box<StorageError>),

    #[error(
        "{0}. La conexión sigue aquí, pero ya se ha borrado del llavero alguna de sus contraseñas: \
         vuelve a eliminarla, o escríbelas de nuevo si quieres conservarla"
    )]
    DeletedHalfway(Box<StorageError>),

    /// Whoever saves several times in a row, each one over the one before.
    #[error("no se pudo guardar el cambio anterior de esta conexión")]
    EarlierSaveFailed,

    /// The permission stays as it was.
    #[error("Los agentes no pueden escribir aquí: {0}")]
    WritesRefused(WriteRefusal),

    #[error("no se pudo cifrar lo que propone el agente")]
    SealFailed,

    #[error("Datos corruptos en almacenamiento local: {0}")]
    CorruptData(String),
}

impl StorageError {
    /// Another program has the local database locked. Nothing was read nor written, and it can be
    /// tried again.
    pub fn is_busy(&self) -> bool {
        use rusqlite::ErrorCode::{DatabaseBusy, DatabaseLocked};
        let code = match self {
            Self::Database(err) => err.sqlite_error_code(),
            _ => None,
        };
        matches!(code, Some(DatabaseBusy | DatabaseLocked))
    }
}
