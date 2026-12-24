use std::future::Future;
use std::net::IpAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use dbcraft_core::{DbError, StreamConnector};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_postgres::config::{Host, TargetSessionAttrs};
use tokio_postgres::tls::{MakeTlsConnect, TlsConnect};
use tokio_postgres::{CancelToken, Client, Config};
use tokio_postgres_rustls::MakeRustlsConnect;

use crate::cancelling::UntilClosed;
use crate::direct::{self, Place};
use crate::driver::{map_connect_err, CONNECT_TIMEOUT};
use crate::tunnel_stream::TunnelStream;

/// Must be polled for the client to work; it differs in type depending on the route.
pub(crate) type Connection =
    Pin<Box<dyn Future<Output = Result<(), tokio_postgres::Error>> + Send>>;

pub(crate) type Connected = (Client, Connection);

/// The way to a server, kept to open more connections to it exactly like the first one.
#[derive(Clone)]
pub(crate) enum Route {
    Direct {
        /// `None` if only `tokio-postgres` knows. Then there is no way to tell when a request to
        /// cancel has arrived.
        place: Option<Place>,
        tls: MakeRustlsConnect,
        timeout: Duration,
    },
    Tunnel(TunnelRoute),
}

#[derive(Clone)]
pub(crate) struct TunnelRoute {
    tunnel: Arc<dyn StreamConnector>,
    tls: MakeRustlsConnect,
    target: Target,
    timeout: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Target {
    /// Where the other end of the tunnel connects.
    address: String,
    port: u16,
    /// Name the certificate must have. Never the address when both are known.
    tls_name: String,
}

impl Route {
    pub async fn direct(
        config: &Config,
        tls: MakeRustlsConnect,
    ) -> Result<(Client, Connection, Self), DbError> {
        let ((client, connection), place) = direct::connect(config, &tls).await?;
        let timeout = config.get_connect_timeout().copied();
        let route = Self::Direct {
            place,
            tls,
            timeout: timeout.unwrap_or(CONNECT_TIMEOUT),
        };
        Ok((client, connection, route))
    }

    /// Tries the servers in order, like a direct connection does.
    pub async fn through(
        config: &Config,
        tunnel: Arc<dyn StreamConnector>,
        tls: MakeRustlsConnect,
    ) -> Result<(Client, Connection, Self), DbError> {
        let timeout = config.get_connect_timeout().copied();
        let mut last_error = None;
        for target in targets(config)? {
            let route = TunnelRoute {
                tunnel: Arc::clone(&tunnel),
                tls: tls.clone(),
                target,
                timeout: timeout.unwrap_or(CONNECT_TIMEOUT),
            };
            match route.connect(config).await {
                Ok((client, connection)) => return Ok((client, connection, Self::Tunnel(route))),
                Err(e) => last_error = Some(e),
            }
        }
        Err(last_error.unwrap_or_else(|| {
            DbError::InvalidConfig("El host de PostgreSQL es obligatorio".to_string())
        }))
    }

    /// If not, asking without any error is no proof that the request has arrived.
    pub fn tells_when_it_arrives(&self) -> bool {
        !matches!(self, Self::Direct { place: None, .. })
    }

    /// How long a request to cancel may take.
    pub fn timeout(&self) -> Duration {
        match self {
            Self::Direct { timeout, .. } => *timeout,
            Self::Tunnel(route) => route.timeout,
        }
    }

    /// Returns once the server has passed the request on to the session, which it tells by
    /// closing the connection. `may_arrive` is left on if it was handed over and there was no
    /// such answer: giving up does not bring back what is already on its way.
    ///
    /// In two cases it is left on although it may do no harm, because nobody can tell:
    /// - Only `tokio-postgres` knows the place, so its request is not seen going by. It counts
    ///   from the start, even if there was no connection.
    /// - The request did its work, but whatever is in between never closes, or fails instead.
    pub async fn cancel(
        &self,
        token: &CancelToken,
        may_arrive: &Arc<AtomicBool>,
    ) -> Result<(), DbError> {
        let (timeout, result) = match self {
            Self::Direct {
                place,
                tls,
                timeout,
            } => {
                let cancelling = async {
                    let Some(place) = place else {
                        may_arrive.store(true, Ordering::SeqCst);
                        let result = token.cancel_query(tls.clone()).await;
                        return result.map_err(|e| e.to_string());
                    };
                    let stream = place.open().await.map_err(|e| e.to_string())?;
                    cancel_through(token, stream, tls, &place.tls_name, may_arrive).await
                };
                (timeout, tokio::time::timeout(*timeout, cancelling).await)
            }
            Self::Tunnel(route) => {
                let cancelling = async {
                    let stream = route.open().await.map_err(|e| e.to_string())?;
                    let name = &route.target.tls_name;
                    cancel_through(token, stream, &route.tls, name, may_arrive).await
                };
                let limit = &route.timeout;
                (limit, tokio::time::timeout(*limit, cancelling).await)
            }
        };
        let result = result.unwrap_or_else(|_| Err(no_answer(*timeout)));
        if result.is_ok() {
            may_arrive.store(false, Ordering::SeqCst);
        }
        result.map_err(|reason| {
            DbError::Connection(format!("No se pudo cancelar la consulta: {reason}"))
        })
    }
}

async fn cancel_through<S>(
    token: &CancelToken,
    stream: S,
    tls: &MakeRustlsConnect,
    tls_name: &str,
    may_arrive: &Arc<AtomicBool>,
) -> Result<(), String>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let mut tls = tls.clone();
    let tls = MakeTlsConnect::<UntilClosed<S>>::make_tls_connect(&mut tls, tls_name);
    let tls = tls.map_err(|e| format!("nombre de servidor no válido: {e}"))?;
    let tls = ThenHandsOver {
        tls,
        may_arrive: Arc::clone(may_arrive),
    };
    let stream = UntilClosed {
        stream,
        may_arrive: Arc::clone(may_arrive),
    };
    let cancelling = token.cancel_query_raw(stream, tls);
    cancelling.await.map_err(|e| e.to_string())
}

