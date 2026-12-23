use serde::{Deserialize, Serialize};

use crate::domain::value::DbValue;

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
#[derive(Debug, Clone, Copy)]
pub struct QueryOptions {
    /// Maximum number of rows to materialize in memory for a single execution.
    pub max_rows: usize,
}

impl Default for QueryOptions {
    fn default() -> Self {
        Self { max_rows: 1_000 }
    }
}

/// Tabular rows returned by a query.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResultSet {
    pub columns: Vec<ColumnMeta>,
    pub rows: Vec<Vec<DbValue>>,
    pub elapsed_ms: u128,
    /// True if the database had more rows than `QueryOptions::max_rows`.
    pub truncated: bool,
}

/// Outcome of executing a SQL statement on a session.
#[derive(Debug, Clone, Serialize, Deserialize)]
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
