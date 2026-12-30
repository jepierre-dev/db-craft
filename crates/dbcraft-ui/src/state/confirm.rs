use dbcraft_core::{AgentAccess, ConnectionConfig, WriteTarget};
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
    /// Lets agents read rows of a production connection. Declining leaves what it had.
    AllowAgentRead {
        shown: Box<WriteTarget>,
        /// Only to say which one it is.
        group: Option<String>,
        level_shown: AgentAccess,
        /// What agents can do with it now.
        current: AgentAccess,
    },
    /// Lets agents propose changes in the connection that was shown, and in no other.
    AllowAgentWrite {
        shown: Box<WriteTarget>,
        group: Option<String>,
        level_shown: AgentAccess,
    },
    ClearAgentActivity,
    /// Writes in the file of an application the change that was shown.
    ChangeAgentApp {
        disconnects: bool,
    },
    /// Another diagram, or the example, in the place of one with changes.
    ReplaceDiagram(Option<DiagramView>),
    CloseDiagram,
    /// Stop editing it, without what was changed.
    DiscardDesign,
    CloseApp,
}

impl ConfirmedAction {
    /// The connection that agents would get a permission on, with its group.
    pub fn agent_connection(&self) -> Option<(&WriteTarget, Option<&str>)> {
        match self {
            Self::AllowAgentRead { shown, group, .. }
            | Self::AllowAgentWrite { shown, group, .. } => Some((shown, group.as_deref())),
            _ => None,
        }
    }

    /// Name of the safe answer.
    pub fn cancel_label(&self) -> &'static str {
        match self {
            Self::AllowAgentRead { current, .. } => match current {
                AgentAccess::None => "Mantener sin acceso",
                AgentAccess::Schema | AgentAccess::Read | AgentAccess::Write => {
                    "Mantener solo el esquema"
                }
            },
            _ => "Cancelar",
        }
    }

    /// True when it only adds something and can be undone.
    pub fn is_harmless(&self) -> bool {
        matches!(self, Self::ChangeAgentApp { disconnects: false })
    }

    pub fn shows_sql(&self) -> bool {
        !matches!(self, Self::ChangeAgentApp { .. })
    }
}

/// Question shown before an action that destroys data or discards unsaved work.
pub struct Confirmation {
    pub title: String,
    /// One reason per line, already phrased as consequences.
    pub reasons: Vec<String>,
    /// SQL about to run, or text about to be written, when there is any.
    pub sql: Option<String>,
    /// Verb of the action ("Eliminar", "Ejecutar"...), never a bare "OK".
    pub accept_label: &'static str,
    pub action: ConfirmedAction,
}
