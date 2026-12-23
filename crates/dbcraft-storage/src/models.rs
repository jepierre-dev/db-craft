use chrono::{DateTime, Utc};
use dbcraft_core::EngineKind;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// A persisted record of a SQL execution shown in the Query History panel.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueryHistoryEntry {
    pub id: i64,
    pub connection_id: Option<Uuid>,
    pub connection_name: String,
    pub engine: EngineKind,
    pub sql: String,
    pub executed_at: DateTime<Utc>,
    pub elapsed_ms: u64,
    pub row_count: Option<u64>,
    pub success: bool,
    pub error_message: Option<String>,
}
