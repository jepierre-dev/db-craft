use thiserror::Error;

/// Never quotes the file: it may hold the keys of other servers.
#[derive(Debug, Error)]
pub enum ClientConfigError {
    #[error("No se entiende el archivo de configuración: {0}. No se ha modificado.")]
    NotUnderstood(String),
    #[error("El archivo de configuración ha cambiado entretanto. No se ha modificado.")]
    ChangedMeanwhile,
    #[error(
        "Esta versión de Antigravity parece antigua y guarda sus servidores en otro archivo. \
         Actualízala, ábrela una vez y vuelve aquí."
    )]
    OldVersion,
    #[error("La ruta del servidor o de los datos de DB Craft no es válida.")]
    InvalidPath,
    #[error("No se pudo usar el archivo de configuración: {0}")]
    Io(#[from] std::io::Error),
}

impl ClientConfigError {
    pub(super) fn not_understood(reason: impl Into<String>) -> Self {
        Self::NotUnderstood(reason.into())
    }
}
