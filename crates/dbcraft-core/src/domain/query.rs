use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::domain::rows::{RowSpace, RowStore};

/// Metadata describing a column in a table or query result set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColumnMeta {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    pub is_primary_key: bool,
    pub default_value: Option<String>,
}

/// Options controlling query execution and memory bounds.
#[derive(Debug, Clone)]
pub struct QueryOptions {
    /// Maximum number of rows to read in a single step.
    pub max_rows: usize,
    /// Keeps the read open, so `DatabaseSession::fetch_more` can continue it, for as long as
    /// nobody asks for rows during this time. `None` ends it with the first page.
    pub keep_open: Option<Duration>,
    /// Where the rows are stored.
    pub space: Arc<RowSpace>,
}

impl Default for QueryOptions {
    fn default() -> Self {
        Self {
            max_rows: 1_000,
            keep_open: None,
            space: RowSpace::unlimited(),
        }
    }
}

/// A read that can go on where it stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenRead {
    /// Unique in this run of the program, so a page can never belong to another query.
    pub id: u64,
    /// The driver ends the read after this time without being asked for rows. `None` means
    /// that waiting costs nothing and it can go on at any time.
    pub idle_limit: Option<Duration>,
}

impl OpenRead {
    pub fn new(idle_limit: Option<Duration>) -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        Self {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            idle_limit,
        }
    }
}

/// Tabular rows returned by a query.
#[derive(Debug, Clone)]
pub struct ResultSet {
    pub columns: Vec<ColumnMeta>,
    pub rows: RowStore,
    pub elapsed_ms: u128,
    /// True if the database has more rows than those in `rows`.
    pub truncated: bool,
    /// How to get the rest. `None` when there is nothing else, or it needs a new execution.
    pub more: Option<OpenRead>,
}

/// Rows that continue a `ResultSet`.
#[derive(Debug, Clone)]
pub struct RowPage {
    pub rows: RowStore,
    pub truncated: bool,
    pub more: Option<OpenRead>,
}

impl ResultSet {
    pub fn append(&mut self, page: RowPage) {
        self.rows.append(page.rows);
        self.truncated = page.truncated;
        self.more = page.more;
    }
}

/// Outcome of executing a SQL statement on a session.
#[derive(Debug, Clone)]
pub enum ExecutionOutcome {
    Rows(ResultSet),
    Affected {
        rows_affected: u64,
        elapsed_ms: u128,
    },
}

impl ExecutionOutcome {
    pub fn elapsed_ms(&self) -> u128 {
        match self {
            ExecutionOutcome::Rows(rs) => rs.elapsed_ms,
            ExecutionOutcome::Affected { elapsed_ms, .. } => *elapsed_ms,
        }
    }
}
