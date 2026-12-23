use std::fmt;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::services::connection_url::{redact_url_credentials, split_url_password};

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
    /// Whether the driver can encrypt traffic. The UI warns before using remote hosts if not.
    pub supports_tls: bool,
    pub identifier_quote: char,
    pub connection_mode: ConnectionMode,
}

/// User-defined connection configuration.
#[derive(Clone, Serialize, Deserialize)]
pub struct ConnectionConfig {
    pub id: Uuid,
    pub name: String,
    pub engine: EngineKind,
    pub host: Option<String>,
    pub port: Option<u16>,
    /// Database name (or file path / `:memory:` for SQLite).
    pub database: String,
    pub username: Option<String>,
    /// Only lives in memory: never serialized and masked in `Debug` output.
    #[serde(skip_serializing, default)]
    pub password: Option<String>,
    /// Optional raw connection URL (overrides host, port, database and user when provided).
    /// Its password, if any, belongs in `password`: see `move_url_password_to_secret`.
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

impl fmt::Debug for ConnectionConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConnectionConfig")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("engine", &self.engine)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("database", &self.database)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "***"))
            .field("url", &self.url.as_deref().map(redact_url_credentials))
            .field("read_only", &self.read_only)
            .finish_non_exhaustive()
    }
}

impl ConnectionConfig {
    /// Moves a password embedded in `url` to the `password` field, so that persisting the
    /// configuration can never write it to disk. Returns whether anything changed.
    pub fn move_url_password_to_secret(&mut self) -> bool {
        let Some((clean, Some(password))) = self.url.as_deref().map(split_url_password) else {
            return false;
        };
        self.url = Some(clean);
        self.password = Some(password);
        true
    }

    /// Host the connection will actually reach, whether it comes from the fields or the URL.
    pub fn effective_host(&self) -> Option<String> {
        let url = self.url.as_deref().map(str::trim).filter(|u| !u.is_empty());
        let Some(url) = url else {
            return self.host.clone();
        };
        match url.split_once("://") {
            Some((_, rest)) => {
                let authority = rest.split(['/', '?']).next().unwrap_or_default();
                let host_port = authority.rsplit('@').next().unwrap_or_default();
                let host = match host_port.strip_prefix('[') {
                    Some(v6) => v6.split(']').next().unwrap_or_default(),
                    None => host_port.split(':').next().unwrap_or_default(),
                };
                Some(host.to_string())
            }
            None => url
                .split_whitespace()
                .find_map(|kv| kv.strip_prefix("host="))
                .map(|h| h.trim_matches('\'').to_string()),
        }
        .filter(|h| !h.is_empty())
    }

    /// True when traffic never leaves this machine.
    pub fn is_local(&self) -> bool {
        match self.effective_host().as_deref().map(str::trim) {
            None | Some("") => true,
            Some(host) if host.starts_with('/') => true,
            Some(host) => {
                host.eq_ignore_ascii_case("localhost")
                    || host
                        .parse::<std::net::IpAddr>()
                        .is_ok_and(|ip| ip.is_loopback())
            }
        }
    }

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

#[cfg(test)]
mod tests {
    use super::*;

    fn with_url(url: &str) -> ConnectionConfig {
        let mut cfg = ConnectionConfig::postgres("x", "localhost", 5432, "db", "u", None);
        cfg.url = Some(url.to_string());
        cfg
    }

    #[test]
    fn debug_and_serialization_never_expose_the_password() {
        let mut cfg = with_url("postgres://u:url-secret@db/app");
        cfg.password = Some("field-secret".to_string());
        assert!(!format!("{cfg:?}").contains("secret"));

        cfg.move_url_password_to_secret();
        assert_eq!(cfg.password.as_deref(), Some("url-secret"));
        assert!(!serde_json::to_string(&cfg).unwrap().contains("secret"));
    }

    #[test]
    fn locality_follows_the_url_when_present() {
        assert!(ConnectionConfig::postgres("x", "127.0.0.1", 1, "d", "u", None).is_local());
        assert!(!ConnectionConfig::postgres("x", "db.internal", 1, "d", "u", None).is_local());
        assert!(!with_url("postgres://u@db.internal:5432/app").is_local());
        assert!(with_url("postgres://u@[::1]:5432/app").is_local());
        assert!(!with_url("host=10.0.0.5 user=u").is_local());
    }
}
