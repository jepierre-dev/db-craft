//! Runs the live tests of `dbcraft-postgres`, untouched, through an SSH tunnel and with the same
//! pieces the app uses. They need `DBCRAFT_TEST_PG_URL`. The SSH server is one of the test, or a
//! real OpenSSH if `DBCRAFT_TEST_SSH_DIR` is set (see `tests/openssh/server.sh`).

extern crate self as dbcraft_postgres;

#[path = "../../../dbcraft-postgres/tests/live.rs"]
mod live;
#[path = "../openssh/real_server.rs"]
#[allow(dead_code)]
mod real_server;
#[path = "../tunnel/support/mod.rs"]
#[allow(dead_code)]
mod support;

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use dbcraft_core::{
    ConnectionConfig, DatabaseDriver, DatabaseSession, DbError, DriverRegistry, EngineCapabilities,
    EngineKind, ServerInfo, SshAuthMethod, SshConfig,
};
use dbcraft_ssh::{HostTrust, SshTunnels, TunnelOptions};

use real_server::RealServer;
use support::server::{Setup, TestServer};

/// Only the SSH server knows this name, so there is no other way to get to the database.
const NAME: &str = "pg.interna.test";

/// Takes the place of the driver in the live tests.
#[derive(Default)]
pub struct PostgresDriver;

impl PostgresDriver {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl DatabaseDriver for PostgresDriver {
    fn kind(&self) -> EngineKind {
        EngineKind::Postgres
    }

    fn capabilities(&self) -> EngineCapabilities {
        postgres_driver::PostgresDriver::new().capabilities()
    }

    async fn test_connection(&self, config: &ConnectionConfig) -> Result<ServerInfo, DbError> {
        let (registry, config) = through_a_tunnel(config).await;
        registry.test_connection(&config).await
    }

    async fn open_session(
        &self,
        config: &ConnectionConfig,
    ) -> Result<Box<dyn DatabaseSession>, DbError> {
        let (registry, config) = through_a_tunnel(config).await;
        registry.open_session(&config).await
    }
}

async fn through_a_tunnel(config: &ConnectionConfig) -> (DriverRegistry, ConnectionConfig) {
    let mut config = config.clone();
    let Some(url) = config.url.take() else {
        // The test of a server that is down: from the other end, nobody answers either.
        config.url = Some(format!(
            "postgres://u@127.0.0.1:{}/db",
            config.port.unwrap()
        ));
        return with_tunnel(config, String::new()).await;
    };
    let address = url.split('@').nth(1).unwrap().split('/').next().unwrap();
    let port = address.rsplit(':').next().unwrap();
    let address = address.to_string();
    config.url = Some(url.replacen(&address, &format!("{NAME}:{port}"), 1));
    with_tunnel(config, address).await
}

async fn with_tunnel(
    mut config: ConnectionConfig,
    database: String,
) -> (DriverRegistry, ConnectionConfig) {
    let (ssh, secret, trust) = match RealServer::from_env() {
        Some(server) => (
            server.config("ana", server.key("id_ed25519")),
            None,
            server.trust(),
        ),
        None => test_server(database).await,
    };
    config.ssh = Some(ssh);
    config.ssh_secret = secret;

    let mut registry = DriverRegistry::new();
    registry.register(postgres_driver::PostgresDriver::new());
    registry.set_tunnels(Arc::new(SshTunnels::new(trust, TunnelOptions::default())));
    (registry, config)
}

async fn test_server(database: String) -> (SshConfig, Option<String>, HostTrust) {
    let server = TestServer::start(Setup {
        names: HashMap::from([(NAME.to_string(), database)]),
        ..Setup::default()
    })
    .await;
    let config = support::config(&server, SshAuthMethod::Password);
    let trust = server.trust();
    // The sessions outlive this function. Its tasks end with the runtime of the test.
    std::mem::forget(server);
    (config, Some(support::PASSWORD.to_string()), trust)
}