/// Right after agreeing on the encryption, the request to cancel is written.
struct ThenHandsOver<T> {
    tls: T,
    may_arrive: Arc<AtomicBool>,
}

impl<S, T> TlsConnect<S> for ThenHandsOver<T>
where
    T: TlsConnect<S>,
    T::Future: Send + 'static,
{
    type Stream = T::Stream;
    type Error = T::Error;
    type Future = Pin<Box<dyn Future<Output = Result<T::Stream, T::Error>> + Send>>;

    fn connect(self, stream: S) -> Self::Future {
        let (connecting, may_arrive) = (self.tls.connect(stream), self.may_arrive);
        Box::pin(async move {
            let stream = connecting.await?;
            may_arrive.store(true, Ordering::SeqCst);
            Ok(stream)
        })
    }
}

impl TunnelRoute {
    async fn open(&self) -> Result<TunnelStream, DbError> {
        let target = &self.target;
        let stream = self.tunnel.open(&target.address, target.port).await?;
        Ok(TunnelStream(stream))
    }

    async fn connect(&self, config: &Config) -> Result<Connected, DbError> {
        let mut tls = self.tls.clone();
        let name = &self.target.tls_name;
        let tls = MakeTlsConnect::<TunnelStream>::make_tls_connect(&mut tls, name)
            .map_err(|e| DbError::InvalidConfig(format!("nombre de servidor no válido: {e}")))?;
        let stream = self.open().await?;
        // `connect_raw` ignores the limit in the configuration.
        let (client, connection) =
            tokio::time::timeout(self.timeout, config.connect_raw(stream, tls))
                .await
                .map_err(|_| DbError::Connection(no_answer(self.timeout)))?
                .map_err(map_connect_err)?;
        // Outlives the client until the server has been told goodbye.
        let tunnel = Arc::clone(&self.tunnel);
        let connection = async move {
            let result = connection.await;
            drop(tunnel);
            result
        };
        Ok((client, Box::pin(connection)))
    }
}

fn no_answer(limit: Duration) -> String {
    format!("el servidor no respondió en {} s", limit.as_secs_f32())
}

/// Servers named in the configuration, with the same rules `tokio-postgres` applies to a direct
/// connection: `hostaddr` says where to connect and `host` who should be there.
fn targets(config: &Config) -> Result<Vec<Target>, DbError> {
    if config.get_target_session_attrs() != TargetSessionAttrs::Any {
        return Err(DbError::InvalidConfig(
            "target_session_attrs no se admite a través de un túnel SSH".to_string(),
        ));
    }
    let (hosts, addresses) = (config.get_hosts(), config.get_hostaddrs());
    if !hosts.is_empty() && !addresses.is_empty() && hosts.len() != addresses.len() {
        return Err(DbError::InvalidConfig(
            "host y hostaddr deben tener el mismo número de servidores".to_string(),
        ));
    }
    let count = hosts.len().max(addresses.len());
    let ports = config.get_ports();
    if ports.len() > 1 && ports.len() != count {
        return Err(DbError::InvalidConfig(
            "hay un número distinto de puertos y de servidores".to_string(),
        ));
    }
    (0..count)
        .map(|i| {
            let address = addresses.get(i).map(IpAddr::to_string);
            let name = match hosts.get(i) {
                Some(Host::Tcp(name)) => Some(name.clone()),
                #[cfg(unix)]
                Some(Host::Unix(_)) => {
                    return Err(DbError::InvalidConfig(
                        "un socket local no se puede usar a través de un túnel SSH".to_string(),
                    ))
                }
                None => None,
            };
            let tls_name = name.or_else(|| address.clone()).unwrap_or_default();
            Ok(Target {
                address: address.unwrap_or_else(|| tls_name.clone()),
                port: ports.get(i).or(ports.first()).copied().unwrap_or(5432),
                tls_name,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests;
