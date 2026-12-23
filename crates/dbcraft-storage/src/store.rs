mod diagram_positions;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{DateTime, Utc};
use dbcraft_core::services::MigrationGuard;
use dbcraft_core::{redact_sql_secrets, ConnectionConfig, EngineKind, TlsMode};
use directories::ProjectDirs;
use rusqlite::{params, Connection, OptionalExtension};
use uuid::Uuid;

use crate::consoles::{ConsoleSource, CONSOLES_SCHEMA};
use crate::error::StorageError;
use crate::host_keys::{SshHostKeys, HOST_KEYS_SCHEMA};
use crate::models::QueryHistoryEntry;
use crate::secrets::{KeyringSecretStore, MemorySecretStore, SecretStore};
use crate::ssh;

pub use diagram_positions::DiagramPosition;

/// Older entries are pruned: history is a convenience, not an ever-growing log on disk.
const MAX_HISTORY_ENTRIES: i64 = 5_000;

/// Folder for the local data instead of the user's one: portable installs and measurements.
const DATA_DIR_VAR: &str = "DBCRAFT_DATA_DIR";

/// Bumped when existing local databases need a one-off data migration.
const SCHEMA_VERSION: i64 = 1;

/// Local application store persisting saved connections and query history in SQLite,
/// while delegating passwords to the OS credential vault (`SecretStore`).
pub struct AppStore {
    conn: Connection,
    secrets: Arc<dyn SecretStore>,
    db_path: Option<PathBuf>,
}

impl AppStore {
    /// Opens (or creates) the default local database inside the OS user data directory, or in
    /// `DBCRAFT_DATA_DIR` if set, and pairs it with the native OS keyring.
    pub fn open_default() -> Result<Self, StorageError> {
        let data_dir = data_dir(std::env::var_os(DATA_DIR_VAR))?;
        std::fs::create_dir_all(&data_dir)?;
        let db_path = data_dir.join("dbcraft.sqlite");
        restrict_to_current_user(&data_dir, &db_path)?;
        Self::open_at_path(&db_path, Arc::new(KeyringSecretStore::new()))
    }

