use dbcraft_core::SshError;

/// What an agent is told when the tunnel fails. The original text may have the address of the
/// server, the user name or the path of the key, so nothing of it is used.
pub(crate) fn explain(error: &SshError) -> &'static str {
    match error {
        SshError::UnknownHost { .. } => {
            "El usuario todavía no confía en el servidor SSH de esta conexión. Pídele que la abra \
             en DB Craft y compruebe allí su huella."
        }
        SshError::HostKeyChanged { .. } => {
            "La clave del servidor SSH no es la que el usuario aceptó y se ha rechazado la \
             conexión: alguien podría estar suplantándolo. Pídele que la abra en DB Craft para \
             revisarlo."
        }
        SshError::HostKeyRevoked { .. } => {
            "La clave del servidor SSH está revocada y se ha rechazado la conexión. Pide al \
             usuario que la abra en DB Craft para revisarlo."
        }
        SshError::PassphraseRequired => {
            "La clave privada SSH está protegida y su frase no está guardada. Pide al usuario que \
             abra la conexión en DB Craft y la guarde en el llavero."
        }
        SshError::WrongPassphrase => {
            "La frase guardada de la clave privada SSH no es correcta. Pide al usuario que abra la \
             conexión en DB Craft y la corrija."
        }
        SshError::PrivateKey(_) => {
            "No se pudo usar la clave privada SSH de esta conexión. Pide al usuario que la abra en \
             DB Craft para ver el motivo."
        }
        SshError::Agent(_) => {
            "No se pudo usar el agente SSH del equipo. Pide al usuario que compruebe si está en \
             marcha."
        }
        SshError::Authentication { .. } => {
            "El servidor SSH no aceptó las credenciales guardadas. Pide al usuario que abra la \
             conexión en DB Craft y las revise."
        }
        SshError::TrustUnavailable(_) => {
            "No se pudo comprobar la identidad del servidor SSH y no se ha conectado. Pide al \
             usuario que abra la conexión en DB Craft para ver el motivo."
        }
        SshError::InvalidConfig(_) => {
            "La configuración SSH de esta conexión no es válida. Pide al usuario que la revise en \
             DB Craft."
        }
        SshError::Network { .. } => "No se pudo llegar al servidor SSH de esta conexión.",
        SshError::Destination { .. } => "El servidor SSH no pudo llegar a la base de datos.",
        SshError::ConnectionLost => "Se perdió la conexión con el servidor SSH.",
    }
}
