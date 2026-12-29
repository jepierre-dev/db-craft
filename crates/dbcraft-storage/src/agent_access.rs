//! What AI agents may do with each saved connection. Everything is off until the user decides
//! otherwise, and a missing or unreadable permission always means no access.
use std::collections::HashMap;

use chrono::Utc;
use dbcraft_core::{AgentAccess, AgentGrant, ConnectionConfig, WriteTarget};
use rusqlite::{params, OptionalExtension, Transaction, TransactionBehavior};
use uuid::Uuid;

use crate::error::StorageError;
use crate::store::AppStore;

const ENABLED_KEY: &str = "agents.enabled";

/// The triggers live in the database so that they also cover changes made by a version of the
/// app that knows nothing about agents. Confirming one production database must not open another
/// one, so pointing the connection somewhere else withdraws the confirmation too.
///
/// `CREATE TRIGGER IF NOT EXISTS` does not replace one of an earlier version: a change needs
/// another name.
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

    -- The permission to write is for what the user had in front when giving it, and it does not
    -- come back on its own. Any column of `WriteTarget`, except the name, has to be here.
    CREATE TRIGGER IF NOT EXISTS agent_access_lower_write
    AFTER UPDATE ON connections
    WHEN OLD.engine IS NOT NEW.engine
        OR OLD.host IS NOT NEW.host
        OR OLD.port IS NOT NEW.port
        OR OLD.database_name IS NOT NEW.database_name
        OR OLD.url IS NOT NEW.url
        OR OLD.username IS NOT NEW.username
        OR OLD.tls_mode IS NOT NEW.tls_mode
        OR OLD.ssh_config IS NOT NEW.ssh_config
        OR OLD.tunnel_target IS NOT NEW.tunnel_target
        OR OLD.color_tag IS NOT NEW.color_tag
        OR OLD.read_only IS NOT NEW.read_only
    BEGIN
        UPDATE agent_access SET level = 'read', production_read_confirmed = 0
        WHERE connection_id = NEW.id AND level = 'write';
    END;

    CREATE TRIGGER IF NOT EXISTS agent_access_forget_connection
    AFTER DELETE ON connections
    BEGIN
        DELETE FROM agent_access WHERE connection_id = OLD.id;
    END;
"#;

/// What became of a permission that the user gave over what was on screen.
#[must_use]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GrantAnswer {
    Done,
    /// Nothing was given: the connection is another one, or it does not admit it any more.
    ConnectionChanged,
    /// Nothing was given: its level is not the one that was shown.
    LevelChanged,
}

impl AppStore {
    pub(crate) fn init_agent_tables(&self) -> Result<(), StorageError> {
        self.conn.execute_batch(TABLES)?;
        crate::agent_activity::init_activity_table(&self.conn)
    }

    /// The general switch. While it is off no agent can do anything, whatever each connection says.
    pub fn agents_enabled(&self) -> Result<bool, StorageError> {
        Ok(self.get_setting(ENABLED_KEY)?.as_deref() == Some("1"))
    }

    pub fn set_agents_enabled(&self, enabled: bool) -> Result<(), StorageError> {
        self.set_setting(ENABLED_KEY, if enabled { "1" } else { "0" })
    }

    /// The decision as stored. Use `AgentGrant::access_to` to know what it allows.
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
    /// beyond the schema. `Write` fails, changing nothing, where agents may not write: to answer
    /// a question of the user use `allow_agent_writes`.
    pub fn set_agent_access(
        &self,
        connection_id: Uuid,
        level: AgentAccess,
    ) -> Result<(), StorageError> {
        if level < AgentAccess::Write {
            return self.store_agent_access(connection_id, level);
        }
        // One transaction, so the connection cannot change between the check and the permission. It
        // takes the write lock first: SQLite does not wait for others in one that has already read.
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let config = self.connection_for_agents(connection_id)?;
        let config = config.ok_or(StorageError::ConnectionChanged)?;
        if let Some(refusal) = config.refuses_agent_writes() {
            return Err(StorageError::WritesRefused(refusal));
        }
        self.store_agent_access(connection_id, level)?;
        tx.commit()?;
        Ok(())
    }

    /// What the user chose where the panel said that the level was `level_shown`. Choosing less
    /// never ends in more than there is now; choosing more needs all to be as it was shown.
    pub fn change_agent_access(
        &self,
        shown: &WriteTarget,
        level_shown: AgentAccess,
        level: AgentAccess,
    ) -> Result<GrantAnswer, StorageError> {
        if level <= level_shown {
            self.lower_agent_access(shown.connection_id, level)?;
            return Ok(GrantAnswer::Done);
        }
        self.grant_as_shown(shown, level_shown, |_| {
            self.store_agent_access(shown.connection_id, level)?;
            Ok(true)
        })
    }

