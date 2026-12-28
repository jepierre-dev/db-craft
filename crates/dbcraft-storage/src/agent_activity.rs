//! Local record of what AI agents asked for. It never holds the data they received.
use chrono::{DateTime, Utc};
use dbcraft_core::redact_sql_secrets;
use rusqlite::{params, Connection, Transaction, TransactionBehavior};
use uuid::Uuid;

use crate::error::StorageError;
use crate::store::AppStore;

/// Older entries are pruned.
const MAX_ENTRIES: i64 = 2_000;
/// The changes that the user approved have a place of their own. Agents fill the other one without
/// asking anybody, so they could push these out of it.
const MAX_APPROVED: i64 = 500;
const MAX_SQL_CHARS: usize = 16_000;
const MAX_CLIENT_CHARS: usize = 80;

const ACTIVITY_TABLE: &str = r#"
    CREATE TABLE IF NOT EXISTS agent_activity (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        started_at TEXT NOT NULL,
        client TEXT,
        connection_id TEXT,
        connection_name TEXT,
        tool TEXT NOT NULL,
        sql TEXT,
        outcome TEXT NOT NULL,
        row_count INTEGER,
        elapsed_ms INTEGER,
        approved INTEGER NOT NULL DEFAULT 0
    );
"#;

pub(crate) fn init_activity_table(conn: &Connection) -> Result<(), StorageError> {
    conn.execute_batch(ACTIVITY_TABLE)?;
    let has_column = || {
        let sql = "SELECT EXISTS (SELECT 1 FROM pragma_table_info('agent_activity')
                   WHERE name = 'approved')";
        conn.query_row(sql, [], |row| row.get::<_, bool>(0))
    };
    if !has_column()? {
        // From 0.3.x, where nothing could be approved.
        let sql = "ALTER TABLE agent_activity ADD COLUMN approved INTEGER NOT NULL DEFAULT 0";
        let added = conn.execute(sql, []);
        // Another process may have added it in between.
        if !has_column()? {
            added?;
        }
    }
    Ok(())
}

/// How a call ended. The engine's messages are left out because they may quote data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentOutcome {
    /// Still running, or the server was closed before it ended.
    Started,
    Completed,
    /// Completed, but part of the result was left out.
    Truncated,
    /// Without permission for the connection.
    Denied,
    /// It was not a read: a write, or something agents may not use.
    Blocked,
    Failed,
    TimedOut,
    Cancelled,
    /// The user approved the change and it was saved.
    Written,
    /// The user said no to the change.
    Rejected,
    /// Nobody answered in time, so it did not run.
    Expired,
    /// Something about the change was not as proposed any more, so it did not run.
    Void,
    /// An approved change without an ending: it may be saved or not. Never show it as an error.
    Unknown,
}

impl AgentOutcome {
    const ALL: [Self; 13] = [
        Self::Started,
        Self::Completed,
        Self::Truncated,
        Self::Denied,
        Self::Blocked,
        Self::Failed,
        Self::TimedOut,
        Self::Cancelled,
        Self::Written,
        Self::Rejected,
        Self::Expired,
        Self::Void,
        Self::Unknown,
    ];

    /// Text shown to the user.
    pub fn label(self) -> &'static str {
        match self {
            Self::Started => "Sin terminar",
            Self::Completed => "Correcto",
            Self::Truncated => "Recortado",
            Self::Denied => "Denegado",
            Self::Blocked => "Bloqueado",
            Self::Failed => "Error",
            Self::TimedOut => "Sin tiempo",
            Self::Cancelled => "Cancelado",
            Self::Written => "Guardado",
            Self::Rejected => "Rechazado",
            Self::Expired => "Caducado",
            Self::Void => "Anulado",
            Self::Unknown => "No se sabe si se guardó",
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Started => "started",
            Self::Completed => "completed",
            Self::Truncated => "truncated",
            Self::Denied => "denied",
            Self::Blocked => "blocked",
            Self::Failed => "failed",
            Self::TimedOut => "timed_out",
            Self::Cancelled => "cancelled",
            Self::Written => "written",
            Self::Rejected => "rejected",
            Self::Expired => "expired",
            Self::Void => "void",
            Self::Unknown => "unknown",
        }
    }
}

