//! How `dbcraft-postgres` can use a tunnel. `connect_raw` replaces `connect`, and the TLS side
//! is built for the real name of the database, so its certificate is still checked against it.

use std::error::Error;
use std::sync::Arc;

use dbcraft_ssh::{SshStream, SshTunnel};
use tokio_postgres::tls::MakeTlsConnect;
use tokio_postgres::{CancelToken, Client, Config};
use tokio_postgres_rustls::MakeRustlsConnect;

type AnyError = Box<dyn Error + Send + Sync>;

/// Everything needed to open a second connection just like the first one.
#[derive(Clone)]
pub struct Route {
    pub tunnel: Arc<SshTunnel>,
    pub host: String,
    pub port: u16,
    pub tls: MakeRustlsConnect,
}

type Tls = <MakeRustlsConnect as MakeTlsConnect<SshStream>>::TlsConnect;

impl Route {
    async fn open(&self) -> Result<(SshStream, Tls), AnyError> {
        let stream = self.tunnel.open(&self.host, self.port).await?;
        let mut tls = self.tls.clone();
        let tls = MakeTlsConnect::<SshStream>::make_tls_connect(&mut tls, &self.host)?;
        Ok((stream, tls))
    }

    pub async fn connect(&self, config: &Config) -> Result<(Client, Canceller), AnyError> {
        let (stream, tls) = self.open().await?;
        let (client, connection) = config.connect_raw(stream, tls).await?;
        // The task keeps the tunnel alive until PostgreSQL has been told goodbye.
        let tunnel = Arc::clone(&self.tunnel);
        tokio::spawn(async move {
            let _ = connection.await;
            drop(tunnel);
        });
        let canceller = Canceller {
            token: client.cancel_token(),
            route: self.clone(),
        };
        Ok((client, canceller))
    }
}

/// PostgreSQL cancels through another connection: it takes the same tunnel and the same TLS.
pub struct Canceller {
    token: CancelToken,
    route: Route,
}

impl Canceller {
    pub async fn cancel(&self) -> Result<(), AnyError> {
        let (stream, tls) = self.route.open().await?;
        Ok(self.token.cancel_query_raw(stream, tls).await?)
    }
}
