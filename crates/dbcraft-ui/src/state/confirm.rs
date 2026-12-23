use dbcraft_core::ConnectionConfig;
use uuid::Uuid;

use crate::state::{DiagramView, TableListing};

/// What happens once the user accepts a confirmation dialog.
pub enum ConfirmedAction {
    RunStatements {
        tab_id: Uuid,
        statements: Vec<String>,
    },
    RunTableQuery {
        tab_id: Uuid,
        listing: Box<TableListing>,
    },
    CloseTab(Uuid),
    /// Writes the console over a file that another program has changed.
    OverwriteFile(Uuid),
    Connect(Box<ConnectionConfig>),
    Disconnect,
    DeleteConnection(Uuid),
    ForgetSshHost {
        host: String,
        port: u16,
    },
    ClearHistory,
    /// Another diagram, or the example, in the place of one with changes.
    ReplaceDiagram(Option<DiagramView>),
    CloseDiagram,
    /// Stop editing it, without what was changed.
    DiscardDesign,
    CloseApp,
}

/// Question shown before an action that destroys data or discards unsaved work.
pub struct Confirmation {
    pub title: String,
    /// One reason per line, already phrased as consequences.
    pub reasons: Vec<String>,
    /// SQL about to run, when there is any.
    pub sql: Option<String>,
    /// Verb of the action ("Eliminar", "Ejecutar"...), never a bare "OK".
    pub accept_label: &'static str,
    pub action: ConfirmedAction,
}