/// A call as it arrives, before doing anything with it.
#[derive(Debug, Clone, Default)]
pub struct AgentCall {
    /// Name the client gives to itself. Nobody verifies it.
    pub client: Option<String>,
    pub connection: Option<(Uuid, String)>,
    pub tool: String,
    pub sql: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentActivityEntry {
    pub id: i64,
    pub started_at: DateTime<Utc>,
    /// Name the client gave to itself. Nobody verifies it: say so when showing it.
    pub client: Option<String>,
    pub connection_id: Option<Uuid>,
    pub connection_name: Option<String>,
    pub tool: String,
    /// With the credentials masked.
    pub sql: Option<String>,
    pub outcome: AgentOutcome,
    pub row_count: Option<u64>,
    pub elapsed_ms: Option<u64>,
}

impl AgentActivityEntry {
    /// Whether the statement was longer than what is kept.
    pub fn sql_is_cut(&self) -> bool {
        let sql = self.sql.as_deref().unwrap_or_default();
        sql.chars().nth(MAX_SQL_CHARS).is_some()
    }
}

impl AppStore {
    /// Writes the entry before the call runs, so there is a trace even if the process dies.
    pub fn begin_agent_call(&self, call: &AgentCall) -> Result<i64, StorageError> {
        self.begin_agent_entry(call, AgentOutcome::Started, false)
    }

    /// The same for a change the user has just approved. Until `finish_agent_call` says how it
    /// ended nobody knows whether it was saved, and that is what stays if the process dies.
    pub fn begin_agent_write(&self, call: &AgentCall) -> Result<i64, StorageError> {
        self.begin_agent_entry(call, AgentOutcome::Unknown, true)
    }

