use std::future::Future;
use std::net::IpAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use dbcraft_core::{DbError, StreamConnector};
use tokio_postgres::config::{Host, TargetSessionAttrs};
use tokio_postgres::tls::MakeTlsConnect;
use tokio_postgres::{CancelToken, Client, Config};
use tokio_postgres_rustls::MakeRustlsConnect;

use crate::driver::{map_connect_err, CONNECT_TIMEOUT};
use crate::tunnel_stream::TunnelStream;

/// Must be polled for the client to work; it differs in type depending on the route.
type Connection = Pin<Box<dyn Future<Output = Result<(), tokio_postgres::Error>> + Send>>;

/// The way to a server, kept to open more connections to it exactly like the first one.
#[derive(Clone)]
pub(crate) enum Route {
    Direct { tls: MakeRustlsConnect },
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
        let (client, connection) = config.connect(tls.clone()).await.map_err(map_connect_err)?;
        Ok((client, Box::pin(connection), Self::Direct { tls }))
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

    pub async fn cancel(&self, token: &CancelToken) -> Result<(), DbError> {
        let failed = |reason: String| {
            DbError::Connection(format!("No se pudo cancelar la consulta: {reason}"))
        };
        match self {
            Self::Direct { tls } => token
                .cancel_query(tls.clone())
                .await
                .map_err(|e| failed(e.to_string())),
            Self::Tunnel(route) => {
                let (stream, tls) = route.open().await.map_err(|e| failed(e.to_string()))?;
                let cancelling = token.cancel_query_raw(stream, tls);
                match tokio::time::timeout(route.timeout, cancelling).await {
                    Ok(result) => result.map_err(|e| failed(e.to_string())),
                    Err(_) => Err(failed(no_answer(route.timeout))),
                }
            }
        }
    }
}

type TlsConnect = <MakeRustlsConnect as MakeTlsConnect<TunnelStream>>::TlsConnect;

impl TunnelRoute {
    async fn open(&self) -> Result<(TunnelStream, TlsConnect), DbError> {
        let target = &self.target;
        let mut tls = self.tls.clone();
        let tls = MakeTlsConnect::<TunnelStream>::make_tls_connect(&mut tls, &target.tls_name)
            .map_err(|e| DbError::InvalidConfig(format!("nombre de servidor no válido: {e}")))?;
        let stream = self.tunnel.open(&target.address, target.port).await?;
        Ok((TunnelStream(stream), tls))
    }

    async fn connect(&self, config: &Config) -> Result<(Client, Connection), DbError> {
        let (stream, tls) = self.open().await?;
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
