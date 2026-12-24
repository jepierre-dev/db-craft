use dbcraft_core::ConnectionConfig;
use uuid::Uuid;

use crate::runtime::vault::PendingRead;
use crate::runtime::Attempt;

/// Connection that is being opened.
pub struct Connecting {
    pub id: Uuid,
    pub name: String,
    pub step: ConnectingStep,
}

pub enum ConnectingStep {
    /// The vault may be asking the user something in a window of the system.
    ReadingVault {
        read: PendingRead,
        config: Box<ConnectionConfig>,
        /// Keep the SSH passphrase once the connection works.
        remember: bool,
    },
    Opening(Attempt),
}

impl Connecting {
    pub fn text(&self) -> String {
        match self.step {
            ConnectingStep::ReadingVault { .. } => {
                format!("Esperando al llavero para {}...", self.name)
            }
            ConnectingStep::Opening(_) => format!("Conectando a {}...", self.name),
        }
    }
}