    /// The only way to give more after the user has looked at something: another window may have
    /// changed the connection or taken the permission away since. `give` says whether it could.
    fn grant_as_shown(
        &self,
        shown: &WriteTarget,
        level_shown: AgentAccess,
        give: impl FnOnce(&ConnectionConfig) -> Result<bool, StorageError>,
    ) -> Result<GrantAnswer, StorageError> {
        // It takes the write lock first, so nobody can change anything after it is read.
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let now = self.connection_for_agents(shown.connection_id)?;
        let Some(config) = now.filter(|config| WriteTarget::of(config) == *shown) else {
            return Ok(GrantAnswer::ConnectionChanged);
        };
        if self.agent_grant(shown.connection_id)?.level != level_shown {
            return Ok(GrantAnswer::LevelChanged);
        }
        if !give(&config)? {
            return Ok(GrantAnswer::ConnectionChanged);
        }
        tx.commit()?;
        Ok(GrantAnswer::Done)
    }

    /// Leaves the level at `most`, or below it if it already was. One statement: whatever another
    /// window does at the same time, this never gives anything.
    pub fn lower_agent_access(
        &self,
        connection_id: Uuid,
        most: AgentAccess,
    ) -> Result<(), StorageError> {
        let above = AgentAccess::ALL.into_iter().filter(|level| *level > most);
        let above: Vec<_> = above.map(|level| format!("'{}'", level.as_str())).collect();
        let sql = format!(
            "UPDATE agent_access SET level = ?2, production_read_confirmed = 0, updated_at = ?3
             WHERE connection_id = ?1 AND level IN ({})",
            above.join(", ")
        );
        let now = Utc::now().to_rfc3339();
        self.conn
            .execute(&sql, params![connection_id.to_string(), most.as_str(), now])?;
        Ok(())
    }

    /// Lets agents propose changes in the connection that was `shown` to the user, once they
    /// accepted it. Nothing changes if it, or the level it had, is not like that any more.
    pub fn allow_agent_writes(
        &self,
        shown: &WriteTarget,
        level_shown: AgentAccess,
    ) -> Result<GrantAnswer, StorageError> {
        self.grant_as_shown(shown, level_shown, |config| {
            if config.refuses_agent_writes().is_some() {
                return Ok(false);
            }
            self.store_agent_access(shown.connection_id, AgentAccess::Write)?;
            Ok(true)
        })
    }

    fn connection_for_agents(&self, id: Uuid) -> Result<Option<ConnectionConfig>, StorageError> {
        Ok(self.list_connections()?.into_iter().find(|c| c.id == id))
    }

