use std::fmt;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Supported database engines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EngineKind {
    Postgres,
    Sqlite,
}

impl EngineKind {
    pub fn display_name(self) -> &'static str {
        match self {
            EngineKind::Postgres => "PostgreSQL",
            EngineKind::Sqlite => "SQLite",
        }
    }

    pub fn all() -> &'static [EngineKind] {
        &[EngineKind::Postgres, EngineKind::Sqlite]
    }
}

impl fmt::Display for EngineKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.display_name())
    }
}

/// How the UI should collect connection parameters for an engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConnectionMode {
    Network { default_port: u16 },
    LocalFile { extensions: Vec<String> },
}

/// Feature flags and behavioral metadata exposed by each driver so the UI stays engine-agnostic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineCapabilities {
    pub supports_schemas: bool,
    pub supports_catalogs: bool,
    pub supports_transactions: bool,
    pub supports_server_cancel: bool,
    pub supports_explain: bool,
    pub identifier_quote: char,
    pub connection_mode: ConnectionMode,
}

/// User-defined connection configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectionConfig {
    pub id: Uuid,
    pub name: String,
    pub engine: EngineKind,
    pub host: Option<String>,
    pub port: Option<u16>,
    /// Database name (or file path / `:memory:` for SQLite).
    pub database: String,
    pub username: Option<String>,
    pub password: Option<String>,
    /// Optional raw connection URL (overrides individual fields when provided).
    pub url: Option<String>,
    /// Open in read-only mode when supported.
    pub read_only: bool,
    /// Optional folder/group name for organizing connections in the explorer (e.g. "Producción").
    #[serde(default)]
    pub group: Option<String>,
    /// Optional environment color tag ("prod", "staging", "dev", "local").
    #[serde(default)]
    pub color_tag: Option<String>,
}

impl ConnectionConfig {
    pub fn sqlite_file(name: impl Into<String>, path: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            engine: EngineKind::Sqlite,
            host: None,
            port: None,
            database: path.into(),
            username: None,
            password: None,
            url: None,
            read_only: false,
            group: Some("Local".to_string()),
            color_tag: Some("local".to_string()),
        }
    }

    pub fn sqlite_memory(name: impl Into<String>) -> Self {
        Self::sqlite_file(name, ":memory:")
    }

    pub fn postgres(
        name: impl Into<String>,
        host: impl Into<String>,
        port: u16,
        database: impl Into<String>,
        username: impl Into<String>,
        password: Option<String>,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            engine: EngineKind::Postgres,
            host: Some(host.into()),
            port: Some(port),
            database: database.into(),
            username: Some(username.into()),
            password,
            url: None,
            read_only: false,
            group: None,
            color_tag: None,
        }
    }
}

/// Basic metadata returned after connecting to a database server/file.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerInfo {
    pub engine: EngineKind,
    pub version: String,
    pub database: String,
}

/// Transaction state of a pinned database session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TxState {
    Idle,
    InTransaction,
    FailedTransaction,
}
