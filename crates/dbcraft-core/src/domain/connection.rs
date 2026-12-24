use std::fmt;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::domain::ssh::SshConfig;
use crate::domain::transport::TlsMode;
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
    /// Encryption chosen by the user. `None` leaves it to `required_tls`.
    #[serde(default)]
    pub tls: Option<TlsMode>,
    /// SSH server to go through. `host` and `url` are then resolved by that server.
    #[serde(default)]
    pub ssh: Option<SshConfig>,
    /// SSH password or key passphrase. Like `password`, it only lives in memory.
    #[serde(skip_serializing, default)]
    pub ssh_secret: Option<String>,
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
            .field("tls", &self.tls)
            .field("ssh", &self.ssh)
            .field("ssh_secret", &self.ssh_secret.as_ref().map(|_| "***"))
            .finish_non_exhaustive()
    }
}

impl ConnectionConfig {
    /// Removes every secret, for the copies that are shown or kept around.
    pub fn forget_secrets(&mut self) {
        self.password = None;
        self.ssh_secret = None;
    }

    /// Whether both lead to the same database. `localhost` is another computer at the other end
    /// of a tunnel, so the SSH server counts too. How the user logs in does not, nor does a
    /// password in the URL: moving it to the vault leaves the database where it was.
    pub fn same_destination(&self, other: &Self) -> bool {
        let ssh_server = |c: &Self| {
            let ssh = c.ssh.as_ref()?;
            Some((ssh.host.trim().to_lowercase(), ssh.port))
        };
        let url = |c: &Self| c.url.as_deref().map(|url| split_url_password(url).0);
        self.engine == other.engine
            && self.host == other.host
            && self.port == other.port
            && self.database == other.database
            && url(self) == url(other)
            && ssh_server(self) == ssh_server(other)
    }

    /// Whether the secrets of one are for the other: same way, same users and same protection.
    pub fn connects_like(&self, other: &Self) -> bool {
        self.same_destination(other)
            && self.username == other.username
            && self.tls == other.tls
            && self.ssh == other.ssh
    }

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
            tls: None,
            ssh: None,
            ssh_secret: None,
        }
    }

    pub fn sqlite_memory(name: impl Into<String>) -> Self {
        Self::sqlite_file(name, ":memory:")
    }

    /// Its data only exists inside the process that opened it: another one would see an empty
    /// database.
    pub fn is_in_memory(&self) -> bool {
        self.engine == EngineKind::Sqlite && self.database.trim() == ":memory:"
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
            tls: None,
            ssh: None,
            ssh_secret: None,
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
    use crate::domain::SshAuthMethod;

    fn with_url(url: &str) -> ConnectionConfig {
        let mut cfg = ConnectionConfig::postgres("x", "localhost", 5432, "db", "u", None);
        cfg.url = Some(url.to_string());
        cfg
    }

    #[test]
    fn debug_and_serialization_never_expose_the_password() {
        let mut cfg = with_url("postgres://u:url-hunter2@db/app");
        cfg.password = Some("field-hunter2".to_string());
        cfg.ssh_secret = Some("ssh-hunter2".to_string());
        assert!(!format!("{cfg:?}").contains("hunter2"));

        cfg.move_url_password_to_secret();
        assert_eq!(cfg.password.as_deref(), Some("url-hunter2"));
        assert!(!serde_json::to_string(&cfg).unwrap().contains("hunter2"));
    }

    #[test]
    fn the_same_address_through_another_ssh_server_is_another_database() {
        let direct = ConnectionConfig::postgres("pg", "localhost", 5432, "app", "ana", None);
        let through = |host: &str, port, auth| {
            let mut config = direct.clone();
            config.ssh = Some(SshConfig {
                host: host.to_string(),
                port,
                username: "ana".to_string(),
                auth,
            });
            config
        };
        let bastion = through("bastion", 22, SshAuthMethod::Agent);
        assert!(direct.same_destination(&direct));
        assert!(!direct.same_destination(&bastion) && !bastion.same_destination(&direct));
        assert!(!bastion.same_destination(&through("otro", 22, SshAuthMethod::Agent)));
        assert!(!bastion.same_destination(&through("bastion", 2222, SshAuthMethod::Agent)));
        assert!(bastion.same_destination(&through("Bastion", 22, SshAuthMethod::Password)));

        let mut other = direct.clone();
        other.database = "otra".to_string();
        assert!(!direct.same_destination(&other));
    }

    #[test]
    fn moving_the_password_out_of_the_url_keeps_the_destination() {
        let old = with_url("postgres://ana:clave@db/app");
        let mut moved = old.clone();
        assert!(moved.move_url_password_to_secret());
        assert!(old.same_destination(&moved) && moved.same_destination(&old));
        assert!(!moved.same_destination(&with_url("postgres://ana:clave@otro/app")));
    }
}