    fn begin_agent_entry(
        &self,
        call: &AgentCall,
        outcome: AgentOutcome,
        approved: bool,
    ) -> Result<i64, StorageError> {
        let sql = call.sql.as_deref().map(|sql| {
            // Masked before cutting: half a statement may not be recognized as holding a secret.
            clip(&redact_sql_secrets(sql), MAX_SQL_CHARS)
        });
        // All or nothing: whoever gets an error does not run it, and an entry left behind would say
        // that nobody knows whether it was saved.
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO agent_activity
                (started_at, client, connection_id, connection_name, tool, sql, outcome, approved)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                Utc::now().to_rfc3339(),
                call.client.as_deref().map(clean_client),
                call.connection.as_ref().map(|(id, _)| id.to_string()),
                call.connection.as_ref().map(|(_, name)| name),
                clip(&call.tool, MAX_CLIENT_CHARS),
                sql,
                outcome.as_str(),
                approved,
            ],
        )?;
        let id = tx.last_insert_rowid();
        tx.execute(
            "DELETE FROM agent_activity WHERE id <= ?1 AND NOT approved",
            params![id - MAX_ENTRIES],
        )?;
        if approved {
            tx.execute(
                "DELETE FROM agent_activity WHERE approved AND id NOT IN
                    (SELECT id FROM agent_activity WHERE approved ORDER BY id DESC LIMIT ?1)",
                params![MAX_APPROVED],
            )?;
        }
        tx.commit()?;
        Ok(id)
    }

    pub fn finish_agent_call(
        &self,
        id: i64,
        outcome: AgentOutcome,
        row_count: Option<u64>,
        elapsed_ms: u64,
    ) -> Result<(), StorageError> {
        self.conn.execute(
            "UPDATE agent_activity SET outcome = ?2, row_count = ?3, elapsed_ms = ?4
             WHERE id = ?1",
            params![
                id,
                outcome.as_str(),
                row_count.map(|n| n as i64),
                elapsed_ms as i64
            ],
        )?;
        Ok(())
    }

    /// Most recent entries first.
    pub fn list_agent_activity(
        &self,
        limit: usize,
    ) -> Result<Vec<AgentActivityEntry>, StorageError> {
        self.agent_activity(limit, 0)
    }

    /// The same, and also the last changes that the user approved, however many calls came after.
    pub fn list_agent_activity_and_approved(
        &self,
        limit: usize,
    ) -> Result<Vec<AgentActivityEntry>, StorageError> {
        self.agent_activity(limit, MAX_APPROVED)
    }

    fn agent_activity(
        &self,
        limit: usize,
        approved: i64,
    ) -> Result<Vec<AgentActivityEntry>, StorageError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, started_at, client, connection_id, connection_name, tool, sql, outcome,
                    row_count, elapsed_ms
             FROM agent_activity
             WHERE id IN (SELECT id FROM agent_activity ORDER BY id DESC LIMIT ?1)
                OR id IN (SELECT id FROM agent_activity WHERE approved ORDER BY id DESC LIMIT ?2)
             ORDER BY id DESC",
        )?;
        let rows = stmt.query_map(params![limit as i64, approved], |row| {
            let started_at: String = row.get(1)?;
            let connection_id: Option<String> = row.get(3)?;
            let outcome: String = row.get(7)?;
            Ok(AgentActivityEntry {
                id: row.get(0)?,
                started_at: DateTime::parse_from_rfc3339(&started_at)
                    .map(|at| at.with_timezone(&Utc))
                    .unwrap_or_default(),
                client: row.get(2)?,
                connection_id: connection_id.and_then(|id| Uuid::parse_str(&id).ok()),
                connection_name: row.get(4)?,
                tool: row.get(5)?,
                sql: row.get(6)?,
                outcome: AgentOutcome::ALL
                    .into_iter()
                    .find(|o| o.as_str() == outcome)
                    .unwrap_or(AgentOutcome::Failed),
                row_count: row.get::<_, Option<i64>>(8)?.map(|n| n.max(0) as u64),
                elapsed_ms: row.get::<_, Option<i64>>(9)?.map(|n| n.max(0) as u64),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn clear_agent_activity(&self) -> Result<(), StorageError> {
        self.conn.execute("DELETE FROM agent_activity", [])?;
        Ok(())
    }
}

/// The client writes this text, so it must not be able to break the list where it is shown.
fn clean_client(name: &str) -> String {
    let printable: String = name.chars().filter(|c| !c.is_control()).collect();
    clip(printable.trim(), MAX_CLIENT_CHARS)
}

fn clip(text: &str, max_chars: usize) -> String {
    match text.char_indices().nth(max_chars) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(sql: &str) -> AgentCall {
        AgentCall {
            client: Some("cliente\n\u{1b}[31m 1.0".to_string()),
            connection: Some((Uuid::new_v4(), "ventas".to_string())),
            tool: "run_read_query".to_string(),
            sql: Some(sql.to_string()),
        }
    }

    #[test]
    fn an_entry_that_could_not_be_written_whole_leaves_nothing() {
        let store = AppStore::open_in_memory().unwrap();
        // Making room fails after having written the entry.
        let old = "INSERT INTO agent_activity (id, started_at, tool, outcome)
                   VALUES (-5000, '', 'old', 'completed');
                   CREATE TRIGGER stuck BEFORE DELETE ON agent_activity
                   BEGIN SELECT RAISE(ABORT, 'no'); END";
        store.conn.execute_batch(old).unwrap();
        assert!(store.begin_agent_write(&call("DELETE FROM t")).is_err());
        let outcomes = store.list_agent_activity(9).unwrap();
        let outcomes: Vec<_> = outcomes.iter().map(|e| e.outcome).collect();
        assert_eq!(outcomes, [AgentOutcome::Completed]);
    }

    #[test]
    fn keeps_a_trace_without_credentials_from_start_to_end() {
        let store = AppStore::open_in_memory().unwrap();
        let id = store
            .begin_agent_call(&call("ALTER ROLE a PASSWORD 's3cr3t'"))
            .unwrap();
        let entry = store.list_agent_activity(10).unwrap().remove(0);
        assert_eq!(entry.outcome, AgentOutcome::Started);
        assert_eq!(entry.sql.as_deref(), Some("ALTER ROLE a PASSWORD '***'"));
        assert_eq!(entry.client.as_deref(), Some("cliente[31m 1.0"));

        store
            .finish_agent_call(id, AgentOutcome::Truncated, Some(100), 12)
            .unwrap();
        let entry = store.list_agent_activity(10).unwrap().remove(0);
        assert_eq!(entry.outcome, AgentOutcome::Truncated);
        assert_eq!((entry.row_count, entry.elapsed_ms), (Some(100), Some(12)));

        store.clear_agent_activity().unwrap();
        assert!(store.list_agent_activity(10).unwrap().is_empty());
    }

    #[test]
    fn a_change_is_in_doubt_until_it_ends() {
        let store = AppStore::open_in_memory().unwrap();
        let last = || store.list_agent_activity(1).unwrap().remove(0);
        let sql = "ALTER ROLE a PASSWORD 's3cr3t'";
        let id = store.begin_agent_write(&call(sql)).unwrap();
        assert_eq!(last().outcome, AgentOutcome::Unknown);
        assert_eq!(last().sql.as_deref(), Some("ALTER ROLE a PASSWORD '***'"));
        for outcome in AgentOutcome::ALL {
            store.finish_agent_call(id, outcome, Some(1), 1).unwrap();
            assert_eq!(last().outcome, outcome);
        }
    }

    #[test]
    fn what_agents_do_alone_never_pushes_out_an_approved_change() {
        let store = AppStore::open_in_memory().unwrap();
        let changes = |limit| {
            let all = store.list_agent_activity_and_approved(limit).unwrap();
            let sql = all.into_iter().filter_map(|e| e.sql);
            sql.filter(|sql| sql.starts_with("DELETE"))
                .collect::<Vec<_>>()
        };
        for n in 0..3 {
            let sql = format!("DELETE FROM t WHERE a = {n}");
            store.begin_agent_write(&call(&sql)).unwrap();
        }
        for _ in 0..MAX_ENTRIES + 10 {
            store.begin_agent_call(&call("SELECT 1")).unwrap();
        }
        let count = |sql: &str| -> i64 { store.conn.query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(
            count("SELECT count(*) FROM agent_activity"),
            MAX_ENTRIES + 3
        );
        // Neither are they out of the list, which is shorter.
        assert_eq!(changes(10).len(), 3);
        assert_eq!(changes(10)[0], "DELETE FROM t WHERE a = 2");

        // Only other approvals do.
        for _ in 0..MAX_APPROVED - 1 {
            store
                .begin_agent_write(&call("UPDATE t SET a = 1"))
                .unwrap();
        }
        assert_eq!(changes(10), ["DELETE FROM t WHERE a = 2"]);
    }

    #[test]
    fn the_record_of_an_earlier_version_goes_on() {
        let store = AppStore::open_in_memory().unwrap();
        store.begin_agent_call(&call("SELECT 1")).unwrap();
        let drop = "ALTER TABLE agent_activity DROP COLUMN approved";
        store.conn.execute(drop, []).unwrap();
        for _ in 0..2 {
            init_activity_table(&store.conn).unwrap();
        }
        store.begin_agent_write(&call("DELETE FROM t")).unwrap();
        assert_eq!(store.list_agent_activity(9).unwrap().len(), 2);
    }

    #[test]
    fn neither_the_entries_nor_their_size_grow_without_end() {
        let store = AppStore::open_in_memory().unwrap();
        store
            .begin_agent_call(&call(&"ñ".repeat(MAX_SQL_CHARS * 2)))
            .unwrap();
        let entry = store.list_agent_activity(1).unwrap().remove(0);
        assert!(entry.sql_is_cut());
        assert_eq!(entry.sql.unwrap().chars().count(), MAX_SQL_CHARS + 1);
        let whole = call(&"ñ".repeat(MAX_SQL_CHARS));
        store.begin_agent_call(&whole).unwrap();
        assert!(!store.list_agent_activity(1).unwrap()[0].sql_is_cut());
        store.clear_agent_activity().unwrap();
        store.begin_agent_call(&call("SELECT 1")).unwrap();

        store
            .conn
            .execute("UPDATE agent_activity SET id = ?1", params![MAX_ENTRIES])
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE sqlite_sequence SET seq = ?1 WHERE name = 'agent_activity'",
                params![MAX_ENTRIES],
            )
            .unwrap();
        store.begin_agent_call(&call("SELECT 1")).unwrap();
        assert_eq!(store.list_agent_activity(10).unwrap().len(), 2);
        for _ in 0..MAX_ENTRIES {
            store.begin_agent_call(&call("SELECT 1")).unwrap();
        }
        let all = store.list_agent_activity(MAX_ENTRIES as usize * 2).unwrap();
        assert_eq!(all.len(), MAX_ENTRIES as usize);
    }
}
