use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use dbcraft_core::{SshConfig, SshError};
use russh::client::{self, Handle};
use russh::keys::PublicKeyOrCertificate;
use russh::{ChannelOpenFailure, Disconnect};
use tokio::net::TcpStream;

use crate::auth::{self, Credential};
use crate::host_key::{HostTrust, KnownKeys};
use crate::kill_switch::KillSwitch;
use crate::stream::SshStream;
use crate::write_buffer::WriteBuffer;

/// How long to wait for the server to acknowledge a clean close before cutting.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone)]
pub struct TunnelOptions {
    /// Limit of each step: reaching the server, negotiating, logging in and opening a stream.
    pub timeout: Duration,
    /// Silence after which the server is asked whether it is still there. After three
    /// unanswered questions the connection is considered lost.
    pub keepalive: Duration,
    /// Pipe (Windows) or socket (Unix) of the SSH agent. `None` uses the system's.
    pub agent_socket: Option<PathBuf>,
}

impl Default for TunnelOptions {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(10),
            keepalive: Duration::from_secs(15),
            agent_socket: None,
        }
    }
}

/// Authenticated SSH connection that can carry any number of streams. Dropping it cuts all of
/// them immediately; `close` says goodbye first.
pub struct SshTunnel {
    session: Arc<Handle<Client>>,
    switch: KillSwitch,
    timeout: Duration,
}

impl SshTunnel {
    /// `secret` is the password or the key passphrase, depending on the method.
    pub async fn connect(
        config: &SshConfig,
        secret: Option<&str>,
        trust: &HostTrust,
        options: &TunnelOptions,
    ) -> Result<Self, SshError> {
        config.validate()?;
        let (host, port) = (config.host.trim(), config.port);
        // First what needs no network, so that a wrong passphrase never reaches the server.
        let credential = Credential::prepare(&config.auth, secret).await?;
        let known = trust.load(host, port).await?;

        let network = |reason| SshError::Network {
            host: host.to_string(),
            port,
            reason,
        };
        let silence = || network(no_answer(options.timeout));

        let socket = within(options.timeout, silence, async {
            reach(host, port).await.map_err(network)
        })
        .await?;
        let (switch, socket) = KillSwitch::wrap(WriteBuffer::new(socket));

        let mut session_config = client::Config::default();
        session_config.preferred.key = known.preferred_algorithms().into();
        session_config.keepalive_interval = Some(options.keepalive);
        let handler = Client {
            host: host.to_string(),
            port,
            known,
        };
        let mut session = within(options.timeout, silence, async {
            client::connect_stream(Arc::new(session_config), socket, handler)
                .await
                .map_err(|e| match e {
                    SessionError::Rejected(e) => e,
                    SessionError::Protocol(e) => negotiation_error(e, network),
                })
        })
        .await?;

        let login_timeout = credential.timeout(options.timeout);
        let slow_login = || SshError::Authentication {
            username: config.username.clone(),
            reason: no_answer(login_timeout),
        };
        let login = auth::authenticate(
            &mut session,
            config.username.trim(),
            credential,
            options.agent_socket.as_deref(),
        );
        within(login_timeout, slow_login, login).await?;

        Ok(Self {
            session: Arc::new(session),
            switch,
            timeout: options.timeout,
        })
    }

    /// Connects to `host`, which the SSH server resolves: `localhost` is the server itself.
    pub async fn open(&self, host: &str, port: u16) -> Result<SshStream, SshError> {
        let unreachable = |reason| SshError::Destination {
            host: host.to_string(),
            port,
            reason,
        };
        let silence = || unreachable(no_answer(self.timeout));
        let channel = within(self.timeout, silence, async {
            self.session
                .channel_open_direct_tcpip(host, port.into(), "127.0.0.1", 0)
                .await
                .map_err(|e| match e {
                    russh::Error::ChannelOpenFailure(failure) => unreachable(refusal(&failure)),
                    _ => SshError::ConnectionLost,
                })
        })
        .await?;
        let session = Arc::clone(&self.session);
        Ok(SshStream::new(channel.into_stream(), session))
    }

    pub fn is_closed(&self) -> bool {
        self.session.is_closed()
    }

    /// Ends the session telling the server. Streams still open stop working.
    pub async fn close(&self) {
        let goodbye = async {
            let _ = self
                .session
                .disconnect(Disconnect::ByApplication, "", "")
                .await;
            self.switch.ended().await;
        };
        if tokio::time::timeout(CLOSE_TIMEOUT, goodbye).await.is_err() {
            self.switch.trigger();
        }
    }
}

async fn within<T>(
    limit: Duration,
    on_timeout: impl FnOnce() -> SshError,
    step: impl Future<Output = Result<T, SshError>>,
) -> Result<T, SshError> {
    tokio::time::timeout(limit, step)
        .await
        .unwrap_or_else(|_| Err(on_timeout()))
}

fn no_answer(limit: Duration) -> String {
    format!("no respondió en {} s", limit.as_secs_f32())
}

async fn reach(host: &str, port: u16) -> Result<TcpStream, String> {
    let addresses: Vec<_> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|e| format!("no se encontró ese nombre ({e})"))?
        .collect();
    let socket = TcpStream::connect(&addresses[..]).await.map_err(|e| {
        if e.kind() == std::io::ErrorKind::ConnectionRefused {
            format!("rechazó la conexión. Comprueba el puerto ({e})")
        } else {
            e.to_string()
        }
    })?;
    // Queries are small packets waiting for an answer: grouping them only adds delay.
    let _ = socket.set_nodelay(true);
    Ok(socket)
}

fn negotiation_error(error: russh::Error, network: impl Fn(String) -> SshError) -> SshError {
    match error {
        russh::Error::WrongServerSig => {
            SshError::TrustUnavailable("no demostró tener la clave que presenta".into())
        }
        russh::Error::Version => network("lo que responde en ese puerto no es SSH".into()),
        russh::Error::NoCommonAlgo { kind, .. } => network(format!(
            "solo ofrece algoritmos antiguos o desconocidos ({kind:?})"
        )),
        russh::Error::Disconnect | russh::Error::HUP | russh::Error::IO(_) => {
            network("cerró la conexión durante la negociación".into())
        }
        other => network(format!("falló la negociación ({other})")),
    }
}

fn refusal(failure: &ChannelOpenFailure) -> String {
    match failure {
        ChannelOpenFailure::AdministrativelyProhibited => {
            "su configuración no permite el reenvío a ese destino".into()
        }
        ChannelOpenFailure::ConnectFailed => {
            "no hay respuesta en esa dirección. Comprueba el nombre y el puerto, vistos desde el \
             servidor SSH"
                .into()
        }
        ChannelOpenFailure::ResourceShortage => "no admite más conexiones".into(),
        other => format!("rechazó la petición (código {})", other.code()),
    }
}

/// Reacts to what the server sends. Everything but its key is ignored or refused by default.
pub(crate) struct Client {
    host: String,
    port: u16,
    known: KnownKeys,
}

impl client::Handler for Client {
    type Error = SessionError;

    async fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> Result<bool, SessionError> {
        self.known
            .check(&self.host, self.port, &key.public_key())
            .map_err(SessionError::Rejected)?;
        Ok(true)
    }
}

/// `russh` needs its own errors to fit in the one of the handler.
#[derive(Debug)]
pub(crate) enum SessionError {
    Rejected(SshError),
    Protocol(russh::Error),
}

impl From<russh::Error> for SessionError {
    fn from(error: russh::Error) -> Self {
        Self::Protocol(error)
    }
}
