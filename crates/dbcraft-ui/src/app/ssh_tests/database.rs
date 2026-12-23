//! A database at the other end of a tunnel. Each statement makes a round trip through it, so
//! cutting the tunnel cuts the session, as with a real server. The rows come from SQLite.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use dbcraft_core::domain::schema::{
    MigrationError, MigrationReport, MigrationRequest, SchemaModel,
};
use dbcraft_core::{
    ByteStream, CancelHandle, ConnectionConfig, DatabaseDriver, DatabaseSession, DbError,
    EngineCapabilities, EngineKind, ExecutionOutcome, MetadataNode, ObjectPath, QueryOptions,
    RowPage, ServerInfo, StreamConnector, TableDetails, TxState,
};
use dbcraft_postgres::PostgresDriver;
use dbcraft_sqlite::SqliteDriver;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// The database with this name does not exist.
pub const MISSING: &str = "no_existe";

/// Answers each byte with the same one.
pub async fn serve() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let (mut read, mut write) = socket.split();
                let _ = tokio::io::copy(&mut read, &mut write).await;
            });
        }
    });
    port
}

/// When the tunnel goes away in the middle of a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cut {
    BeforeCommit,
    /// The change is done, but its answer never arrives.
    AtCommit,
}

/// Passes for the PostgreSQL driver.
#[derive(Clone, Default)]
pub struct Database {
    /// Statements that were sent, whether or not the answer came back.
    pub sent: Arc<Mutex<Vec<String>>>,
    /// Where the data is. Without it each session has its own, in memory.
    pub file: Arc<Mutex<Option<PathBuf>>>,
    /// The next change waits at this point until the tunnel is cut.
    pub cut: Arc<Mutex<Option<Cut>>>,
}

/// Stands for a whole change in `Database::sent`.
pub const MIGRATION: &str = "(migration)";

impl Database {
    fn send(&self, what: &str) {
        self.sent.lock().unwrap().push(what.to_string());
    }
}

#[async_trait]
impl DatabaseDriver for Database {
    fn kind(&self) -> EngineKind {
        EngineKind::Postgres
    }

    fn capabilities(&self) -> EngineCapabilities {
        PostgresDriver::new().capabilities()
    }

    async fn test_connection(&self, _: &ConnectionConfig) -> Result<ServerInfo, DbError> {
        panic!("it connected directly");
    }

    async fn open_session(
        &self,
        _: &ConnectionConfig,
    ) -> Result<Box<dyn DatabaseSession>, DbError> {
        panic!("it connected directly");
    }

    async fn test_connection_through(
        &self,
        config: &ConnectionConfig,
        tunnel: Arc<dyn StreamConnector>,
    ) -> Result<ServerInfo, DbError> {
        let session = self.open_session_through(config, tunnel).await?;
        Ok(session.server_info().clone())
    }

    async fn open_session_through(
        &self,
        config: &ConnectionConfig,
        tunnel: Arc<dyn StreamConnector>,
    ) -> Result<Box<dyn DatabaseSession>, DbError> {
        let (host, port) = (config.host.as_deref().unwrap(), config.port.unwrap());
        let stream = tunnel.open(host, port).await?;
        if config.database == MISSING {
            return Err(DbError::Connection("la base no existe".to_string()));
        }
        let file = self.file.lock().unwrap().clone();
        let data = match file {
            Some(path) => ConnectionConfig::sqlite_file("rows", path.to_string_lossy()),
            None => ConnectionConfig::sqlite_memory("rows"),
        };
        Ok(Box::new(Session {
            rows: SqliteDriver::new().open_session(&data).await?,
            stream,
            _tunnel: tunnel,
            database: self.clone(),
        }))
    }
}

struct Session {
    rows: Box<dyn DatabaseSession>,
    stream: Box<dyn ByteStream>,
    /// Closes when nobody holds it.
    _tunnel: Arc<dyn StreamConnector>,
    database: Database,
}

impl Session {
    /// Fails as the real driver does, which says how much it knows.
    async fn wait_for_the_cut(&mut self, state: &str) -> MigrationError {
        loop {
            if let Err(error) = self.round_trip().await {
                return MigrationError::Failed {
                    step: None,
                    reason: error.to_string(),
                    state: state.to_string(),
                    backups: Vec::new(),
                };
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    async fn round_trip(&mut self) -> Result<(), DbError> {
        let lost = |err: std::io::Error| DbError::Connection(err.to_string());
        self.stream.write_all(b"?").await.map_err(lost)?;
        self.stream.flush().await.map_err(lost)?;
        self.stream.read_u8().await.map_err(lost)?;
        Ok(())
    }
}

#[async_trait]
impl DatabaseSession for Session {
    fn server_info(&self) -> &ServerInfo {
        self.rows.server_info()
    }

    fn tx_state(&self) -> TxState {
        self.rows.tx_state()
    }

    fn cancel_handle(&self) -> Arc<dyn CancelHandle> {
        self.rows.cancel_handle()
    }

    async fn list_children(
        &mut self,
        parent: Option<&ObjectPath>,
    ) -> Result<Vec<MetadataNode>, DbError> {
        self.round_trip().await?;
        self.rows.list_children(parent).await
    }

    async fn table_details(&mut self, path: &ObjectPath) -> Result<TableDetails, DbError> {
        self.round_trip().await?;
        self.rows.table_details(path).await
    }

    async fn read_schema(&mut self) -> Result<SchemaModel, DbError> {
        self.round_trip().await?;
        self.rows.read_schema().await
    }

    async fn apply_migration(
        &mut self,
        request: &MigrationRequest,
    ) -> Result<MigrationReport, MigrationError> {
        self.database.send(MIGRATION);
        let cut = *self.database.cut.lock().unwrap();
        if cut == Some(Cut::BeforeCommit) {
            return Err(self.wait_for_the_cut("No se cambió nada").await);
        }
        let report = self.rows.apply_migration(request).await?;
        match cut {
            None => Ok(report),
            Some(_) => Err(self.wait_for_the_cut(MigrationError::NO_ANSWER).await),
        }
    }

    async fn schema_version(&mut self) -> Result<Option<String>, DbError> {
        self.round_trip().await?;
        self.rows.schema_version().await
    }

    async fn execute(
        &mut self,
        sql: &str,
        options: QueryOptions,
    ) -> Result<ExecutionOutcome, DbError> {
        self.database.send(sql);
        self.round_trip().await?;
        self.rows.execute(sql, options).await
    }

    async fn fetch_more(&mut self, id: u64, max_rows: usize) -> Result<RowPage, DbError> {
        self.round_trip().await?;
        self.rows.fetch_more(id, max_rows).await
    }

    async fn end_read(&mut self) -> Result<(), DbError> {
        self.rows.end_read().await
    }

    async fn close(self: Box<Self>) -> Result<(), DbError> {
        self.rows.close().await
    }
}
