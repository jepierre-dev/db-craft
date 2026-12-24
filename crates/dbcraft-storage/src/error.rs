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

    #[error(
        "otra ventana de DB Craft guardó esta conexión a la vez. Revisa sus datos y su \
         contraseña, y guárdala de nuevo"
    )]
    ConnectionChanged,

    #[error("Datos corruptos en almacenamiento local: {0}")]
    CorruptData(String),
}
