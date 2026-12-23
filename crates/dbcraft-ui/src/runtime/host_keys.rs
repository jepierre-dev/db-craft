use dbcraft_core::{HostFingerprint, HostKeyStore};
use dbcraft_storage::SshHostKeys;

use crate::runtime::worker::Emitter;
use crate::runtime::AppEvent;
use crate::state::Level;

/// Changes to the SSH servers the user trusts. They write to disk.
pub enum HostKeyCommand {
    Trust {
        keys: SshHostKeys,
        host: String,
        port: u16,
        fingerprint: HostFingerprint,
    },
    Forget {
        keys: SshHostKeys,
        host: String,
        port: u16,
    },
}

pub(super) async fn run(command: HostKeyCommand, out: &Emitter) {
    match command {
        HostKeyCommand::Trust {
            keys,
            host,
            port,
            fingerprint,
        } => {
            let trust = move || keys.trust(&host, port, &fingerprint);
            let saved = tokio::task::spawn_blocking(trust).await;
            let result = saved.unwrap_or_else(|err| Err(format!("error interno: {err}")));
            out.emit(AppEvent::HostTrusted { result });
        }
        HostKeyCommand::Forget { keys, host, port } => {
            let server = format!("{host}:{port}");
            let forgotten = tokio::task::spawn_blocking(move || keys.forget(&host, port)).await;
            let (level, text) = match forgotten {
                Ok(Ok(true)) => (
                    Level::Success,
                    format!("Huella de {server} olvidada. Se preguntará de nuevo al conectar."),
                ),
                Ok(Ok(false)) => (
                    Level::Info,
                    format!(
                        "DB Craft no tenía guardada la huella de {server}. Si está en el archivo \
                         known_hosts de SSH, bórrala ahí."
                    ),
                ),
                Ok(Err(err)) => (
                    Level::Error,
                    format!("No se pudo olvidar la huella de {server}: {err}"),
                ),
                Err(err) => (Level::Error, format!("Error interno con la huella: {err}")),
            };
            out.notice(level, text);
        }
    }
}
