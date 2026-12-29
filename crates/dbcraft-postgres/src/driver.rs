use std::error::Error as _;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use dbcraft_core::services::MigrationGuard;
use dbcraft_core::{
    split_url_param, ConnectionConfig, ConnectionMode, DatabaseDriver, DatabaseSession, DbError,
    EngineCapabilities, EngineKind, Foresight, ServerInfo, StreamConnector, WriteSession,
};
use tokio::task::JoinHandle;
use tokio_postgres::error::SqlState;
use tokio_postgres::{Client, Config};

use crate::approved_write::open_writer;
use crate::foresight::{foresee, has_to_ask};
use crate::preamble::STANDARD_STRINGS;
use crate::route::Route;
use crate::session::PostgresSession;
use crate::tls;

/// Without a limit, a host that drops packets keeps the UI in "connecting" for minutes.
pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// PostgreSQL driver powered by `tokio-postgres` with dedicated sessions, OID typing,
/// bounded streaming, and native `CancelToken` cancellation.
#[derive(Debug, Default, Clone)]
pub struct PostgresDriver;

impl PostgresDriver {
    pub fn new() -> Self {
        Self
    }
}

pub(crate) fn map_pg_err(err: tokio_postgres::Error) -> DbError {
    if err.code() == Some(&SqlState::QUERY_CANCELED) {
        return DbError::Cancelled;
    }
    if let Some(db_err) = err.as_db_error() {
        let mut msg = format!("{}: {}", db_err.severity(), db_err.message());
        if let Some(detail) = db_err.detail() {
            msg.push_str(&format!("\nDetalle: {detail}"));
        }
        if let Some(hint) = db_err.hint() {
            msg.push_str(&format!("\nSugerencia: {hint}"));
        }
        return DbError::Query(msg);
    }
    if err.is_closed() {
        return DbError::Connection("se perdió la conexión con el servidor".to_string());
    }
    DbError::Query(describe_with_causes(&err))
}

/// Explains why a connection could not be opened, including the underlying cause.
pub(crate) fn map_connect_err(err: tokio_postgres::Error) -> DbError {
    if let Some(explanation) = tls::explain(&err) {
        return explanation;
    }
    // Servers that insist on TLS reject the login itself, so the code looks like bad credentials.
    let wants_tls = err.as_db_error().is_some_and(|e| {
        ["no encryption", "SSL off"]
            .iter()
            .any(|t| e.message().contains(t))
    });
    let reason = match err.code() {
        _ if wants_tls => {
            Some("el servidor solo acepta conexiones cifradas: elige «Automático» en Cifrado")
        }
        Some(&SqlState::INVALID_PASSWORD | &SqlState::INVALID_AUTHORIZATION_SPECIFICATION) => {
            Some("usuario o contraseña incorrectos")
        }
        Some(&SqlState::INVALID_CATALOG_NAME) => Some("la base de datos no existe"),
        Some(&SqlState::TOO_MANY_CONNECTIONS) => Some("el servidor no acepta más conexiones"),
        _ => None,
    };
    let detail = match err.as_db_error() {
        Some(db_err) => db_err.message().to_string(),
        None => describe_with_causes(&err),
    };
    DbError::Connection(match reason {
        Some(reason) => format!("{reason} ({detail})"),
        None => detail,
    })
}

/// `tokio-postgres` keeps the useful part (e.g. "connection refused") in the source chain.
fn describe_with_causes(err: &tokio_postgres::Error) -> String {
    let mut text = err.to_string();
    let mut source = err.source();
    while let Some(cause) = source {
        let cause_text = cause.to_string();
        if !text.contains(&cause_text) {
            text.push_str(&format!(": {cause_text}"));
        }
        source = cause.source();
    }
    text
}

fn build_pg_config(cfg: &ConnectionConfig) -> Result<Config, DbError> {
    if let Some(url) = cfg.url.as_deref().map(str::trim).filter(|u| !u.is_empty()) {
        // `required_tls` already took it into account, and the parser rejects some valid values.
        let (url, _) = split_url_param(url, "sslmode");
        let mut pg = url
            .parse::<Config>()
            .map_err(|e| DbError::InvalidConfig(format!("URL de PostgreSQL inválida: {e}")))?;
        if let (None, Some(password)) = (pg.get_password(), cfg.password.as_deref()) {
            pg.password(password);
        }
        return Ok(with_defaults(pg, cfg));
    }

    let mut pg = Config::new();
    let host = cfg.host.as_deref().unwrap_or("localhost").trim();
    if host.is_empty() {
        return Err(DbError::InvalidConfig(
            "El host de PostgreSQL es obligatorio".to_string(),
        ));
    }
    pg.host(host);
    pg.port(cfg.port.unwrap_or(5432));

    if !cfg.database.trim().is_empty() {
        pg.dbname(cfg.database.trim());
    }
    if let Some(user) = cfg.username.as_deref().filter(|u| !u.is_empty()) {
        pg.user(user);
    }
    if let Some(password) = cfg.password.as_deref() {
        pg.password(password);
    }
    Ok(with_defaults(pg, cfg))
}

fn with_defaults(mut pg: Config, cfg: &ConnectionConfig) -> Config {
    pg.ssl_mode(tls::ssl_mode(cfg.required_tls()));
    if pg.get_application_name().is_none() {
        pg.application_name("db-craft");
    }
    if pg.get_connect_timeout().is_none() {
        pg.connect_timeout(CONNECT_TIMEOUT);
    }
    pg
}

