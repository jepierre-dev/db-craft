use std::path::PathBuf;

use crate::runtime::design::DesignCommand;
use dbcraft_core::{ConnectionConfig, ObjectPath};
use uuid::Uuid;

/// Number of a connection within this run of the app. Commands carry the one the user was
/// looking at, so nothing meant for a database can ever run on the next one.
pub type Epoch = u64;

/// Commands dispatched from the egui main thread to the background Tokio runtime.
pub enum UiCommand {
    TestConnection {
        test_id: Uuid,
        config: ConnectionConfig,
    },
    Connect {
        config: ConnectionConfig,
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
    },
    CancelDiagramRead {
        read_id: u64,
    },
    /// Work about the design of the diagram.
    Design(DesignCommand),
    ExecuteQuery {
        epoch: Epoch,
        tab_id: Uuid,
        run_id: u64,
        sql: String,
        max_rows: usize,
        /// When the rows come straight from a table, its keys are added to the result.
        source_table: Option<ObjectPath>,
    },
    ApplyRowEdits {
        epoch: Epoch,
        tab_id: Uuid,
        run_id: u64,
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
        /// Extra detail for the confirmation, e.g. that the exported result was partial.
        note: Option<String>,
    },
}
