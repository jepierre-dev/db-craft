use dbcraft_core::{
    ConnectionConfig, ExecutionOutcome, MetadataNode, ObjectPath, ServerInfo, TableDetails, TxState,
};
use uuid::Uuid;

use crate::runtime::design::DesignEvent;
use crate::runtime::Epoch;
use crate::state::{DiagramSource, Level};

/// Events sent back from the background Tokio runtime to the egui main thread.
pub enum AppEvent {
    TestConnectionResult {
        test_id: Uuid,
        result: Result<ServerInfo, String>,
    },
    /// `config` never carries the password.
    Connected {
        epoch: Epoch,
        config: ConnectionConfig,
        info: ServerInfo,
    },
    ConnectFailed {
        config: ConnectionConfig,
        error: String,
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
    Design(DesignEvent),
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
    Notice {
        level: Level,
        text: String,
    },
}
