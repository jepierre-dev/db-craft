//! What AI agents may do with each saved connection. Everything is off until the user decides
//! otherwise, and a missing or unreadable permission always means no access.
use std::collections::HashMap;

use chrono::Utc;
use dbcraft_core::{AgentAccess, AgentGrant, ConnectionConfig};
use rusqlite::{params, OptionalExtension};
use uuid::Uuid;

use crate::error::StorageError;
use crate::store::AppStore;

const ENABLED_KEY: &str = "agents.enabled";

/// The triggers live in the database so that they also cover changes made by a version of the
/// app that knows nothing about agents. Confirming one production database must not open another
/// one, so pointing the connection somewhere else withdraws the confirmation too.
const TABLES: &str = r#"
    CREATE TABLE IF NOT EXISTS agent_access (
        connection_id TEXT PRIMARY KEY,
        level TEXT NOT NULL,
        production_read_confirmed INTEGER NOT NULL DEFAULT 0,
        updated_at TEXT NOT NULL
    );

    CREATE TRIGGER IF NOT EXISTS agent_access_forget_confirmation
    AFTER UPDATE ON connections
    WHEN OLD.color_tag IS NOT NEW.color_tag
        OR OLD.engine IS NOT NEW.engine
        OR OLD.host IS NOT NEW.host
        OR OLD.port IS NOT NEW.port
        OR OLD.database_name IS NOT NEW.database_name
        OR OLD.url IS NOT NEW.url
    BEGIN
        UPDATE agent_access SET production_read_confirmed = 0 WHERE connection_id = NEW.id;
    END;

    CREATE TRIGGER IF NOT EXISTS agent_access_forget_confirmation_of_tunnel
    AFTER UPDATE ON connections
    WHEN OLD.ssh_config IS NOT NEW.ssh_config
    BEGIN
        UPDATE agent_access SET production_read_confirmed = 0 WHERE connection_id = NEW.id;
    END;

    CREATE TRIGGER IF NOT EXISTS agent_access_forget_confirmation_of_target
    AFTER UPDATE ON connections
    WHEN OLD.tunnel_target IS NOT NEW.tunnel_target
    BEGIN
        UPDATE agent_access SET production_read_confirmed = 0 WHERE connection_id = NEW.id;
    END;

    -- Another user of the database can see other rows.
    CREATE TRIGGER IF NOT EXISTS agent_access_forget_confirmation_of_user
    AFTER UPDATE ON connections
    WHEN OLD.username IS NOT NEW.username
    BEGIN
        UPDATE agent_access SET production_read_confirmed = 0 WHERE connection_id = NEW.id;
    END;

    CREATE TRIGGER IF NOT EXISTS agent_access_forget_connection
    AFTER DELETE ON connections
    BEGIN
        DELETE FROM agent_access WHERE connection_id = OLD.id;
    END;
"#;

impl AppStore {
    pub(crate) fn init_agent_tables(&self) -> Result<(), StorageError> {
        self.conn.execute_batch(TABLES)?;
        self.conn
            .execute_batch(crate::agent_activity::ACTIVITY_TABLE)?;
        Ok(())
    }

    /// The general switch. While it is off no agent can do anything, whatever each connection says.
    pub fn agents_enabled(&self) -> Result<bool, StorageError> {
        Ok(self.get_setting(ENABLED_KEY)?.as_deref() == Some("1"))
    }

    pub fn set_agents_enabled(&self, enabled: bool) -> Result<(), StorageError> {
        self.set_setting(ENABLED_KEY, if enabled { "1" } else { "0" })
    }

    /// The decision as stored. Use `AgentGrant::effective` to know what it allows.
    pub fn agent_grant(&self, connection_id: Uuid) -> Result<AgentGrant, StorageError> {
        let row = self
            .conn
            .query_row(
                "SELECT level, production_read_confirmed FROM agent_access
                 WHERE connection_id = ?1",
                params![connection_id.to_string()],
                |row| Ok(to_grant(&row.get::<_, String>(0)?, row.get(1)?)),
            )
            .optional()?;
        Ok(row.unwrap_or_default())
    }

