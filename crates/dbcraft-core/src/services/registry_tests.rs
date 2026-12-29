use std::sync::Mutex;

use async_trait::async_trait;

use super::*;
use crate::domain::{ConnectionMode, SshAuthMethod, SshConfig, SshError};
use crate::ports::{ByteStream, StreamConnector};

/// Fails every connection saying which way it was opened.
struct FakeDriver;

fn opened(how: &str) -> DbError {
    DbError::Connection(how.to_string())
}

#[async_trait]
impl DatabaseDriver for FakeDriver {
    fn kind(&self) -> EngineKind {
        EngineKind::Postgres
    }

    fn capabilities(&self) -> EngineCapabilities {
        EngineCapabilities {
            supports_schemas: false,
            supports_catalogs: false,
            supports_transactions: false,
            supports_server_cancel: false,
            supports_explain: false,
            supports_tls: false,
            identifier_quote: '"',
            connection_mode: ConnectionMode::Network { default_port: 1 },
        }
    }

    async fn test_connection(&self, _: &ConnectionConfig) -> Result<ServerInfo, DbError> {
        Err(opened("directa"))
    }

    async fn open_session(
        &self,
        _: &ConnectionConfig,
    ) -> Result<Box<dyn DatabaseSession>, DbError> {
        Err(opened("directa"))
    }

    async fn test_connection_through(
        &self,
        _: &ConnectionConfig,
        _: Arc<dyn StreamConnector>,
    ) -> Result<ServerInfo, DbError> {
        Err(opened("por el túnel"))
    }

    async fn open_session_through(
        &self,
        _: &ConnectionConfig,
        _: Arc<dyn StreamConnector>,
    ) -> Result<Box<dyn DatabaseSession>, DbError> {
        Err(opened("por el túnel"))
    }

    fn connects_to_foresee(&self, _: &[&str]) -> bool {
        true
    }

    async fn foresee(&self, _: &ConnectionConfig, _: &[&str]) -> Result<Foresight, DbError> {
        Err(opened("directa"))
    }

    async fn foresee_through(
        &self,
        _: &ConnectionConfig,
        _: Arc<dyn StreamConnector>,
        _: &[&str],
    ) -> Result<Foresight, DbError> {
        Err(opened("por el túnel"))
    }

    async fn open_writer(&self, _: &ConnectionConfig) -> Result<Box<dyn WriteSession>, DbError> {
        Err(opened("directa"))
    }

    async fn open_writer_through(
        &self,
        _: &ConnectionConfig,
        _: Arc<dyn StreamConnector>,
    ) -> Result<Box<dyn WriteSession>, DbError> {
        Err(opened("por el túnel"))
    }
}

#[derive(Default)]
struct FakeTunnels(Mutex<Vec<String>>);

struct FakeTunnel;

#[async_trait]
impl StreamConnector for FakeTunnel {
    async fn open(&self, _: &str, _: u16) -> Result<Box<dyn ByteStream>, SshError> {
        Err(SshError::ConnectionLost)
    }
}

impl FakeTunnels {
    fn record(&self, how: &str, secret: Option<&str>) -> Arc<dyn StreamConnector> {
        let event = format!("{how} {}", secret.unwrap_or("-"));
        self.0.lock().unwrap().push(event);
        Arc::new(FakeTunnel)
    }
}

#[async_trait]
impl TunnelProvider for FakeTunnels {
    async fn connect(
        &self,
        _: &SshConfig,
        secret: Option<&str>,
    ) -> Result<Arc<dyn StreamConnector>, SshError> {
        Ok(self.record("nuevo", secret))
    }

    async fn existing(&self, _: &SshConfig) -> Option<Arc<dyn StreamConnector>> {
        let events = self.0.lock().unwrap().clone();
        let is_open = events.iter().any(|e| e.starts_with("compartido"));
        is_open.then(|| self.record("ya abierto", None))
    }

    async fn shared(
        &self,
        _: &SshConfig,
        secret: Option<&str>,
    ) -> Result<Arc<dyn StreamConnector>, SshError> {
        Ok(self.record("compartido", secret))
    }
}

async fn outcomes(registry: &DriverRegistry, config: &ConnectionConfig) -> [String; 2] {
    [
        registry.test_connection(config).await.err().unwrap(),
        registry.open_session(config).await.err().unwrap(),
    ]
    .map(|e| e.to_string())
}