    fn store_agent_access(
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

    /// Lets agents read rows of the production connection that was `shown`, once the user accepted
    /// it knowingly. Nothing changes if it, or the level it had, is not like that any more.
    pub fn allow_production_read(
        &self,
        shown: &WriteTarget,
        level_shown: AgentAccess,
    ) -> Result<GrantAnswer, StorageError> {
        self.grant_as_shown(shown, level_shown, |_| {
            self.store_agent_access(shown.connection_id, AgentAccess::Read)?;
            self.confirm_production_read(shown.connection_id)
        })
    }

    /// Records that the user accepted, knowingly, that agents read rows of this production
    /// connection. Returns `false`, changing nothing, unless it is production with `Read`.
    fn confirm_production_read(&self, connection_id: Uuid) -> Result<bool, StorageError> {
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
                let access = grant.access_to(&config);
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

    fn allow_read(store: &AppStore, cfg: &ConnectionConfig) {
        let level = store.agent_grant(cfg.id).unwrap().level;
        let answer = store.allow_production_read(&WriteTarget::of(cfg), level);
        assert_eq!(answer.unwrap(), GrantAnswer::Done);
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
        allow_read(&store, &cfg);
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
        allow_read(&store, &cfg);
        assert_eq!(access(&store), Some(AgentAccess::Read));

        cfg.color_tag = Some("dev".to_string());
        store.save_connection(&cfg).unwrap();
        for level in [AgentAccess::None, AgentAccess::Schema] {
            store.set_agent_access(cfg.id, level).unwrap();
            let answer = store.allow_production_read(&WriteTarget::of(&cfg), level);
            assert_eq!(answer.unwrap(), GrantAnswer::ConnectionChanged);
            assert_eq!(store.agent_grant(cfg.id).unwrap().level, level);
        }
        cfg.id = Uuid::new_v4();
        let answer = store.allow_production_read(&WriteTarget::of(&cfg), AgentAccess::None);
        assert_eq!(answer.unwrap(), GrantAnswer::ConnectionChanged);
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
        store.set_agent_access(cfg.id, AgentAccess::Write).unwrap();
        for damaged in ["'admin'", "'Write'", "'write '", "''", "x'ff'", "3"] {
            let sql = format!("UPDATE agent_access SET level = {damaged}");
            store.conn.execute(&sql, []).unwrap();
            let all = store.connections_for_agents();
            assert!(all.is_err() || all.unwrap().is_empty(), "{damaged}");
        }
    }

    /// PostgreSQL through a tunnel, which uses every column.
    fn store_that_writes() -> (AppStore, ConnectionConfig) {
        let store = AppStore::open_in_memory().unwrap();
        let mut cfg = ConnectionConfig::postgres("pg", "db", 5432, "app", "ana", None);
        cfg.color_tag = Some("dev".to_string());
        cfg.ssh = Some(SshConfig {
            host: "bastion".to_string(),
            port: 22,
            username: "ana".to_string(),
            auth: SshAuthMethod::Agent,
        });
        store.save_connection(&cfg).unwrap();
        store.set_agents_enabled(true).unwrap();
        store.set_agent_access(cfg.id, AgentAccess::Write).unwrap();
        assert_eq!(access(&store), Some(AgentAccess::Write));
        (store, cfg)
    }

    #[test]
    fn writing_is_only_for_what_the_user_saw() {
        let changes: [fn(&mut ConnectionConfig); 13] = [
            |c| c.engine = dbcraft_core::EngineKind::Sqlite,
            |c| c.host = Some("otro".to_string()),
            |c| c.port = Some(5433),
            |c| c.database = "otra".to_string(),
            |c| c.url = Some("postgres://ana@otro/app".to_string()),
            |c| c.username = Some("admin".to_string()),
            |c| c.tls = Some(dbcraft_core::TlsMode::Encrypt),
            |c| c.ssh = None,
            |c| c.ssh.as_mut().unwrap().host = "otro".to_string(),
            |c| c.ssh.as_mut().unwrap().username = "otro".to_string(),
            |c| c.color_tag = Some("staging".to_string()),
            |c| c.color_tag = None,
            |c| c.read_only = true,
        ];
        for (i, change) in changes.iter().enumerate() {
            let (store, cfg) = store_that_writes();
            let mut changed = cfg.clone();
            change(&mut changed);
            assert_ne!(WriteTarget::of(&changed), WriteTarget::of(&cfg));
            store.save_connection(&changed).unwrap();
            assert_eq!(access(&store), Some(AgentAccess::Read), "change {i}");
            // Putting it back does not give it again.
            store.save_connection(&cfg).unwrap();
            assert_eq!(access(&store), Some(AgentAccess::Read), "change {i}");
        }
    }

    #[test]
    fn changes_that_the_permission_does_not_depend_on_keep_it() {
        let (store, mut cfg) = store_that_writes();
        store.save_connection(&cfg).unwrap();
        cfg.name = "ventas".to_string();
        cfg.group = Some("Clientes".to_string());
        cfg.password = Some("otra".to_string());
        store.save_connection(&cfg).unwrap();
        assert_eq!(access(&store), Some(AgentAccess::Write));
        store.set_agents_enabled(false).unwrap();
        assert_eq!(access(&store), None);
    }

    /// Every column of a connection either lowers the permission or is known not to matter.
    #[test]
    fn no_column_is_forgotten() {
        const IRRELEVANT: [&str; 6] = [
            "id",
            "name",
            "has_password",
            "group_name",
            "created_at",
            "updated_at",
        ];
        let (store, cfg) = store_that_writes();
        let mut stmt = store
            .conn
            .prepare("SELECT name FROM pragma_table_info('connections')")
            .unwrap();
        let columns = stmt.query_map([], |row| row.get::<_, String>(0)).unwrap();
        let columns: Vec<_> = columns.map(Result::unwrap).collect();
        assert!(columns.len() > IRRELEVANT.len());
        for column in columns {
            if IRRELEVANT.contains(&column.as_str()) {
                continue;
            }
            let tx = store.conn.unchecked_transaction().unwrap();
            // As an earlier version would do it: with SQL that knows nothing of this.
            let sql = format!("UPDATE connections SET {column} = '7'");
            store.conn.execute(&sql, []).unwrap();
            let level = store.agent_grant(cfg.id).unwrap().level;
            assert_eq!(level, AgentAccess::Read, "{column}");
            tx.rollback().unwrap();
        }
    }

    #[test]
    fn production_never_gets_to_write_nor_inherits_a_confirmation() {
        let (store, mut cfg) = store_that_writes();
        // Neither damaged data does.
        let sql = "UPDATE agent_access SET production_read_confirmed = 1";
        store.conn.execute(sql, []).unwrap();
        cfg.color_tag = Some("prod".to_string());
        store.save_connection(&cfg).unwrap();
        assert_eq!(access(&store), Some(AgentAccess::Schema));

        let sql = "UPDATE agent_access SET level = 'write', production_read_confirmed = 1";
        store.conn.execute(sql, []).unwrap();
        assert_eq!(access(&store), Some(AgentAccess::Schema));
        assert!(!store.confirm_production_read(cfg.id).unwrap());
        assert_eq!(access(&store), Some(AgentAccess::Schema));
    }

    #[test]
    fn writing_is_refused_where_agents_may_not_write() {
        use dbcraft_core::WriteRefusal;
        for (tag, read_only, expected) in [
            (Some("prod"), false, WriteRefusal::Production),
            (Some("dev"), true, WriteRefusal::ReadOnly),
            (None, false, WriteRefusal::NoEnvironment),
        ] {
            let store = AppStore::open_in_memory().unwrap();
            let mut cfg = ConnectionConfig::sqlite_file("a", "a.db");
            cfg.color_tag = tag.map(str::to_string);
            cfg.read_only = read_only;
            store.save_connection(&cfg).unwrap();
            store.set_agent_access(cfg.id, AgentAccess::Schema).unwrap();
            let result = store.set_agent_access(cfg.id, AgentAccess::Write);
            let refused = matches!(result, Err(StorageError::WritesRefused(r)) if r == expected);
            assert!(refused, "{expected}");
            let answer = store.allow_agent_writes(&WriteTarget::of(&cfg), AgentAccess::Schema);
            assert_eq!(answer.unwrap(), GrantAnswer::ConnectionChanged);
            let level = store.agent_grant(cfg.id).unwrap().level;
            assert_eq!(level, AgentAccess::Schema);

            // Nor if it was written by other means.
            let sql = "UPDATE agent_access SET level = 'write'";
            store.conn.execute(sql, []).unwrap();
            store.set_agents_enabled(true).unwrap();
            assert!(access(&store) < Some(AgentAccess::Write));
        }
        let store = AppStore::open_in_memory().unwrap();
        let unknown = store.set_agent_access(Uuid::new_v4(), AgentAccess::Write);
        assert!(matches!(unknown, Err(StorageError::ConnectionChanged)));
    }

    #[test]
    fn taking_the_writing_away_never_gives_anything() {
        use AgentAccess::{None, Read, Schema, Write};
        for (now, expected) in [(None, None), (Schema, Schema), (Read, Read), (Write, Read)] {
            let (store, cfg) = store_with("dev");
            store.set_agent_access(cfg.id, now).unwrap();
            store.lower_agent_access(cfg.id, Read).unwrap();
            assert_eq!(store.agent_grant(cfg.id).unwrap().level, expected);
        }
        // Nor does it create a permission where there was none.
        let (store, cfg) = store_with("dev");
        store.lower_agent_access(cfg.id, Read).unwrap();
        assert!(store.agent_grants().unwrap().is_empty());
    }

    /// The panel shows one level and another window has already left a different one.
    #[test]
    fn a_choice_made_over_an_old_level_gives_nothing_unexpected() {
        for shown in AgentAccess::ALL {
            for now in AgentAccess::ALL {
                for chosen in AgentAccess::ALL
                    .into_iter()
                    .filter(|l| *l < AgentAccess::Write)
                {
                    let (store, cfg) = store_with("dev");
                    store.set_agent_access(cfg.id, now).unwrap();
                    let done = store.change_agent_access(&WriteTarget::of(&cfg), shown, chosen);
                    let done = done.unwrap() == GrantAnswer::Done;
                    let level = store.agent_grant(cfg.id).unwrap().level;
                    let expected = match chosen > shown {
                        true if now == shown => chosen,
                        true => now,
                        false => now.min(chosen),
                    };
                    assert_eq!(level, expected, "{shown:?} {now:?} {chosen:?}");
                    assert_eq!(done, chosen <= shown || now == shown);
                }
            }
        }
    }

    #[test]
    fn accepting_writes_is_for_the_connection_of_the_question() {
        let (store, mut cfg) = store_with("dev");
        let shown = WriteTarget::of(&cfg);
        cfg.name = "otra".to_string();
        store.save_connection(&cfg).unwrap();
        let none = AgentAccess::None;
        let answer = store.allow_agent_writes(&shown, none).unwrap();
        assert_eq!(answer, GrantAnswer::ConnectionChanged);
        assert_eq!(access(&store), None);
        let shown = WriteTarget::of(&cfg);
        let answer = store.allow_agent_writes(&shown, none).unwrap();
        assert_eq!(answer, GrantAnswer::Done);
        assert_eq!(access(&store), Some(AgentAccess::Write));

        store.delete_connection(cfg.id).unwrap();
        let answer = store.allow_agent_writes(&shown, none).unwrap();
        assert_eq!(answer, GrantAnswer::ConnectionChanged);
        store.save_connection(&cfg).unwrap();
        assert_eq!(access(&store), None);
    }

    /// The question is open in one window, and another one changes things.
    #[test]
    fn an_open_question_does_not_give_back_what_another_window_took_away() {
        type Allow = fn(&AppStore, &WriteTarget, AgentAccess) -> Result<GrantAnswer, StorageError>;
        let cases: [(&str, Allow); 3] = [
            ("prod", AppStore::allow_production_read),
            ("dev", AppStore::allow_agent_writes),
            ("dev", |store, shown, level| {
                store.change_agent_access(shown, level, AgentAccess::Read)
            }),
        ];
        for (tag, allow) in cases {
            let dir = std::env::temp_dir().join(format!("dbcraft-grant-{}", Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            let open = || {
                let vault = std::sync::Arc::new(crate::MemorySecretStore::new());
                AppStore::open_at_path(&dir.join("app.sqlite"), vault).unwrap()
            };
            let (one, other) = (open(), open());
            let mut cfg = ConnectionConfig::postgres("a", "uno", 5432, "app", "ana", None);
            cfg.color_tag = Some(tag.to_string());
            one.save_connection(&cfg).unwrap();
            let level = AgentAccess::Schema;
            one.set_agent_access(cfg.id, level).unwrap();
            let shown = WriteTarget::of(&cfg);

            let taken = other.change_agent_access(&shown, level, AgentAccess::None);
            assert_eq!(taken.unwrap(), GrantAnswer::Done);
            let answer = allow(&one, &shown, level).unwrap();
            assert_eq!(answer, GrantAnswer::LevelChanged);
            assert_eq!(one.agent_grant(cfg.id).unwrap(), AgentGrant::default());

            // The same level, but it leads to another server.
            other.set_agent_access(cfg.id, level).unwrap();
            cfg.host = Some("dos".to_string());
            other.save_connection(&cfg).unwrap();
            let answer = allow(&one, &shown, level).unwrap();
            assert_eq!(answer, GrantAnswer::ConnectionChanged);
            assert_eq!(one.agent_grant(cfg.id).unwrap().level, level);

            // Asked again, over what there is now.
            let answer = allow(&one, &WriteTarget::of(&cfg), level).unwrap();
            assert_eq!(answer, GrantAnswer::Done);
            assert!(one.agent_grant(cfg.id).unwrap().level > level);
            drop((one, other));
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    /// Allowing to write reads before it writes. SQLite does not wait for others when a
    /// transaction that has read wants to write: it fails at once.
    #[test]
    fn allowing_to_write_waits_for_another_program() {
        let dir = std::env::temp_dir().join(format!("dbcraft-access-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app.sqlite");
        let vault = std::sync::Arc::new(crate::secrets::MemorySecretStore::new());
        let mut store = AppStore::open_at_path(&path, vault).unwrap();
        let mut cfg = ConnectionConfig::sqlite_file("ventas", "ventas.db");
        cfg.color_tag = Some("dev".to_string());
        store.save_connection(&cfg).unwrap();

        crate::busy_tests::write_until_waited_for(&path, &mut store.conn);
        store.set_agent_access(cfg.id, AgentAccess::Write).unwrap();
        assert!(crate::busy_tests::has_ended());
        let level = store.agent_grant(cfg.id).unwrap().level;
        assert_eq!(level, AgentAccess::Write);
        drop(store);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
