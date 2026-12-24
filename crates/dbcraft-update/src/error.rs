use std::io;
use std::path::PathBuf;
use std::time::Duration;

use thiserror::Error;

/// Unless it is `NotRestored` or `BadCopy`, the installed version is as it was. The texts are for the user.
#[derive(Debug, Error)]
pub enum UpdateError {
    #[error("No se pudo conectar con GitHub: {0}")]
    Network(String),
    /// The second part is how long it asks to wait, if it says so.
    #[error("GitHub ha respondido con el error {0}. Vuelve a intentarlo más tarde.")]
    Server(u16, Option<Duration>),
    #[error("La respuesta de GitHub no se entiende: {0}.")]
    Protocol(&'static str),
    #[error("La descarga se cortó antes de terminar.")]
    Truncated,
    #[error("La descarga es más grande de lo que debería.")]
    TooLarge,
    #[error("La descarga lleva a otro sitio («{0}»), y no se ha seguido.")]
    OtherHost(String),
    #[error("Esta versión no está firmada.")]
    NotSigned,
    #[error("La firma de esta versión no es válida.")]
    BadSignature,
    #[error("La firma es de otra versión.")]
    OtherVersion,
    #[error("La lista firmada no incluye el paquete de este sistema.")]
    NotListed,
    #[error("El paquete descargado no es el que se firmó.")]
    BadSum,
    #[error("El contenido del paquete no es el esperado: {0}.")]
    BadPackage(&'static str),
    #[error(
        "La versión nueva no funciona en este equipo. Puede necesitar un sistema más reciente, o \
         haberla bloqueado el antivirus."
    )]
    DoesNotRun,
    #[error("No hay permiso para escribir en la carpeta de DB Craft.")]
    NoPermission,
    #[error("No queda espacio en el disco.")]
    NoSpace,
    #[error("Otra ventana de DB Craft se está actualizando.")]
    Busy,
    #[error("No se pudo escribir en la carpeta de DB Craft: {0}")]
    Disk(io::Error),
    #[error(
        "Falló a medias y no se pudo devolver todo a su sitio. Cierra DB Craft y copia los \
         programas de «{}» a su carpeta.",
        .0.display()
    )]
    NotRestored(PathBuf),
    /// The two programs may be of different versions.
    #[error(
        "Una actualización quedó a medias, y la copia de la versión anterior que hay en «{}» está \
         dañada. Descarga DB Craft e instálalo a mano.",
        .0.display()
    )]
    BadCopy(PathBuf),
    #[error("Actualización cancelada.")]
    Cancelled,
    #[error("Desde aquí no se puede instalar.")]
    NotInstallable,
}

/// Errors of the disk. Those of the network never go through here.
impl From<io::Error> for UpdateError {
    fn from(err: io::Error) -> Self {
        match err.kind() {
            io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => {
                Self::NoPermission
            }
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Self::NoSpace,
            _ => Self::Disk(err),
        }
    }
}