#[tokio::test]
async fn a_connection_with_a_tunnel_never_goes_direct() {
    let mut registry = DriverRegistry::new();
    registry.register(FakeDriver);
    let mut config = ConnectionConfig::postgres("pg", "db", 5432, "app", "ana", None);
    for text in outcomes(&registry, &config).await {
        assert!(text.contains("directa"), "{text}");
    }

    config.ssh = Some(SshConfig {
        host: "bastion".to_string(),
        port: 22,
        username: "ana".to_string(),
        auth: SshAuthMethod::Password,
    });
    config.ssh_secret = Some("clave".to_string());
    for text in outcomes(&registry, &config).await {
        assert!(text.contains("no admite túneles"), "{text}");
    }

    // Testing logs in again, so that it checks the secret and not a tunnel already open.
    let tunnels = Arc::new(FakeTunnels::default());
    registry.set_tunnels(tunnels.clone());
    let in_background = registry.open_session_in_background(&config).await;
    let lost = matches!(in_background, Err(DbError::Ssh(SshError::ConnectionLost)));
    assert!(lost && tunnels.0.lock().unwrap().is_empty());
    for text in outcomes(&registry, &config).await {
        assert!(text.contains("por el túnel"), "{text}");
    }
    let in_background = registry.open_session_in_background(&config).await;
    assert!(in_background
        .err()
        .unwrap()
        .to_string()
        .contains("por el túnel"));
    let events = tunnels.0.lock().unwrap().clone();
    assert_eq!(events, ["nuevo clave", "compartido clave", "ya abierto -"]);
}

async fn writer_error(registry: &DriverRegistry, config: &ConnectionConfig) -> DbError {
    registry.open_writer(config).await.err().unwrap()
}

#[tokio::test]
async fn an_approved_change_goes_the_same_way_as_the_connection() {
    let mut registry = DriverRegistry::new();
    registry.register(FakeDriver);
    let mut config = ConnectionConfig::postgres("pg", "db", 5432, "app", "ana", None);
    config.color_tag = Some("dev".to_string());
    let text = writer_error(&registry, &config).await.to_string();
    assert!(text.contains("directa"), "{text}");

    config.ssh = Some(SshConfig {
        host: "bastion".to_string(),
        port: 22,
        username: "ana".to_string(),
        auth: SshAuthMethod::Password,
    });
    let text = writer_error(&registry, &config).await.to_string();
    assert!(text.contains("no admite túneles"), "{text}");
    let tunnels = Arc::new(FakeTunnels::default());
    registry.set_tunnels(tunnels.clone());
    let text = writer_error(&registry, &config).await.to_string();
    assert!(text.contains("por el túnel"), "{text}");

    // Where agents may not write, not even the tunnel is opened.
    tunnels.0.lock().unwrap().clear();
    for tag in [Some("prod".to_string()), None] {
        config.color_tag = tag;
        let error = writer_error(&registry, &config).await;
        assert!(matches!(error, DbError::Blocked(_)), "{error}");
    }
    config.color_tag = Some("dev".to_string());
    config.read_only = true;
    let error = writer_error(&registry, &config).await;
    assert!(matches!(error, DbError::Blocked(_)), "{error}");
    assert!(tunnels.0.lock().unwrap().is_empty());
}

/// Before the approval, only a tunnel that is already open is used.
#[tokio::test]
async fn looking_opens_no_tunnel() {
    let mut registry = DriverRegistry::new();
    registry.register(FakeDriver);
    let mut config = ConnectionConfig::postgres("pg", "db", 5432, "app", "ana", None);
    config.color_tag = Some("dev".to_string());
    config.ssh = Some(SshConfig {
        host: "bastion".to_string(),
        port: 22,
        username: "ana".to_string(),
        auth: SshAuthMethod::Password,
    });
    config.ssh_secret = Some("clave".to_string());
    let tunnels = Arc::new(FakeTunnels::default());
    registry.set_tunnels(tunnels.clone());
    let sql = ["DELETE FROM a"];
    let looked = registry.foresee(&config, &sql).await;
    let lost = matches!(looked, Err(DbError::Ssh(SshError::ConnectionLost)));
    assert!(lost && tunnels.0.lock().unwrap().is_empty());

    tunnels
        .shared(config.ssh.as_ref().unwrap(), None)
        .await
        .unwrap();
    let text = registry
        .foresee(&config, &sql)
        .await
        .err()
        .unwrap()
        .to_string();
    assert!(text.contains("por el túnel"), "{text}");
    let events = tunnels.0.lock().unwrap().clone();
    assert_eq!(events, ["compartido -", "ya abierto -"]);
}
