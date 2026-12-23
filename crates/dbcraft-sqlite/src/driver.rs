use async_trait::async_trait;
use dbcraft_core::{
    ConnectionConfig, ConnectionMode, DatabaseDriver, DatabaseSession, DbError, EngineCapabilities,
    EngineKind, ServerInfo,
};
use rusqlite::{Connection, OpenFlags};

use crate::session::spawn_sqlite_session;

/// SQLite driver backed by embedded `rusqlite` running each session on a dedicated OS thread.
#[derive(Debug, Default, Clone)]
pub struct SqliteDriver;

impl SqliteDriver {
    pub fn new() -> Self {
        Self
    }
}

pub(crate) fn open_sqlite_connection(config: &ConnectionConfig) -> Result<Connection, DbError> {
    let path = config.database.trim();
    if path.is_empty() {
        return Err(DbError::InvalidConfig(
            "La ruta del archivo SQLite o ':memory:' es obligatoria".to_string(),
        ));
    }

    let conn = if path == ":memory:" {
        Connection::open_in_memory()
    } else if config.read_only {
        Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
    } else {
        Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
    }
    .map_err(|e| DbError::Connection(e.to_string()))?;

    let _ = conn.execute_batch("PRAGMA foreign_keys = ON;");
    Ok(conn)
}

pub(crate) fn read_server_info(conn: &Connection, database: &str) -> Result<ServerInfo, DbError> {
    let version: String = conn
        .query_row("SELECT sqlite_version()", [], |row| row.get(0))
        .map_err(|e| DbError::Connection(e.to_string()))?;

    Ok(ServerInfo {
        engine: EngineKind::Sqlite,
        version: format!("SQLite {version}"),
        database: database.to_string(),
    })
}

#[async_trait]
impl DatabaseDriver for SqliteDriver {
    fn kind(&self) -> EngineKind {
        EngineKind::Sqlite
    }

    fn capabilities(&self) -> EngineCapabilities {
        EngineCapabilities {
            supports_schemas: false,
            supports_catalogs: true,
            supports_transactions: true,
            supports_server_cancel: true,
            supports_explain: true,
            identifier_quote: '"',
            connection_mode: ConnectionMode::LocalFile {
                extensions: vec![
                    "db".to_string(),
                    "sqlite".to_string(),
                    "sqlite3".to_string(),
                ],
            },
        }
    }

    async fn test_connection(&self, config: &ConnectionConfig) -> Result<ServerInfo, DbError> {
        let cfg = config.clone();
        tokio::task::spawn_blocking(move || {
            let conn = open_sqlite_connection(&cfg)?;
            read_server_info(&conn, &cfg.database)
        })
        .await
        .map_err(|e| DbError::Internal(e.to_string()))?
    }

    async fn open_session(
        &self,
        config: &ConnectionConfig,
    ) -> Result<Box<dyn DatabaseSession>, DbError> {
        spawn_sqlite_session(config).await
    }
}