    /// Changes the level. Production connections keep needing `confirm_production_read` to go
    /// beyond the schema.
    pub fn set_agent_access(
        &self,
        connection_id: Uuid,
        level: AgentAccess,
    ) -> Result<(), StorageError> {
        // A confirmation belongs to the reading permission it was given with.
        self.conn.execute(
            "INSERT INTO agent_access (connection_id, level, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(connection_id) DO UPDATE SET
                level = excluded.level,
                production_read_confirmed =
                    production_read_confirmed AND excluded.level = 'read',
                updated_at = excluded.updated_at",
            params![
                connection_id.to_string(),
                level.as_str(),
                Utc::now().to_rfc3339()
            ],
        )?;
        Ok(())
    }

    /// Lets agents read rows of a production connection, once the user accepted it knowingly.
    /// Returns `false`, changing nothing, if it is not the production of the question any more.
    pub fn allow_production_read(&self, connection_id: Uuid) -> Result<bool, StorageError> {
        // One transaction, so nothing can read rows between the permission and its check.
        let tx = self.conn.unchecked_transaction()?;
        self.set_agent_access(connection_id, AgentAccess::Read)?;
        let confirmed = self.confirm_production_read(connection_id)?;
        if confirmed {
            tx.commit()?;
        }
        Ok(confirmed)
    }

    /// Records that the user accepted, knowingly, that agents read rows of this production
    /// connection. Returns `false`, changing nothing, unless it is production with `Read`.
    pub fn confirm_production_read(&self, connection_id: Uuid) -> Result<bool, StorageError> {
        let is_production = self
            .list_connections()?
            .iter()
            .any(|c| c.id == connection_id && c.is_production());
        if !is_production {
            return Ok(false);
        }
        let changed = self.conn.execute(
            "UPDATE agent_access SET production_read_confirmed = 1, updated_at = ?2
             WHERE connection_id = ?1 AND level = 'read'",
            params![connection_id.to_string(), Utc::now().to_rfc3339()],
        )?;
        Ok(changed > 0)
    }

    /// Connections an agent can use at this moment, with what it may do. Empty while the general
    /// switch is off. Passwords are not loaded.
    pub fn connections_for_agents(
        &self,
    ) -> Result<Vec<(ConnectionConfig, AgentAccess)>, StorageError> {
        // One transaction, so a change made meanwhile by the app is seen whole or not at all.
        let tx = self.conn.unchecked_transaction()?;
        if !self.agents_enabled()? {
            return Ok(Vec::new());
        }
        let grants = self.agent_grants()?;
        let connections = self.list_connections()?;
        tx.finish()?;
        Ok(connections
            .into_iter()
            // The server would open an empty database with the same name.
            .filter(|config| !config.is_in_memory())
            .filter_map(|config| {
                let grant = grants.get(&config.id).copied().unwrap_or_default();
                let access = grant.effective(config.is_production());
                (access != AgentAccess::None).then_some((config, access))
            })
            .collect())
    }

    /// Every stored decision, to show them all without one query per connection.
    pub fn agent_grants(&self) -> Result<HashMap<Uuid, AgentGrant>, StorageError> {
        let mut stmt = self
            .conn
            .prepare("SELECT connection_id, level, production_read_confirmed FROM agent_access")?;
        let rows = stmt.query_map([], |row| {
            let id: String = row.get(0)?;
            Ok((id, to_grant(&row.get::<_, String>(1)?, row.get(2)?)))
        })?;
        let mut grants = HashMap::new();
        for row in rows {
            let (id, grant) = row?;
            if let Ok(id) = Uuid::parse_str(&id) {
                grants.insert(id, grant);
            }
        }
        Ok(grants)
    }
}

