use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;

use crate::domain::{ConnectionConfig, DbError, DbValue, EngineKind};
use crate::ports::session::CancelHandle;
use crate::ports::tunnel::StreamConnector;

/// Bounds the engine side enforces while it reads, so an excessive result is never materialized.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadLimits {
    pub max_rows: usize,
    pub max_result_bytes: usize,
    pub max_cell_bytes: usize,
    pub timeout: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuardedAction {
    /// Runs the query and returns its rows.
    Rows,
    /// Returns the plan without running the query.
    Plan,
}

#[derive(Debug, Clone)]
pub struct GuardedRequest {
    pub sql: String,
    pub action: GuardedAction,
    pub limits: ReadLimits,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Truncation {
    Rows,
    Bytes,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct GuardedRows {
    /// Name and engine type of each column.
    pub columns: Vec<(String, String)>,
    pub rows: Vec<Vec<DbValue>>,
    /// Row and column of the values that were shortened.
    pub cut_cells: Vec<(usize, usize)>,
    /// Why there are rows missing, if there are.
    pub truncated: Option<Truncation>,
    /// Advice about the connection, in Spanish and ready to be shown.
    pub notices: Vec<String>,
}

/// Port for running SQL written by someone who is not trusted, such as an AI agent. The adapter
/// has to make the engine itself refuse to write; checking the text is not enough.
#[async_trait]
pub trait GuardedDriver: Send + Sync {
    fn kind(&self) -> EngineKind;

    async fn open_guarded(
        &self,
        config: &ConnectionConfig,
    ) -> Result<Box<dyn GuardedSession>, DbError>;

    /// The same, going through `tunnel` and never directly.
    async fn open_guarded_through(
        &self,
        _config: &ConnectionConfig,
        _tunnel: Arc<dyn StreamConnector>,
    ) -> Result<Box<dyn GuardedSession>, DbError> {
        Err(DbError::UnsupportedOperation(
            "este motor no admite túneles SSH".to_string(),
        ))
    }
}

/// A connection that serves a single statement, so nothing a query changes in its session can
/// affect the next one.
#[async_trait]
pub trait GuardedSession: Send {
    fn cancel_handle(&self) -> Arc<dyn CancelHandle>;

    /// Fails with `DbError::Cancelled` if it was cancelled or ran out of time, and with
    /// `DbError::Blocked` if it was not a read.
    async fn read(self: Box<Self>, request: GuardedRequest) -> Result<GuardedRows, DbError>;
}
