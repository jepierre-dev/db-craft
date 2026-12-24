use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use dbcraft_complete::IndexSlot;
use dbcraft_core::domain::schema::SchemaModel;
use dbcraft_core::{
    ConnectionConfig, ExportFormat, InsertTarget, ObjectPath, PendingRows, ResultSet, Selection,
};
use uuid::Uuid;

use crate::runtime::{Attempt, DesignCommand, FileCommand, HostKeyCommand};
use crate::state::SummaryKey;

/// Number of a connection within this run of the app. Commands carry the one the user was
/// looking at, so nothing meant for a database can ever run on the next one.
pub type Epoch = u64;

/// Text formats of the clipboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyFormat {
    Tsv { headers: bool },
    Json,
}

/// Commands dispatched from the egui main thread to the background Tokio runtime.
pub enum UiCommand {
    TestConnection {
        test_id: Uuid,
        config: ConnectionConfig,
    },
    Connect {
        config: ConnectionConfig,
        attempt: Attempt,
    },
    Disconnect,
    LoadChildren {
        epoch: Epoch,
        parent: Option<ObjectPath>,
    },
    LoadTableDetails {
        epoch: Epoch,
        path: ObjectPath,
    },
    /// Reads the whole schema for a diagram.
    ReadDiagram {
        epoch: Epoch,
        read_id: u64,
        /// What the diagram already shows. Without it, what is in memory comes first.
        known: Option<Arc<SchemaModel>>,
    },
    /// Brings the schema used by the completion up to date.
    RefreshSchema {
        epoch: Epoch,
        read_id: u64,
        index: Arc<IndexSlot>,
    },
    /// Freeing it may take a while.
    DropIndex(Arc<IndexSlot>),
    CancelDiagramRead {
        read_id: u64,
    },
    /// Work about the design of the diagram.
    Design(DesignCommand),
    /// Exports a drawing or a script, whole or not at all.
    SaveDiagram {
        path: PathBuf,
        content: String,
    },
    ExecuteQuery {
        epoch: Epoch,
        tab_id: Uuid,
        run_id: u64,
        sql: String,
        max_rows: usize,
        /// Idle time after which the driver ends the read of the remaining rows.
        keep_open: Duration,
        /// When the rows come straight from a table, its keys are added to the result.
        source_table: Option<ObjectPath>,
    },
    ApplyRowEdits {
        epoch: Epoch,
        tab_id: Uuid,
        run_id: u64,
        statements: Vec<String>,
    },
    /// Reads the next page of the result of a tab.
    FetchMore {
        epoch: Epoch,
        tab_id: Uuid,
        request: u64,
        read_id: u64,
        max_rows: usize,
    },
    EndRead {
        epoch: Epoch,
        tab_id: Uuid,
    },
    /// Brings from disk rows that are about to be shown.
    LoadRows(PendingRows),
    CopySelection {
        selection: Selection,
        format: CopyFormat,
    },
    Summarize {
        tab_id: Uuid,
        key: SummaryKey,
        selection: Selection,
    },
    CancelQuery {
        tab_id: Uuid,
    },
    CloseTab {
        tab_id: Uuid,
    },
    SqlFile(FileCommand),
    HostKey(HostKeyCommand),
    ExportResult {
        result: ResultSet,
        format: ExportFormat,
        target: InsertTarget,
        path: PathBuf,
    },
}