fn to_grant(level: &str, confirmed: bool) -> AgentGrant {
    AgentGrant {
        level: AgentAccess::parse(level).unwrap_or_default(),
        production_read_confirmed: confirmed,
    }
}

#[cfg(test)]
mod tests {
    use dbcraft_core::{SshAuthMethod, SshConfig};

    use super::*;

    fn store_with(tag: &str) -> (AppStore, ConnectionConfig) {
        let store = AppStore::open_in_memory().unwrap();
        let mut cfg = ConnectionConfig::sqlite_file("ventas", "ventas.db");
        cfg.color_tag = Some(tag.to_string());
        store.save_connection(&cfg).unwrap();
        store.set_agents_enabled(true).unwrap();
        (store, cfg)
    }

    fn access(store: &AppStore) -> Option<AgentAccess> {
        let all = store.connections_for_agents().unwrap();
        all.first().map(|(_, access)| *access)
    }

    #[test]
    fn everything_starts_off() {
        let store = AppStore::open_in_memory().unwrap();
        assert!(!store.agents_enabled().unwrap());
        let cfg = ConnectionConfig::sqlite_file("a", "a.db");
        store.save_connection(&cfg).unwrap();
        assert_eq!(store.agent_grant(cfg.id).unwrap(), AgentGrant::default());
        store.set_agents_enabled(true).unwrap();
        assert_eq!(access(&store), None);
    }

    #[test]
    fn the_general_switch_wins_over_every_connection() {
        let (store, cfg) = store_with("dev");
        store.set_agent_access(cfg.id, AgentAccess::Read).unwrap();
        assert_eq!(access(&store), Some(AgentAccess::Read));
        store.set_agents_enabled(false).unwrap();
        assert_eq!(access(&store), None);
    }

    #[test]
    fn becoming_production_never_inherits_a_confirmation() {
        let (store, mut cfg) = store_with("dev");
        store.set_agent_access(cfg.id, AgentAccess::Read).unwrap();
        // It cannot be given in advance.
        assert!(!store.confirm_production_read(cfg.id).unwrap());

        cfg.color_tag = Some("prod".to_string());
        store.save_connection(&cfg).unwrap();
        assert_eq!(access(&store), Some(AgentAccess::Schema));
        assert!(store.confirm_production_read(cfg.id).unwrap());
        assert_eq!(access(&store), Some(AgentAccess::Read));

        // Leaving production and coming back asks again.
        cfg.color_tag = Some("dev".to_string());
        store.save_connection(&cfg).unwrap();
        cfg.color_tag = Some("prod".to_string());
        store.save_connection(&cfg).unwrap();
        assert_eq!(access(&store), Some(AgentAccess::Schema));
    }

    #[test]
    fn a_confirmation_does_not_follow_the_connection_to_another_database() {
        let (store, mut cfg) = store_with("prod");
        store.set_agent_access(cfg.id, AgentAccess::Read).unwrap();
        assert!(store.confirm_production_read(cfg.id).unwrap());
        // Changes that keep the same database do not ask again.
        cfg.name = "ventas (principal)".to_string();
        store.save_connection(&cfg).unwrap();
        assert_eq!(access(&store), Some(AgentAccess::Read));

        cfg.database = "nominas.db".to_string();
        store.save_connection(&cfg).unwrap();
        assert_eq!(access(&store), Some(AgentAccess::Schema));

        // The same address at the other end of a tunnel is another computer.
        assert!(store.confirm_production_read(cfg.id).unwrap());
        cfg.ssh = Some(SshConfig {
            host: "bastion".to_string(),
            port: 22,
            username: "ana".to_string(),
            auth: SshAuthMethod::Agent,
        });
        store.save_connection(&cfg).unwrap();
        assert_eq!(access(&store), Some(AgentAccess::Schema));
        assert!(store.confirm_production_read(cfg.id).unwrap());
        store.save_connection(&cfg).unwrap();
        assert_eq!(access(&store), Some(AgentAccess::Read));
        cfg.ssh.as_mut().unwrap().port = 2222;
        store.save_connection(&cfg).unwrap();
        assert_eq!(access(&store), Some(AgentAccess::Schema));
    }

