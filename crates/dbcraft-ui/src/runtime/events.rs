use dbcraft_core::{
    ConnectionConfig, DbError, ExecutionOutcome, MetadataNode, ObjectPath, RowPage,
    SelectionSummary, ServerInfo, TableDetails, TxState,
};
use uuid::Uuid;

use crate::runtime::{Epoch, FileEvent};
use crate::state::{DiagramSource, Level, SummaryKey};

/// Events sent back from the background Tokio runtime to the egui main thread.
pub enum AppEvent {
    TestConnectionResult {
        test_id: Uuid,
        result: Result<ServerInfo, DbError>,
    },
    /// `config` never carries the password.
    Connected {
        epoch: Epoch,
        config: ConnectionConfig,
        info: ServerInfo,
    },
    ConnectFailed {
        config: ConnectionConfig,
        error: DbError,
    },
    /// The fingerprint the user accepted is saved, or not.
    HostTrusted {
        result: Result<(), String>,
    },
    Disconnected,
    ChildrenLoaded {
        epoch: Epoch,
        parent: Option<ObjectPath>,
        result: Result<Vec<MetadataNode>, String>,
    },
    TableDetailsLoaded {
        epoch: Epoch,
        path: ObjectPath,
        result: Result<TableDetails, String>,
    },
    DiagramRead {
        epoch: Epoch,
        read_id: u64,
        result: Result<DiagramSource, String>,
    },
    QueryFinished {
        run_id: u64,
        result: Result<ExecutionOutcome, String>,
        tx_state: TxState,
    },
    RowEditsApplied {
        run_id: u64,
        result: Result<usize, String>,
        tx_state: TxState,
    },
    SqlFile(FileEvent),
    PageRead {
        tab_id: Uuid,
        request: u64,
        result: Result<RowPage, DbError>,
        tx_state: TxState,
    },
    SummaryReady {
        tab_id: Uuid,
        key: SummaryKey,
        result: Result<SelectionSummary, String>,
    },
    /// Text for the clipboard, which only the UI thread can reach.
    TextReady {
        text: String,
        rows: usize,
    },
    Notice {
        level: Level,
        text: String,
    },
}
