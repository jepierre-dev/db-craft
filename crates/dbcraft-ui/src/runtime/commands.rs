use std::path::PathBuf;

use dbcraft_core::{ConnectionConfig, ObjectPath};
use uuid::Uuid;

/// Commands dispatched from the egui main thread to the background Tokio runtime.
pub enum UiCommand {
    TestConnection {
        config: ConnectionConfig,
    },
    Connect {
        config: ConnectionConfig,
    },
    Disconnect,
    LoadChildren {
        parent: Option<ObjectPath>,
    },
    LoadTableDetails {
        path: ObjectPath,
    },
    ExecuteQuery {
        tab_id: Uuid,
        sql: String,
        max_rows: usize,
    },
    ApplySqlBatch {
        tab_id: Uuid,
        statements: Vec<String>,
    },
    CancelQuery {
        tab_id: Uuid,
    },
    CloseTab {
        tab_id: Uuid,
    },
    SaveTextFile {
        path: PathBuf,
        content: String,
    },
}
