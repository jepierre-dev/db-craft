mod diagram_positions;
mod plaintext_secrets;
mod saving;
mod tunnel_target;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{DateTime, Utc};
use dbcraft_core::services::MigrationGuard;
use dbcraft_core::{redact_sql_error, redact_sql_secrets, ConnectionConfig, EngineKind, TlsMode};
use directories::ProjectDirs;
use rusqlite::{params, Connection, OptionalExtension};
use uuid::Uuid;

use crate::consoles::{ConsoleSource, CONSOLES_SCHEMA};
use crate::error::StorageError;
use crate::host_keys::{SshHostKeys, HOST_KEYS_SCHEMA};
use crate::models::QueryHistoryEntry;
use crate::secrets::{KeyringSecretStore, MemorySecretStore, SecretStore};
use crate::ssh;
use tunnel_target::Stored;

pub use diagram_positions::DiagramPosition;
pub use saving::ConnectionVersion;

/// Older entries are pruned: history is a convenience, not an ever-growing log on disk.
const MAX_HISTORY_ENTRIES: i64 = 5_000;

/// Folder for the local data instead of the user's one: portable installs and measurements.
const DATA_DIR_VAR: &str = "DBCRAFT_DATA_DIR";

/// Local application store persisting saved connections and query history in SQLite,
/// while delegating passwords to the OS credential vault (`SecretStore`).
pub struct AppStore {
    pub(crate) conn: Connection,
    secrets: Arc<dyn SecretStore>,
    db_path: Option<PathBuf>,
}

/// Who opens the database. Several processes and threads have it open at the same time.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    /// It also keeps it in order: it moves old passwords and rewrites the file, once per start.
    App,
    /// Only adds what it needs. It would be wrong to rewrite the file under the application.
    Guest,
}

impl AppStore {
    /// Opens (or creates) the default local database inside the OS user data directory, or in
    /// `DBCRAFT_DATA_DIR` if set, and pairs it with the native OS keyring.
    pub fn open_default() -> Result<Self, StorageError> {
        Self::open_as(
            &default_path()?,
            Arc::new(KeyringSecretStore::new()),
            Role::App,
        )
    }

    /// The same database for another program, such as the MCP server, whether the application is
    /// open or not. It neither moves passwords nor rewrites the file.
    pub fn open_default_as_guest() -> Result<Self, StorageError> {
        Self::open_as(
            &default_path()?,
            Arc::new(KeyringSecretStore::new()),
            Role::Guest,
        )
    }

    /// Opens a store at a specific SQLite file path with a custom `SecretStore`.
    pub fn open_at_path(path: &Path, secrets: Arc<dyn SecretStore>) -> Result<Self, StorageError> {
        Self::open_as(path, secrets, Role::App)
    }

    /// Another connection to a database that the application already has open.
    pub fn open_as_guest(path: &Path, secrets: Arc<dyn SecretStore>) -> Result<Self, StorageError> {
        Self::open_as(path, secrets, Role::Guest)
    }

    fn open_as(
        path: &Path,
        secrets: Arc<dyn SecretStore>,
        role: Role,
    ) -> Result<Self, StorageError> {
        let conn = Connection::open(path)?;
        let store = Self {
            conn,
            secrets,
            db_path: Some(path.to_path_buf()),
        };
        store.init_schema(role)?;
        Ok(store)
    }

    /// Opens an in-memory store paired with `MemorySecretStore` for tests.
    pub fn open_in_memory() -> Result<Self, StorageError> {
        let conn = Connection::open_in_memory()?;
        let store = Self {
            conn,
            secrets: Arc::new(MemorySecretStore::new()),
            db_path: None,
        };
        store.init_schema(Role::App)?;
        Ok(store)
    }

    pub fn db_path(&self) -> Option<&Path> {
        self.db_path.as_deref()
    }

    /// What another thread needs to open its own `ConsoleStore` over this database. `None` when
    /// the store is in memory.
    pub fn console_source(&self) -> Option<ConsoleSource> {
        Some(ConsoleSource {
            path: self.db_path.clone()?,
            secrets: Arc::clone(&self.secrets),
        })
    }

    /// SSH servers the user trusts. `None` when the store is in memory.
    pub fn host_keys(&self) -> Option<SshHostKeys> {
        self.db_path.clone().map(SshHostKeys::new)
    }

