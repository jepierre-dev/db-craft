use async_trait::async_trait;
use dbcraft_core::{
    ConnectionConfig, ConnectionMode, DatabaseDriver, DatabaseSession, DbError, EngineCapabilities,
    EngineKind, ServerInfo,
};
use tokio::task::JoinHandle;
use tokio_postgres::error::SqlState;
use tokio_postgres::{Client, Config, NoTls};

use crate::session::PostgresSession;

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
    DbError::Query(err.to_string())
}

fn build_pg_config(cfg: &ConnectionConfig) -> Result<Config, DbError> {
    if let Some(url) = cfg.url.as_deref().map(str::trim).filter(|u| !u.is_empty()) {
        return url
            .parse::<Config>()
            .map_err(|e| DbError::InvalidConfig(format!("URL de PostgreSQL inválida: {e}")));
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
    pg.application_name("db-craft");
    Ok(pg)
}

async fn connect_client(
    cfg: &ConnectionConfig,
) -> Result<(Client, JoinHandle<()>, ServerInfo), DbError> {
    let pg_cfg = build_pg_config(cfg)?;
    let (client, connection) = pg_cfg
        .connect(NoTls)
        .await
        .map_err(|e| DbError::Connection(e.to_string()))?;

    let conn_task = tokio::spawn(async move {
        if let Err(e) = connection.await {
            tracing::warn!("Conexión PostgreSQL cerrada: {e}");
        }
    });

    if cfg.read_only {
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

    Ok((client, conn_task, info))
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
            identifier_quote: '"',
            connection_mode: ConnectionMode::Network { default_port: 5432 },
        }
    }

    async fn test_connection(&self, config: &ConnectionConfig) -> Result<ServerInfo, DbError> {
        let (_client, conn_task, info) = connect_client(config).await?;
        conn_task.abort();
        Ok(info)
    }

    async fn open_session(
        &self,
        config: &ConnectionConfig,
    ) -> Result<Box<dyn DatabaseSession>, DbError> {
        let (client, conn_task, server_info) = connect_client(config).await?;
        Ok(Box::new(PostgresSession::new(
            client,
            conn_task,
            server_info,
        )))
    }
}