pub(crate) async fn connect_client(
    cfg: &ConnectionConfig,
    tunnel: Option<Arc<dyn StreamConnector>>,
) -> Result<(Client, JoinHandle<()>, ServerInfo, Route), DbError> {
    let pg_cfg = build_pg_config(cfg)?;
    let tls = tls::connector(cfg.required_tls()).await?;
    let (client, connection, route) = match tunnel {
        Some(tunnel) => Route::through(&pg_cfg, tunnel, tls).await?,
        None if cfg.ssh.is_some() => {
            return Err(DbError::InvalidConfig(
                "esta conexión necesita un túnel SSH".to_string(),
            ))
        }
        None => Route::direct(&pg_cfg, tls).await?,
    };

    let conn_task = tokio::spawn(async move {
        if let Err(e) = connection.await {
            tracing::warn!("Conexión PostgreSQL cerrada: {e}");
        }
    });

    // The server, or the role, may have another default.
    client
        .batch_execute(STANDARD_STRINGS)
        .await
        .map_err(map_pg_err)?;
    if cfg.read_only {
        // It is not what protects the connection, since anybody can change it: see `preamble.rs`.
        client
            .batch_execute("SET default_transaction_read_only = on")
            .await
            .map_err(map_pg_err)?;
    }

    let row = client
        .query_one(
            "SELECT current_setting('server_version'), current_database()",
            &[],
        )
        .await
        .map_err(map_pg_err)?;
    let version: String = row.get(0);
    let database: String = row.get(1);

    let info = ServerInfo {
        engine: EngineKind::Postgres,
        version: format!("PostgreSQL {version}"),
        database,
    };

    Ok((client, conn_task, info, route))
}

#[async_trait]
impl DatabaseDriver for PostgresDriver {
    fn kind(&self) -> EngineKind {
        EngineKind::Postgres
    }

    fn capabilities(&self) -> EngineCapabilities {
        EngineCapabilities {
            supports_schemas: true,
            supports_catalogs: true,
            supports_transactions: true,
            supports_server_cancel: true,
            supports_explain: true,
            supports_tls: true,
            identifier_quote: '"',
            connection_mode: ConnectionMode::Network { default_port: 5432 },
        }
    }

    async fn test_connection(&self, config: &ConnectionConfig) -> Result<ServerInfo, DbError> {
        test(config, None).await
    }

    async fn open_session(
        &self,
        config: &ConnectionConfig,
    ) -> Result<Box<dyn DatabaseSession>, DbError> {
        open(config, None).await
    }

    async fn test_connection_through(
        &self,
        config: &ConnectionConfig,
        tunnel: Arc<dyn StreamConnector>,
    ) -> Result<ServerInfo, DbError> {
        test(config, Some(tunnel)).await
    }

    async fn open_session_through(
        &self,
        config: &ConnectionConfig,
        tunnel: Arc<dyn StreamConnector>,
    ) -> Result<Box<dyn DatabaseSession>, DbError> {
        open(config, Some(tunnel)).await
    }

    async fn open_writer(
        &self,
        config: &ConnectionConfig,
    ) -> Result<Box<dyn WriteSession>, DbError> {
        open_writer(config, None).await
    }

    async fn open_writer_through(
        &self,
        config: &ConnectionConfig,
        tunnel: Arc<dyn StreamConnector>,
    ) -> Result<Box<dyn WriteSession>, DbError> {
        open_writer(config, Some(tunnel)).await
    }

    async fn foresee(
        &self,
        config: &ConnectionConfig,
        statements: &[&str],
    ) -> Result<Foresight, DbError> {
        foresee(config, None, statements).await
    }

    async fn foresee_through(
        &self,
        config: &ConnectionConfig,
        tunnel: Arc<dyn StreamConnector>,
        statements: &[&str],
    ) -> Result<Foresight, DbError> {
        foresee(config, Some(tunnel), statements).await
    }

    fn connects_to_foresee(&self, statements: &[&str]) -> bool {
        has_to_ask(statements)
    }
}

async fn test(
    config: &ConnectionConfig,
    tunnel: Option<Arc<dyn StreamConnector>>,
) -> Result<ServerInfo, DbError> {
    let (_client, conn_task, info, _route) = connect_client(config, tunnel).await?;
    conn_task.abort();
    Ok(info)
}

async fn open(
    config: &ConnectionConfig,
    tunnel: Option<Arc<dyn StreamConnector>>,
) -> Result<Box<dyn DatabaseSession>, DbError> {
    let (client, conn_task, info, route) = connect_client(config, tunnel).await?;
    let guard = MigrationGuard::open(config);
    let session = PostgresSession::new(client, conn_task, info, config.read_only, guard, route);
    Ok(Box::new(session))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(url: Option<&str>, password: Option<&str>) -> Config {
        let mut cfg = ConnectionConfig::postgres("x", "db", 5432, "app", "ana", None);
        cfg.url = url.map(String::from);
        cfg.password = password.map(String::from);
        build_pg_config(&cfg).unwrap()
    }

    #[test]
    fn url_without_password_uses_the_one_from_the_vault() {
        let pg = config(Some("postgres://ana@db/app"), Some("vault"));
        assert_eq!(pg.get_password(), Some(&b"vault"[..]));
        let pg = config(Some("postgres://ana:url@db/app"), Some("vault"));
        assert_eq!(pg.get_password(), Some(&b"url"[..]));
    }

    #[test]
    fn connections_always_have_a_timeout() {
        assert_eq!(
            config(None, None).get_connect_timeout(),
            Some(&CONNECT_TIMEOUT)
        );
        assert_eq!(
            config(Some("postgres://db/app?connect_timeout=3"), None).get_connect_timeout(),
            Some(&Duration::from_secs(3))
        );
    }
}