    #[test]
    fn a_confirmation_does_not_follow_the_connection_to_another_user() {
        let store = AppStore::open_in_memory().unwrap();
        let mut cfg = ConnectionConfig::postgres("pg", "db", 5432, "app", "lectura", None);
        cfg.color_tag = Some("prod".to_string());
        store.save_connection(&cfg).unwrap();
        store.set_agents_enabled(true).unwrap();
        assert!(store.allow_production_read(cfg.id).unwrap());
        store.save_connection(&cfg).unwrap();
        assert_eq!(access(&store), Some(AgentAccess::Read));

        for username in [Some("admin".to_string()), None] {
            cfg.username = username;
            store.save_connection(&cfg).unwrap();
            assert_eq!(access(&store), Some(AgentAccess::Schema));
            assert!(store.confirm_production_read(cfg.id).unwrap());
        }
        // The other side of a tunnel is kept apart, so it is watched apart.
        cfg.ssh = Some(SshConfig {
            host: "bastion".to_string(),
            port: 22,
            username: "ana".to_string(),
            auth: SshAuthMethod::Agent,
        });
        store.save_connection(&cfg).unwrap();
        assert!(store.confirm_production_read(cfg.id).unwrap());
        cfg.host = Some("otra".to_string());
        store.save_connection(&cfg).unwrap();
        assert_eq!(access(&store), Some(AgentAccess::Schema));
    }

    #[test]
    fn lowering_the_level_or_deleting_the_connection_forgets_the_confirmation() {
        let (store, cfg) = store_with("prod");
        store.set_agent_access(cfg.id, AgentAccess::Schema).unwrap();
        assert!(!store.confirm_production_read(cfg.id).unwrap());
        store.set_agent_access(cfg.id, AgentAccess::Read).unwrap();
        assert!(store.confirm_production_read(cfg.id).unwrap());
        store.set_agent_access(cfg.id, AgentAccess::Schema).unwrap();
        store.set_agent_access(cfg.id, AgentAccess::Read).unwrap();
        assert_eq!(access(&store), Some(AgentAccess::Schema));

        store.delete_connection(cfg.id).unwrap();
        store.save_connection(&cfg).unwrap();
        assert_eq!(access(&store), None);
    }

    #[test]
    fn accepting_production_changes_everything_or_nothing() {
        let (store, mut cfg) = store_with("prod");
        assert!(store.allow_production_read(cfg.id).unwrap());
        assert_eq!(access(&store), Some(AgentAccess::Read));

        cfg.color_tag = Some("dev".to_string());
        store.save_connection(&cfg).unwrap();
        for level in [AgentAccess::None, AgentAccess::Schema] {
            store.set_agent_access(cfg.id, level).unwrap();
            assert!(!store.allow_production_read(cfg.id).unwrap());
            assert_eq!(store.agent_grant(cfg.id).unwrap().level, level);
        }
        assert!(!store.allow_production_read(Uuid::new_v4()).unwrap());
    }

    #[test]
    fn a_database_in_memory_is_never_offered() {
        let (store, mut cfg) = store_with("dev");
        store.set_agent_access(cfg.id, AgentAccess::Read).unwrap();
        cfg.database = " :memory: ".to_string();
        store.save_connection(&cfg).unwrap();
        assert_eq!(access(&store), None);
    }

    #[test]
    fn an_unknown_level_means_no_access() {
        let (store, cfg) = store_with("dev");
        store.set_agent_access(cfg.id, AgentAccess::Read).unwrap();
        store
            .conn
            .execute("UPDATE agent_access SET level = 'write'", [])
            .unwrap();
        assert_eq!(access(&store), None);
    }
}
