use dbcraft_complete::Completions;
use dbcraft_core::{
    ConnectionConfig, DbError, ExecutionOutcome, MetadataNode, ObjectPath, RowPage,
    SelectionSummary, ServerInfo, TableDetails, TxState,
};
use uuid::Uuid;

use crate::runtime::{DesignEvent, Epoch, FileEvent};
use crate::state::{DiagramRead, Level, SchemaNews, SummaryKey};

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
    /// Whether the last thing asked of the database got through.
    Reached {
        epoch: Epoch,
        reached: bool,
    },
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
        result: Result<DiagramRead, String>,
    },
    SchemaRefreshed {
        epoch: Epoch,
        read_id: u64,
        news: SchemaNews,
        /// That of a new session, if it could be asked.
        search_path: Option<Vec<String>>,
    },
    /// The session of a tab looks for names somewhere else. `None` if it no longer exists.
    SearchPathChanged {
        epoch: Epoch,
        tab_id: Uuid,
        search_path: Option<Vec<String>>,
    },
    CompletionReady {
        id: u64,
        found: Completions,
    },
    Design(DesignEvent),
    /// `tx_state` is `None` in these three when it was cancelled before getting to the session,
    /// so nothing has changed there.
    QueryFinished {
        run_id: u64,
        result: Result<ExecutionOutcome, DbError>,
        tx_state: Option<TxState>,
    },
    RowEditsApplied {
        run_id: u64,
        result: Result<usize, String>,
        tx_state: Option<TxState>,
    },
    SqlFile(FileEvent),
    PageRead {
        tab_id: Uuid,
        request: u64,
        result: Result<RowPage, DbError>,
        tx_state: Option<TxState>,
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