    /// Opens a store at a specific SQLite file path with a custom `SecretStore`.
    pub fn open_at_path(path: &Path, secrets: Arc<dyn SecretStore>) -> Result<Self, StorageError> {
        let conn = Connection::open(path)?;
        let store = Self {
            conn,
            secrets,
            db_path: Some(path.to_path_buf()),
        };
        store.init_schema()?;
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
        store.init_schema()?;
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

    fn init_schema(&self) -> Result<(), StorageError> {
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
        self.conn.execute_batch(diagram_positions::DIAGRAM_SCHEMA)?;
        self.migrate_plaintext_secrets()
    }

    /// Version 0 databases could hold passwords in plain text, inside connection URLs and in the
    /// SQL history. Moves the former to the credential vault and masks the latter.
    fn migrate_plaintext_secrets(&self) -> Result<(), StorageError> {
        let version: i64 = self
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version >= SCHEMA_VERSION {
            return Ok(());
        }

        let mut stmt = self.conn.prepare("SELECT id, sql FROM query_history")?;
        let rows = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<(i64, String)>, _>>()?;
        for (id, sql) in rows {
            let redacted = redact_sql_secrets(&sql);
            if redacted != sql {
                self.conn.execute(
                    "UPDATE query_history SET sql = ?1 WHERE id = ?2",
                    params![redacted, id],
                )?;
            }
        }

        for mut cfg in self.list_connections()? {
            if cfg.move_url_password_to_secret() && self.save_connection(&cfg).is_err() {
                // The vault is unavailable: losing the user's password would be worse than
                // keeping the row as it was, so the migration runs again next time.
                return Ok(());
            }
        }

        // Rewrites the file and empties the WAL so no old page keeps the plain text.
        self.conn.execute_batch(&format!(
            "PRAGMA user_version = {SCHEMA_VERSION}; VACUUM; PRAGMA wal_checkpoint(TRUNCATE);"
        ))?;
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
        let now = Utc::now().to_rfc3339();
        let has_password = match config.password.as_deref().filter(|p| !p.is_empty()) {
            Some(pwd) => {
                self.secrets.set_password(config.id, pwd)?;
                true
            }
            None => {
                // Keep existing secret only if already stored; if explicitly empty on a new save, nothing to store.
                // Without a vault, connections that need no password can still be saved.
                self.secrets
                    .get_password(config.id)
                    .is_ok_and(|stored| stored.is_some())
            }
        };
        ssh::save_secret(&self.conn, self.secrets.as_ref(), &config)?;

        self.conn.execute(
            r#"
            INSERT INTO connections (
                id, name, engine, host, port, database_name, username, url,
                read_only, has_password, group_name, color_tag, tls_mode, ssh_config,
                created_at, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?15)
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
                updated_at = excluded.updated_at
            "#,
            params![
                config.id.to_string(),
                config.name,
                engine_to_str(config.engine),
                config.host,
                config.port.map(i64::from),
                config.database,
                config.username,
                config.url,
                i64::from(config.read_only),
                i64::from(has_password),
                config.group,
                config.color_tag,
                config.tls.map(TlsMode::as_str),
                ssh::encode(config.ssh.as_ref())?,
                now,
            ],
        )?;
        Ok(())
    }

    /// Lists all saved connections (without loading passwords from the OS keyring).
    pub fn list_connections(&self) -> Result<Vec<ConnectionConfig>, StorageError> {
        let mut stmt = self.conn.prepare(
            r#"
            SELECT id, name, engine, host, port, database_name, username, url,
                   read_only, group_name, color_tag, tls_mode, ssh_config
            FROM connections
            ORDER BY COALESCE(group_name, ''), created_at ASC, name ASC
            "#,
        )?;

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
            })
        })?;

        let mut list = Vec::new();
        for row in rows {
            let r = row?;
            let id = Uuid::parse_str(&r.id_str).map_err(|e| {
                StorageError::CorruptData(format!("UUID inválido '{}': {e}", r.id_str))
            })?;
            let engine = str_to_engine(&r.engine_str)?;
            list.push(ConnectionConfig {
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
            });
        }
        Ok(list)
    }

    /// Hydrates a `ConnectionConfig` with its stored secrets from the OS keyring right before connecting.
    pub fn resolve_with_secret(
        &self,
        config: &ConnectionConfig,
    ) -> Result<ConnectionConfig, StorageError> {
        let mut hydrated = config.clone();
        if hydrated.password.is_none() {
            hydrated.password = self.secrets.get_password(config.id)?;
        }
        if hydrated.ssh_secret.is_none() {
            hydrated.ssh_secret = ssh::load_secret(self.secrets.as_ref(), config)?;
        }
        Ok(hydrated)
    }

    /// Deletes a saved connection and purges its stored secrets from the OS keyring.
    pub fn delete_connection(&self, connection_id: Uuid) -> Result<(), StorageError> {
        // Secrets first: if the vault fails, the row survives and the user can retry.
        ssh::delete_secrets(self.secrets.as_ref(), connection_id)?;
        self.secrets.delete_password(connection_id)?;
        self.conn.execute(
            "DELETE FROM connections WHERE id = ?1",
            params![connection_id.to_string()],
        )?;
        Ok(())
    }

    /// Records a query execution in the local history table, masking any credential in the SQL.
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
                entry.error_message,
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
    fn migrates_plaintext_secrets_left_by_older_versions() {
        let dir = std::env::temp_dir().join(format!("dbcraft-store-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("old.sqlite");
        let secrets = Arc::new(MemorySecretStore::new());
        let id = Uuid::new_v4();
        {
            let store = AppStore::open_at_path(&path, secrets.clone()).unwrap();
            store
                .conn
                .execute(
                    "INSERT INTO connections (id, name, engine, database_name, url, created_at, updated_at)
                     VALUES (?1, 'old', 'postgres', 'app', 'postgres://ana:old-secret@db/app', '', '')",
                    params![id.to_string()],
                )
                .unwrap();
            store
                .conn
                .execute(
                    "INSERT INTO query_history (connection_name, engine, sql, executed_at, elapsed_ms, success)
                     VALUES ('old', 'postgres', ?1, '', 1, 1)",
                    params!["CREATE ROLE x PASSWORD 'old-secret'"],
                )
                .unwrap();
            store
                .conn
                .execute_batch("PRAGMA user_version = 0;")
                .unwrap();
        }

        let store = AppStore::open_at_path(&path, secrets.clone()).unwrap();
        assert_eq!(
            secrets.get_password(id).unwrap().as_deref(),
            Some("old-secret")
        );
        drop(store);
        for entry in std::fs::read_dir(&dir).unwrap() {
            let bytes = std::fs::read(entry.unwrap().path()).unwrap();
            assert!(!bytes.windows(10).any(|w| w == b"old-secret"));
        }
        std::fs::remove_dir_all(&dir).unwrap();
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
