use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{DateTime, Utc};
use dbcraft_core::{ConnectionConfig, EngineKind};
use directories::ProjectDirs;
use rusqlite::{params, Connection};
use uuid::Uuid;

use crate::error::StorageError;
use crate::models::QueryHistoryEntry;
use crate::secrets::{KeyringSecretStore, MemorySecretStore, SecretStore};

/// Local application store persisting saved connections and query history in SQLite,
/// while delegating passwords to the OS credential vault (`SecretStore`).
pub struct AppStore {
    conn: Connection,
    secrets: Arc<dyn SecretStore>,
    db_path: Option<PathBuf>,
}

impl AppStore {
    /// Opens (or creates) the default local database inside the OS user data directory
    /// and pairs it with the native OS keyring.
    pub fn open_default() -> Result<Self, StorageError> {
        let dirs = ProjectDirs::from("io", "dbcraft", "db-craft")
            .ok_or(StorageError::DataDirUnavailable)?;
        let data_dir = dirs.data_local_dir();
        std::fs::create_dir_all(data_dir)?;
        let db_path = data_dir.join("dbcraft.sqlite");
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

    fn init_schema(&self) -> Result<(), StorageError> {
        self.conn.execute_batch(
            r#"
            PRAGMA journal_mode = WAL;
            PRAGMA foreign_keys = ON;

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
            "#,
        )?;
        // Lightweight forward migrations for existing local databases.
        let _ = self
            .conn
            .execute("ALTER TABLE connections ADD COLUMN group_name TEXT", []);
        let _ = self
            .conn
            .execute("ALTER TABLE connections ADD COLUMN color_tag TEXT", []);
        Ok(())
    }

    /// Saves (inserts or updates) a connection. Passwords are NEVER written to SQLite;
    /// they are stored in the OS credential vault via `SecretStore`.
    pub fn save_connection(&self, config: &ConnectionConfig) -> Result<(), StorageError> {
        let now = Utc::now().to_rfc3339();
        let has_password = match config.password.as_deref().filter(|p| !p.is_empty()) {
            Some(pwd) => {
                self.secrets.set_password(config.id, pwd)?;
                true
            }
            None => {
                // Keep existing secret only if already stored; if explicitly empty on a new save, nothing to store.
                self.secrets.get_password(config.id)?.is_some()
            }
        };

        self.conn.execute(
            r#"
            INSERT INTO connections (
                id, name, engine, host, port, database_name, username, url,
                read_only, has_password, group_name, color_tag, created_at, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13)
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
                   read_only, group_name, color_tag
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
            });
        }
        Ok(list)
    }

    /// Hydrates a `ConnectionConfig` with its stored password from the OS keyring right before connecting.
    pub fn resolve_with_secret(
        &self,
        config: &ConnectionConfig,
    ) -> Result<ConnectionConfig, StorageError> {
        let mut hydrated = config.clone();
        if hydrated.password.is_none() {
            hydrated.password = self.secrets.get_password(config.id)?;
        }
        Ok(hydrated)
    }

    /// Deletes a saved connection and purges its stored password from the OS keyring.
    pub fn delete_connection(&self, connection_id: Uuid) -> Result<(), StorageError> {
        self.conn.execute(
            "DELETE FROM connections WHERE id = ?1",
            params![connection_id.to_string()],
        )?;
        self.secrets.delete_password(connection_id)?;
        Ok(())
    }

    /// Records a query execution in the local history table.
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
                entry.sql,
                entry.executed_at.to_rfc3339(),
                entry.elapsed_ms as i64,
                entry.row_count.map(|n| n as i64),
                i64::from(entry.success),
                entry.error_message,
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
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
}
