use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::domain::{ConnectionConfig, EngineKind, SshConfig, TlsMode};
use crate::services::connection_url::split_url_password;

/// Everything about a connection that the user has in front when approving a change. It has to be
/// the same when the change runs: if anything differs, the approval was for something else.
///
/// It is stricter than `ConnectionConfig::same_destination`, which ignores who connects and the
/// environment. It has no secrets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WriteTarget {
    pub connection_id: Uuid,
    /// What the user knows it by.
    pub name: String,
    pub engine: EngineKind,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub database: String,
    pub username: Option<String>,
    /// Without its password.
    pub url: Option<String>,
    pub tls: Option<TlsMode>,
    pub ssh: Option<SshConfig>,
    pub environment: Option<String>,
    pub read_only: bool,
}

impl WriteTarget {
    pub fn of(config: &ConnectionConfig) -> Self {
        // Without `..`, so that whoever adds a field has to decide whether it counts.
        let ConnectionConfig {
            id,
            name,
            engine,
            host,
            port,
            database,
            username,
            password: _,
            url,
            read_only,
            group: _,
            color_tag,
            tls,
            ssh,
            ssh_secret: _,
        } = config;
        Self {
            connection_id: *id,
            name: name.clone(),
            engine: *engine,
            host: host.clone(),
            port: *port,
            database: database.clone(),
            username: username.clone(),
            url: url.as_deref().map(|url| split_url_password(url).0),
            tls: *tls,
            ssh: ssh.clone(),
            environment: color_tag.clone(),
            read_only: *read_only,
        }
    }
}

impl WriteTarget {
    /// Protection the connection would have. See `ConnectionConfig::required_tls`.
    pub fn required_tls(&self) -> Option<TlsMode> {
        let host = self.host.as_deref().unwrap_or_default();
        let mut config = ConnectionConfig::postgres("", host, 0, "", "", None);
        config.url = self.url.clone();
        config.tls = self.tls;
        config.required_tls()
    }
}

/// Why agents may not write in a connection, whatever its permission says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum WriteRefusal {
    #[error("la conexión está marcada como producción")]
    Production,
    #[error("la conexión es de solo lectura")]
    ReadOnly,
    #[error("la base de datos solo existe en la memoria de DB Craft")]
    InMemory,
    /// It could be a production nobody has marked.
    #[error("la conexión no tiene un entorno marcado")]
    NoEnvironment,
}

impl ConnectionConfig {
    pub fn refuses_agent_writes(&self) -> Option<WriteRefusal> {
        let environment = self.color_tag.as_deref().unwrap_or_default().trim();
        if self.is_production() {
            Some(WriteRefusal::Production)
        } else if self.read_only {
            Some(WriteRefusal::ReadOnly)
        } else if self.is_in_memory() {
            Some(WriteRefusal::InMemory)
        } else if environment.is_empty() {
            Some(WriteRefusal::NoEnvironment)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::SshAuthMethod;

    fn staging() -> ConnectionConfig {
        let mut config = ConnectionConfig::postgres("ventas", "db", 5432, "app", "ana", None);
        config.color_tag = Some("staging".to_string());
        config.url = Some("postgres://ana@db/app".to_string());
        config.ssh = Some(SshConfig {
            host: "bastion".to_string(),
            port: 22,
            username: "ana".to_string(),
            auth: SshAuthMethod::Agent,
        });
        config
    }

    #[test]
    fn anything_the_user_saw_makes_it_another_target() {
        let changes: [fn(&mut ConnectionConfig); 15] = [
            |c| c.id = Uuid::new_v4(),
            |c| c.name = "otra".to_string(),
            |c| c.engine = EngineKind::Sqlite,
            |c| c.host = Some("otro".to_string()),
            |c| c.port = Some(5433),
            |c| c.database = "otra".to_string(),
            |c| c.username = Some("admin".to_string()),
            |c| c.url = Some("postgres://admin@db/app".to_string()),
            |c| c.tls = Some(TlsMode::Disable),
            |c| c.ssh = None,
            |c| c.ssh.as_mut().unwrap().host = "otro".to_string(),
            |c| c.ssh.as_mut().unwrap().username = "otro".to_string(),
            |c| c.ssh.as_mut().unwrap().auth = SshAuthMethod::Password,
            |c| c.color_tag = Some("dev".to_string()),
            |c| c.read_only = true,
        ];
        let shown = WriteTarget::of(&staging());
        for (i, change) in changes.iter().enumerate() {
            let mut config = staging();
            config.id = shown.connection_id;
            assert_eq!(WriteTarget::of(&config), shown);
            change(&mut config);
            assert_ne!(WriteTarget::of(&config), shown, "change {i}");
        }
    }

    #[test]
    fn secrets_and_folders_neither_count_nor_appear() {
        let mut config = staging();
        let shown = WriteTarget::of(&config);
        config.password = Some("hunter2".to_string());
        config.ssh_secret = Some("hunter2".to_string());
        config.url = Some("postgres://ana:hunter2@db/app".to_string());
        config.group = Some("Clientes".to_string());
        let target = WriteTarget::of(&config);
        assert_eq!(target, shown);
        assert!(!format!("{target:?}").contains("hunter2"));

        let sent = serde_json::to_string(&target).unwrap();
        assert!(!sent.contains("hunter2"));
        assert_eq!(serde_json::from_str::<WriteTarget>(&sent).unwrap(), target);
    }

    #[test]
    fn some_connections_never_admit_writes() {
        let mut config = staging();
        assert_eq!(config.refuses_agent_writes(), None);
        for tag in [None, Some(" ".to_string())] {
            config.color_tag = tag;
            let refusal = config.refuses_agent_writes();
            assert_eq!(refusal, Some(WriteRefusal::NoEnvironment));
        }
        config.read_only = true;
        assert_eq!(config.refuses_agent_writes(), Some(WriteRefusal::ReadOnly));
        config.color_tag = Some("Production".to_string());
        assert_eq!(
            config.refuses_agent_writes(),
            Some(WriteRefusal::Production)
        );
        assert_eq!(
            ConnectionConfig::sqlite_memory("x").refuses_agent_writes(),
            Some(WriteRefusal::InMemory)
        );
    }
}
