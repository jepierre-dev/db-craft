use dbcraft_core::{
    ConnectionConfig, ExecutionOutcome, MetadataNode, ObjectPath, ServerInfo, TableDetails, TxState,
};
use uuid::Uuid;

/// Events sent back from the background Tokio runtime to the egui main thread.
pub enum AppEvent {
    TestConnectionResult(Result<ServerInfo, String>),
    Connected {
        config: ConnectionConfig,
        info: ServerInfo,
    },
    ConnectFailed(String),
    Disconnected,
    ChildrenLoaded {
        parent: Option<ObjectPath>,
        result: Result<Vec<MetadataNode>, String>,
    },
    TableDetailsLoaded {
        path: ObjectPath,
        result: Result<TableDetails, String>,
    },
    QueryFinished {
        tab_id: Uuid,
        result: Result<(ExecutionOutcome, TxState), String>,
    },
    BatchApplied {
        tab_id: Uuid,
        result: Result<(usize, TxState), String>,
    },
    InfoMessage(String),
}
