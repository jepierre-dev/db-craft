use std::sync::Arc;

use async_trait::async_trait;

use crate::domain::{
    schema::{MigrationError, MigrationReport, MigrationRequest, SchemaModel},
    DbError, ExecutionOutcome, MetadataNode, ObjectPath, QueryOptions, ServerInfo, TableDetails,
    TxState,
};

/// Handle that can request real server-side or driver-side cancellation of a running query.
#[async_trait]
pub trait CancelHandle: Send + Sync {
    async fn cancel(&self) -> Result<(), DbError>;
}

/// Port representing a live, pinned database connection backing a query tab or schema explorer.
#[async_trait]
pub trait DatabaseSession: Send {
    fn server_info(&self) -> &ServerInfo;

    fn tx_state(&self) -> TxState;

    fn cancel_handle(&self) -> Arc<dyn CancelHandle>;

    /// Lazily lists child objects for the explorer tree.
    async fn list_children(
        &mut self,
        parent: Option<&ObjectPath>,
    ) -> Result<Vec<MetadataNode>, DbError>;

    /// Returns columns, indexes, foreign keys, and optional DDL for a table/view.
    async fn table_details(&mut self, path: &ObjectPath) -> Result<TableDetails, DbError>;

    /// Reads the structure of the whole database with a fixed number of catalog queries.
    async fn read_schema(&mut self) -> Result<SchemaModel, DbError>;

    /// A text that changes whenever the schema does, much cheaper to get than the schema. It may
    /// also change on its own. `None` if there is no reliable way, or inside a transaction.
    async fn schema_version(&mut self) -> Result<Option<String>, DbError> {
        Ok(None)
    }

    /// Runs an approved plan, all or nothing except for the steps marked as outside the
    /// transaction. Implementations have to ask `MigrationPolicy` first.
    async fn apply_migration(
        &mut self,
        request: &MigrationRequest,
    ) -> Result<MigrationReport, MigrationError>;

    /// Executes a single SQL statement with bounded streaming (`options.max_rows`).
    async fn execute(
        &mut self,
        sql: &str,
        options: QueryOptions,
    ) -> Result<ExecutionOutcome, DbError>;

    /// Closes the underlying connection cleanly.
    async fn close(self: Box<Self>) -> Result<(), DbError>;
}
