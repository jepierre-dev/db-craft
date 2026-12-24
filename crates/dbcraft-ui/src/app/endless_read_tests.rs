//! SQLite whose schema never finishes being read, unless somebody cancels it.
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use async_trait::async_trait;
use dbcraft_core::domain::schema::{
    MigrationError, MigrationReport, MigrationRequest, SchemaModel,
};
use dbcraft_core::{
    CancelHandle, ConnectionConfig, DatabaseDriver, DatabaseSession, DbError, EngineCapabilities,
    EngineKind, ExecutionOutcome, MetadataNode, ObjectPath, QueryOptions, RowPage, ServerInfo,
    TableDetails, TxState,
};
use dbcraft_sqlite::SqliteDriver;
use tokio::sync::Notify;

#[derive(Clone, Default)]
pub(super) struct EndlessRead {
    ongoing: Arc<AtomicUsize>,
}

impl EndlessRead {
    /// Whether the database is reading its schema right now.
    pub fn is_reading(&self) -> bool {
        self.ongoing.load(Ordering::SeqCst) > 0
    }
}

#[async_trait]
impl DatabaseDriver for EndlessRead {
    fn kind(&self) -> EngineKind {
        EngineKind::Sqlite
    }

    fn capabilities(&self) -> EngineCapabilities {
        SqliteDriver::new().capabilities()
    }

    async fn test_connection(&self, config: &ConnectionConfig) -> Result<ServerInfo, DbError> {
        SqliteDriver::new().test_connection(config).await
    }

    async fn open_session(
        &self,
        config: &ConnectionConfig,
    ) -> Result<Box<dyn DatabaseSession>, DbError> {
        Ok(Box::new(Session {
            inner: SqliteDriver::new().open_session(config).await?,
            ongoing: Arc::clone(&self.ongoing),
            cancelled: Arc::default(),
        }))
    }
}

struct Session {
    inner: Box<dyn DatabaseSession>,
    ongoing: Arc<AtomicUsize>,
    cancelled: Arc<Notify>,
}

struct Cancel {
    inner: Arc<dyn CancelHandle>,
    cancelled: Arc<Notify>,
}

#[async_trait]
impl CancelHandle for Cancel {
    async fn cancel(&self) -> Result<(), DbError> {
        self.cancelled.notify_waiters();
        self.inner.cancel().await
    }
}

/// Counts a read until it ends, however it does.
struct Ongoing(Arc<AtomicUsize>);

impl Drop for Ongoing {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

#[async_trait]
impl DatabaseSession for Session {
    fn server_info(&self) -> &ServerInfo {
        self.inner.server_info()
    }

    fn tx_state(&self) -> TxState {
        self.inner.tx_state()
    }

    fn cancel_handle(&self) -> Arc<dyn CancelHandle> {
        Arc::new(Cancel {
            inner: self.inner.cancel_handle(),
            cancelled: Arc::clone(&self.cancelled),
        })
    }

    async fn list_children(
        &mut self,
        parent: Option<&ObjectPath>,
    ) -> Result<Vec<MetadataNode>, DbError> {
        self.inner.list_children(parent).await
    }

    async fn table_details(&mut self, path: &ObjectPath) -> Result<TableDetails, DbError> {
        self.inner.table_details(path).await
    }

    async fn read_schema(&mut self) -> Result<SchemaModel, DbError> {
        let cancelled = self.cancelled.notified();
        self.ongoing.fetch_add(1, Ordering::SeqCst);
        let _ongoing = Ongoing(Arc::clone(&self.ongoing));
        cancelled.await;
        Err(DbError::Cancelled)
    }

    async fn apply_migration(
        &mut self,
        request: &MigrationRequest,
    ) -> Result<MigrationReport, MigrationError> {
        self.inner.apply_migration(request).await
    }

    async fn execute(
        &mut self,
        sql: &str,
        options: QueryOptions,
    ) -> Result<ExecutionOutcome, DbError> {
        self.inner.execute(sql, options).await
    }

    async fn fetch_more(&mut self, id: u64, max_rows: usize) -> Result<RowPage, DbError> {
        self.inner.fetch_more(id, max_rows).await
    }

    async fn end_read(&mut self) -> Result<(), DbError> {
        self.inner.end_read().await
    }

    async fn close(self: Box<Self>) -> Result<(), DbError> {
        self.inner.close().await
    }
}
