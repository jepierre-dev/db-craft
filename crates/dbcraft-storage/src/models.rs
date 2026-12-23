use chrono::{DateTime, Utc};
use dbcraft_core::EngineKind;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// A persisted record of a SQL execution shown in the Query History panel.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueryHistoryEntry {
    pub id: i64,
    pub connection_id: Option<Uuid>,
    pub connection_name: String,
    pub engine: EngineKind,
    pub sql: String,
    pub executed_at: DateTime<Utc>,
    pub elapsed_ms: u64,
    pub row_count: Option<u64>,
    pub success: bool,
    pub error_message: Option<String>,
}

/// `.sql` file a console was opened from or saved to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsoleFile {
    pub path: String,
    /// The file starts with a UTF-8 byte order mark.
    pub bom: bool,
    /// The file ends its lines with CRLF, although the editor works with LF.
    pub crlf: bool,
    /// Fingerprint of the bytes last read from or written to the file.
    pub fingerprint: u64,
}

/// A console as it is remembered between sessions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedConsole {
    pub id: Uuid,
    pub title: String,
    pub sql: String,
    pub cursor: usize,
    pub connection_id: Option<Uuid>,
    pub file: Option<ConsoleFile>,
}

/// What changed in the consoles since the last time they were saved.
#[derive(Debug, Clone, Default)]
pub struct ConsoleBatch {
    pub changed: Vec<SavedConsole>,
    pub closed: Vec<Uuid>,
    /// Every open console, from left to right.
    pub order: Vec<Uuid>,
    pub active: Option<Uuid>,
}

#[derive(Debug, Default)]
pub struct RestoredConsoles {
    pub consoles: Vec<SavedConsole>,
    pub active: Option<Uuid>,
    /// Encrypted consoles that the key in the vault does not open. Zero if the vault failed.
    pub discardable: usize,
    pub notices: Vec<ConsoleNotice>,
}

/// Something the user should know about the autosave. Never carries SQL nor the key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConsoleNotice {
    /// There is no credential vault, so consoles are kept in plain text.
    NotEncrypted,
    /// Without encryption, a console with a password is not saved.
    SecretNotSaved { title: String },
    /// Consoles kept on disk that cannot be read: their key is missing or the vault failed.
    KeyUnavailable { consoles: usize },
    /// Consoles kept on disk that were altered or belong to another key.
    Unreadable { consoles: usize },
    /// The vault is back and what was in plain text no longer is.
    NowEncrypted { consoles: usize },
}