    fn init_schema(&self, role: Role) -> Result<(), StorageError> {
        self.conn.execute_batch(
            r#"
            PRAGMA journal_mode = WAL;
            PRAGMA foreign_keys = ON;
            PRAGMA secure_delete = ON;

            CREATE TABLE IF NOT EXISTS connections (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                engine TEXT NOT NULL,
                host TEXT,
                port INTEGER,
                database_name TEXT NOT NULL,
                username TEXT,
                url TEXT,
                read_only INTEGER NOT NULL DEFAULT 0,
                has_password INTEGER NOT NULL DEFAULT 0,
                group_name TEXT,
                color_tag TEXT,
                tls_mode TEXT,
                ssh_config TEXT,
                tunnel_target TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS query_history (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                connection_id TEXT,
                connection_name TEXT NOT NULL,
                engine TEXT NOT NULL,
                sql TEXT NOT NULL,
                executed_at TEXT NOT NULL,
                elapsed_ms INTEGER NOT NULL,
                row_count INTEGER,
                success INTEGER NOT NULL,
                error_message TEXT
            );

            CREATE INDEX IF NOT EXISTS idx_query_history_executed_at
                ON query_history(executed_at DESC, id DESC);

            CREATE TABLE IF NOT EXISTS app_settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            "#,
        )?;
        self.conn.execute_batch(CONSOLES_SCHEMA)?;
        self.conn.execute_batch(HOST_KEYS_SCHEMA)?;
        // Lightweight forward migrations for existing local databases.
        let _ = self
            .conn
            .execute("ALTER TABLE connections ADD COLUMN group_name TEXT", []);
        let _ = self
            .conn
            .execute("ALTER TABLE connections ADD COLUMN color_tag TEXT", []);
        let _ = self
            .conn
            .execute("ALTER TABLE connections ADD COLUMN tls_mode TEXT", []);
        let _ = self
            .conn
            .execute("ALTER TABLE connections ADD COLUMN ssh_config TEXT", []);
        let _ = self
            .conn
            .execute("ALTER TABLE connections ADD COLUMN tunnel_target TEXT", []);
        tunnel_target::init(&self.conn)?;
        saving::init(&self.conn)?;
        self.init_agent_tables()?;
        if role == Role::App {
            diagram_positions::create_table(&self.conn)?;
            self.protect_plaintext_secrets();
            self.protect_tunnels();
        }
        Ok(())
    }

    /// Reads a UI preference (theme, layout...).
    pub fn get_setting(&self, key: &str) -> Result<Option<String>, StorageError> {
        Ok(self
            .conn
            .query_row(
                "SELECT value FROM app_settings WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Stores a UI preference. Never use it for credentials.
    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), StorageError> {
        self.conn.execute(
            "INSERT INTO app_settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    /// Saves (inserts or updates) a connection. Passwords are NEVER written to SQLite;
    /// they are stored in the OS credential vault via `SecretStore`.
    pub fn save_connection(&self, config: &ConnectionConfig) -> Result<(), StorageError> {
        // First, so that sessions already open obey a new restriction even if saving fails.
        MigrationGuard::connection_saved(config);
        let mut config = config.clone();
        config.move_url_password_to_secret();
        self.write_connection(&config)
    }

    /// The row and its secrets. The password must not be in the URL any more.
    fn write_connection(&self, config: &ConnectionConfig) -> Result<(), StorageError> {
        let before = self.save_in_steps(
            config.id,
            |secrets, before| {
                ssh::save_secret(&self.conn, secrets, config)?;
                tunnel_target::save_password(secrets, config, before)
            },
            |tx, before, has_password| write_row(tx, config, before, has_password),
        )?;
        // Only now: until the row is saved, this is where it says that the password is.
        match (before, config.ssh.is_some()) {
            // If the vault fails, the next start tries again.
            (Some(_), true) => drop(self.forget_direct_password(config.id)),
            (Some(before), false) if before.has_tunnel() => {
                self.forget_tunnel_password(config.id)?;
            }
            _ => {}
        }
        Ok(())
    }

    /// Lists all saved connections (without loading passwords from the OS keyring).
    pub fn list_connections(&self) -> Result<Vec<ConnectionConfig>, StorageError> {
        self.connections_where("TRUE")
    }

    fn connections_where(&self, condition: &str) -> Result<Vec<ConnectionConfig>, StorageError> {
        let mut stmt = self.conn.prepare(&format!(
            r#"
            SELECT id, name, engine, host, port, database_name, username, url,
                   read_only, group_name, color_tag, tls_mode, ssh_config,
                   tunnel_target
            FROM connections
            WHERE {condition}
            ORDER BY COALESCE(group_name, ''), created_at ASC, name ASC
            "#,
        ))?;

        struct RawConnectionRow {
            id_str: String,
            name: String,
            engine_str: String,
            host: Option<String>,
            port: Option<i64>,
            database: String,
            username: Option<String>,
            url: Option<String>,
            read_only: i64,
            group: Option<String>,
            color_tag: Option<String>,
            tls: Option<String>,
            ssh: Option<String>,
            tunnel_target: Option<String>,
        }

        let rows = stmt.query_map([], |row| {
            Ok(RawConnectionRow {
                id_str: row.get(0)?,
                name: row.get(1)?,
                engine_str: row.get(2)?,
                host: row.get(3)?,
                port: row.get(4)?,
                database: row.get(5)?,
                username: row.get(6)?,
                url: row.get(7)?,
                read_only: row.get(8)?,
                group: row.get(9)?,
                color_tag: row.get(10)?,
                tls: row.get(11)?,
                ssh: row.get(12)?,
                tunnel_target: row.get(13)?,
            })
        })?;

        let mut list = Vec::new();
        for row in rows {
            let r = row?;
            let id = Uuid::parse_str(&r.id_str).map_err(|e| {
                StorageError::CorruptData(format!("UUID inválido '{}': {e}", r.id_str))
            })?;
            let engine = str_to_engine(&r.engine_str)?;
            let mut config = ConnectionConfig {
                id,
                name: r.name,
                engine,
                host: r.host,
                port: r.port.and_then(|p| u16::try_from(p).ok()),
                database: r.database,
                username: r.username,
                password: None,
                url: r.url,
                read_only: r.read_only != 0,
                group: r.group,
                color_tag: r.color_tag,
                // Unknown values fall back to the default, which is the strictest one.
                tls: r.tls.as_deref().and_then(TlsMode::parse),
                ssh: ssh::decode(r.ssh.as_deref())?,
                ssh_secret: None,
            };
            tunnel_target::restore(&mut config, r.tunnel_target.as_deref())?;
            list.push(config);
        }
        Ok(list)
    }

    /// Hydrates a `ConnectionConfig` with its stored secrets from the OS keyring right before connecting.
    pub fn resolve_with_secret(
        &self,
        config: &ConnectionConfig,
    ) -> Result<ConnectionConfig, StorageError> {
        let version = self.connection_version(config.id)?;
        self.secret_reader().resolve(config, &version)
    }

    /// To read secrets without holding the store: the vault may take as long as the user does.
    pub fn secret_reader(&self) -> SecretReader {
        SecretReader(Arc::clone(&self.secrets))
    }

    /// Deletes a saved connection and purges its stored secrets from the OS keyring.
    pub fn delete_connection(&self, connection_id: Uuid) -> Result<(), StorageError> {
        // Secrets first: if the vault fails, the row survives and the user can retry.
        ssh::delete_secrets(self.secrets.as_ref(), connection_id)?;
        self.forget_tunnel_password(connection_id)?;
        self.secrets.delete_password(connection_id)?;
        self.conn.execute(
            "DELETE FROM connections WHERE id = ?1",
            params![connection_id.to_string()],
        )?;
        self.forget_saves(connection_id)?;
        self.forget_deleted_tunnel(&connection_id.to_string())
    }

    /// Records a query execution in the local history table, masking any credential in the SQL
    /// and in the error, where the server can repeat it.
    pub fn record_history(&self, entry: &QueryHistoryEntry) -> Result<i64, StorageError> {
        self.conn.execute(
            r#"
            INSERT INTO query_history (
                connection_id, connection_name, engine, sql, executed_at,
                elapsed_ms, row_count, success, error_message
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
            "#,
            params![
                entry.connection_id.map(|id| id.to_string()),
                entry.connection_name,
                engine_to_str(entry.engine),
                redact_sql_secrets(&entry.sql),
                entry.executed_at.to_rfc3339(),
                entry.elapsed_ms as i64,
                entry.row_count.map(|n| n as i64),
                i64::from(entry.success),
                entry
                    .error_message
                    .as_deref()
                    .map(|error| redact_sql_error(&entry.sql, error)),
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        self.conn.execute(
            "DELETE FROM query_history WHERE id <= ?1",
            params![id - MAX_HISTORY_ENTRIES],
        )?;
        Ok(id)
    }

    /// Lists recent query history entries, optionally filtered by a case-insensitive substring.
    pub fn list_history(
        &self,
        search: Option<&str>,
        limit: usize,
    ) -> Result<Vec<QueryHistoryEntry>, StorageError> {
        let limit = limit.max(1) as i64;
        let query_filter = search.map(str::trim).filter(|s| !s.is_empty());

        let mut stmt = if query_filter.is_some() {
            self.conn.prepare(
                r#"
                SELECT id, connection_id, connection_name, engine, sql, executed_at,
                       elapsed_ms, row_count, success, error_message
                FROM query_history
                WHERE LOWER(sql) LIKE '%' || LOWER(?1) || '%'
                   OR LOWER(connection_name) LIKE '%' || LOWER(?1) || '%'
                ORDER BY id DESC
                LIMIT ?2
                "#,
            )?
        } else {
            self.conn.prepare(
                r#"
                SELECT id, connection_id, connection_name, engine, sql, executed_at,
                       elapsed_ms, row_count, success, error_message
                FROM query_history
                ORDER BY id DESC
                LIMIT ?1
                "#,
            )?
        };

        let mapper = |row: &rusqlite::Row<'_>| {
            let id: i64 = row.get(0)?;
            let conn_id_str: Option<String> = row.get(1)?;
            let connection_name: String = row.get(2)?;
            let engine_str: String = row.get(3)?;
            let sql: String = row.get(4)?;
            let executed_at_str: String = row.get(5)?;
            let elapsed_ms: i64 = row.get(6)?;
            let row_count: Option<i64> = row.get(7)?;
            let success: i64 = row.get(8)?;
            let error_message: Option<String> = row.get(9)?;
            Ok((
                id,
                conn_id_str,
                connection_name,
                engine_str,
                sql,
                executed_at_str,
                elapsed_ms,
                row_count,
                success,
                error_message,
            ))
        };

        let raw_rows: Vec<_> = if let Some(filter) = query_filter {
            stmt.query_map(params![filter, limit], mapper)?
                .collect::<Result<Vec<_>, _>>()?
        } else {
            stmt.query_map(params![limit], mapper)?
                .collect::<Result<Vec<_>, _>>()?
        };

        let mut entries = Vec::with_capacity(raw_rows.len());
        for (
            id,
            conn_id_str,
            connection_name,
            engine_str,
            sql,
            executed_at_str,
            elapsed_ms,
            row_count,
            success,
            error_message,
        ) in raw_rows
        {
            let connection_id = conn_id_str.as_deref().and_then(|s| Uuid::parse_str(s).ok());
            let engine = str_to_engine(&engine_str)?;
            let executed_at = DateTime::parse_from_rfc3339(&executed_at_str)
                .map(|dt| dt.with_timezone(&Utc))
                .unwrap_or_else(|_| Utc::now());

            entries.push(QueryHistoryEntry {
                id,
                connection_id,
                connection_name,
                engine,
                sql,
                executed_at,
                elapsed_ms: elapsed_ms.max(0) as u64,
                row_count: row_count.map(|n| n.max(0) as u64),
                success: success != 0,
                error_message,
            });
        }
        Ok(entries)
    }

    /// Clears all persisted query history entries.
    pub fn clear_history(&self) -> Result<(), StorageError> {
        self.conn.execute("DELETE FROM query_history", [])?;
        Ok(())
    }
}

/// Its secrets are saved apart, before.
fn write_row(
    conn: &Connection,
    config: &ConnectionConfig,
    before: Option<Stored>,
    mut has_password: bool,
) -> Result<(), StorageError> {
    let now = Utc::now().to_rfc3339();
    if config.ssh.is_some() {
        // Here it is about the account that earlier versions use, emptied below.
        has_password = before.is_some();
    }
    let destination = tunnel_target::Columns::of(config)?;

    conn.execute(
        r#"
            INSERT INTO connections (
                id, name, engine, host, port, database_name, username, url,
                read_only, has_password, group_name, color_tag, tls_mode, ssh_config,
                tunnel_target, created_at, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?16)
            ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                engine = excluded.engine,
                host = excluded.host,
                port = excluded.port,
                database_name = excluded.database_name,
                username = excluded.username,
                url = excluded.url,
                read_only = excluded.read_only,
                has_password = excluded.has_password,
                group_name = excluded.group_name,
                color_tag = excluded.color_tag,
                tls_mode = excluded.tls_mode,
                ssh_config = excluded.ssh_config,
                tunnel_target = excluded.tunnel_target,
                updated_at = excluded.updated_at
            "#,
        params![
            config.id.to_string(),
            config.name,
            engine_to_str(config.engine),
            destination.host,
            destination.port.map(i64::from),
            config.database,
            config.username,
            destination.url,
            i64::from(config.read_only),
            i64::from(has_password),
            config.group,
            config.color_tag,
            config.tls.map(TlsMode::as_str),
            ssh::encode(config.ssh.as_ref())?,
            destination.tunnel_target,
            now,
        ],
    )?;
    Ok(())
}

/// Reads the secrets of the connections, and nothing else.
#[derive(Clone)]
pub struct SecretReader(Arc<dyn SecretStore>);

impl SecretReader {
    /// See [`AppStore::resolve_with_secret`]. `version` says where to look.
    pub fn resolve(
        &self,
        config: &ConnectionConfig,
        version: &ConnectionVersion,
    ) -> Result<ConnectionConfig, StorageError> {
        let mut hydrated = config.clone();
        // It is still in the URL until the application can move it. Here it is only told apart,
        // so that it is treated as a password: never shown, nor quoted in an error.
        if hydrated.move_url_password_to_secret() && hydrated.password.as_deref() == Some("") {
            hydrated.password = None;
        }
        if hydrated.password.is_none() {
            hydrated.password =
                tunnel_target::load_password(self.0.as_ref(), config.id, version.stored)?;
        }
        if hydrated.ssh_secret.is_none() {
            hydrated.ssh_secret = ssh::load_secret(self.0.as_ref(), config)?;
        }
        Ok(hydrated)
    }
}

fn default_path() -> Result<PathBuf, StorageError> {
    let data_dir = data_dir(std::env::var_os(DATA_DIR_VAR))?;
    std::fs::create_dir_all(&data_dir)?;
    let db_path = data_dir.join("dbcraft.sqlite");
    restrict_to_current_user(&data_dir, &db_path)?;
    Ok(db_path)
}

fn data_dir(custom: Option<std::ffi::OsString>) -> Result<PathBuf, StorageError> {
    if let Some(dir) = custom.filter(|dir| !dir.is_empty()) {
        return Ok(PathBuf::from(dir));
    }
    ProjectDirs::from("io", "dbcraft", "db-craft")
        .map(|dirs| dirs.data_local_dir().to_path_buf())
        .ok_or(StorageError::DataDirUnavailable)
}

/// Local data holds hostnames, users and SQL history: other accounts must not read it.
/// On Windows the per-user profile already enforces this through its ACL.
#[cfg(unix)]
fn restrict_to_current_user(dir: &Path, db_path: &Path) -> std::io::Result<()> {
    use std::fs::{set_permissions, OpenOptions, Permissions};
    use std::os::unix::fs::PermissionsExt;

    set_permissions(dir, Permissions::from_mode(0o700))?;
    OpenOptions::new().append(true).create(true).open(db_path)?;
    set_permissions(db_path, Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn restrict_to_current_user(_dir: &Path, _db_path: &Path) -> std::io::Result<()> {
    Ok(())
}

fn engine_to_str(engine: EngineKind) -> &'static str {
    match engine {
        EngineKind::Postgres => "postgres",
        EngineKind::Sqlite => "sqlite",
    }
}

fn str_to_engine(raw: &str) -> Result<EngineKind, StorageError> {
    match raw {
        "postgres" => Ok(EngineKind::Postgres),
        "sqlite" => Ok(EngineKind::Sqlite),
        other => Err(StorageError::CorruptData(format!(
            "Motor desconocido en almacenamiento local: '{other}'"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_custom_data_folder_replaces_the_default_one() {
        assert_eq!(
            data_dir(Some("otra/carpeta".into())).unwrap(),
            PathBuf::from("otra/carpeta")
        );
        assert_eq!(data_dir(Some("".into())).unwrap(), data_dir(None).unwrap());
    }

    #[test]
    fn saves_connections_without_plaintext_passwords_and_resolves_from_secret_store() {
        let store = AppStore::open_in_memory().unwrap();

        let cfg = ConnectionConfig::postgres(
            "Prod Analytics",
            "db.internal",
            5432,
            "analytics",
            "readonly",
            Some("super-secret-pass".to_string()),
        );
        let id = cfg.id;

        store.save_connection(&cfg).unwrap();

        // list_connections should NOT expose password
        let loaded = store.list_connections().unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].name, "Prod Analytics");
        assert!(loaded[0].password.is_none());

        // resolve_with_secret hydrates password from SecretStore
        let resolved = store.resolve_with_secret(&loaded[0]).unwrap();
        assert_eq!(resolved.password.as_deref(), Some("super-secret-pass"));

        // delete_connection removes both row and secret
        store.delete_connection(id).unwrap();
        assert!(store.list_connections().unwrap().is_empty());
        assert!(store.secrets.get_password(id).unwrap().is_none());
    }

    #[test]
    fn saving_a_restriction_reaches_the_sessions_already_open() {
        let store = AppStore::open_in_memory().unwrap();
        let mut config = ConnectionConfig::sqlite_memory("x");
        store.save_connection(&config).unwrap();
        let session = MigrationGuard::open(&config);
        assert!(session.allow_changes().is_ok());
        config.color_tag = Some("prod".to_string());
        store.save_connection(&config).unwrap();
        assert!(session.allow_changes().is_err());
    }

    #[test]
    fn remembers_the_encryption_chosen_for_each_connection() {
        let store = AppStore::open_in_memory().unwrap();
        for tls in [None, Some(TlsMode::Verify), Some(TlsMode::Disable)] {
            let mut cfg = ConnectionConfig::postgres("pg", "db", 5432, "app", "ana", None);
            cfg.tls = tls;
            store.save_connection(&cfg).unwrap();
            let loaded = store.list_connections().unwrap();
            assert_eq!(loaded.iter().find(|c| c.id == cfg.id).unwrap().tls, tls);
        }
    }

    #[test]
    fn records_searches_and_clears_query_history() {
        let store = AppStore::open_in_memory().unwrap();
        let conn_id = Uuid::new_v4();

        store
            .record_history(&QueryHistoryEntry {
                id: 0,
                connection_id: Some(conn_id),
                connection_name: "Local PG".to_string(),
                engine: EngineKind::Postgres,
                sql: "SELECT * FROM orders LIMIT 50".to_string(),
                executed_at: Utc::now(),
                elapsed_ms: 14,
                row_count: Some(50),
                success: true,
                error_message: None,
            })
            .unwrap();

        store
            .record_history(&QueryHistoryEntry {
                id: 0,
                connection_id: Some(conn_id),
                connection_name: "Local PG".to_string(),
                engine: EngineKind::Postgres,
                sql: "SELECT * FROM users WHERE active = true".to_string(),
                executed_at: Utc::now(),
                elapsed_ms: 8,
                row_count: Some(12),
                success: true,
                error_message: None,
            })
            .unwrap();

        let all = store.list_history(None, 50).unwrap();
        assert_eq!(all.len(), 2);
        // Most recent first
        assert!(all[0].sql.contains("users"));

        let filtered = store.list_history(Some("orders"), 50).unwrap();
        assert_eq!(filtered.len(), 1);
        assert!(filtered[0].sql.contains("orders"));

        store.clear_history().unwrap();
        assert!(store.list_history(None, 50).unwrap().is_empty());
    }

    fn history_entry(sql: &str) -> QueryHistoryEntry {
        QueryHistoryEntry {
            id: 0,
            connection_id: None,
            connection_name: "PG".to_string(),
            engine: EngineKind::Postgres,
            sql: sql.to_string(),
            executed_at: Utc::now(),
            elapsed_ms: 1,
            row_count: None,
            success: true,
            error_message: None,
        }
    }

    #[test]
    fn url_passwords_go_to_the_vault_and_never_to_sqlite() {
        let store = AppStore::open_in_memory().unwrap();
        let mut cfg = ConnectionConfig::postgres("PG", "", 5432, "", "", None);
        cfg.url = Some("postgres://ana:url-secret@db/app".to_string());
        store.save_connection(&cfg).unwrap();

        let loaded = store.list_connections().unwrap().remove(0);
        assert_eq!(loaded.url.as_deref(), Some("postgres://ana@db/app"));
        let resolved = store.resolve_with_secret(&loaded).unwrap();
        assert_eq!(resolved.password.as_deref(), Some("url-secret"));
    }

    #[test]
    fn errors_of_the_history_are_cleaned_when_updating() {
        let secrets = Arc::new(MemorySecretStore::new());
        // Version 1 already masked the statement, but not its error.
        for (version, statement) in [(0, "'clave-1"), (1, "'***'"), (0, "clave-1")] {
            let dir = std::env::temp_dir().join(format!("dbcraft-store-{}", Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("old.sqlite");
            let store = AppStore::open_at_path(&path, secrets.clone()).unwrap();
            let insert = "INSERT INTO query_history
                 (connection_name, engine, sql, executed_at, elapsed_ms, success, error_message)
                 VALUES ('old', 'postgres', ?1, '2026-01-01T00:00:00Z', 1, 0, ?2)";
            let sql = format!("ALTER ROLE ana PASSWORD {statement}");
            let error = "ERROR: unterminated quoted string at or near \"'clave-1\"";
            store.conn.execute(insert, params![sql, error]).unwrap();
            let ordinary = "ERROR: relation \"x\" does not exist";
            let other = params!["SELECT * FROM x", ordinary];
            store.conn.execute(insert, other).unwrap();
            store
                .conn
                .execute_batch(&format!("PRAGMA user_version = {version};"))
                .unwrap();
            drop(store);

            let store = AppStore::open_at_path(&path, secrets.clone()).unwrap();
            let history = store.list_history(None, 10).unwrap();
            assert_eq!(history[0].error_message.as_deref(), Some(ordinary));
            assert_eq!(history[1].sql, "ALTER ROLE ana PASSWORD '***'");
            let cleaned = history[1].error_message.as_deref().unwrap();
            assert!(cleaned.starts_with("ERROR: unterminated quoted string at or near"));
            assert!(cleaned.contains("***"), "{cleaned}");
            for entry in std::fs::read_dir(&dir).unwrap() {
                let bytes = std::fs::read(entry.unwrap().path()).unwrap();
                assert!(!bytes.windows(7).any(|w| w == b"clave-1"));
            }
            drop(store);
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn a_new_error_is_saved_without_the_password() {
        let store = AppStore::open_in_memory().unwrap();
        let mut entry = history_entry("ALTER ROLE ana PASSWORD clave");
        entry.success = false;
        entry.error_message = Some("ERROR: syntax error at or near \"clave\"".to_string());
        store.record_history(&entry).unwrap();
        let saved = store.list_history(None, 1).unwrap().remove(0);
        assert_eq!(saved.sql, "ALTER ROLE ana PASSWORD '***'");
        assert_eq!(
            saved.error_message.as_deref(),
            Some("ERROR: syntax error at or near \"***\"")
        );
    }

    #[test]
    fn history_masks_credentials_and_is_bounded() {
        let store = AppStore::open_in_memory().unwrap();
        store
            .record_history(&history_entry("ALTER ROLE x PASSWORD 'abc'"))
            .unwrap();
        assert_eq!(
            store.list_history(None, 1).unwrap()[0].sql,
            "ALTER ROLE x PASSWORD '***'"
        );

        store
            .conn
            .execute("UPDATE sqlite_sequence SET seq = 10000", [])
            .unwrap();
        store.record_history(&history_entry("SELECT 1")).unwrap();
        assert_eq!(store.list_history(None, 10).unwrap().len(), 1);
    }

    #[test]
    fn settings_round_trip() {
        let store = AppStore::open_in_memory().unwrap();
        assert_eq!(store.get_setting("theme").unwrap(), None);
        store.set_setting("theme", "dark").unwrap();
        store.set_setting("theme", "light").unwrap();
        assert_eq!(
            store.get_setting("theme").unwrap().as_deref(),
            Some("light")
        );
    }
}
