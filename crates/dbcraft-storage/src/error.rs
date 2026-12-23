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

    #[error("Datos corruptos en almacenamiento local: {0}")]
    CorruptData(String),
}
