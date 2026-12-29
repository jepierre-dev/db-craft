use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use dbcraft_core::redact_sql_secrets;
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::console_cipher::{ConsoleCipher, StoredKey, ENCRYPTED_FORMAT};
use crate::error::StorageError;
use crate::models::{ConsoleBatch, ConsoleFile, ConsoleNotice, RestoredConsoles, SavedConsole};
use crate::secrets::SecretStore;

mod discard;

pub(crate) const CONSOLES_SCHEMA: &str = r#"
    CREATE TABLE IF NOT EXISTS consoles (
        id TEXT PRIMARY KEY,
        position INTEGER NOT NULL DEFAULT 0,
        is_active INTEGER NOT NULL DEFAULT 0,
        connection_id TEXT,
        format INTEGER NOT NULL,
        payload BLOB NOT NULL,
        revision INTEGER NOT NULL,
        updated_at TEXT NOT NULL
    );
"#;

/// Setting that names the key of this database in the vault. Each one has its own, so a copy or a
/// test folder never shares the key of the user.
const KEY_ACCOUNT_SETTING: &str = "console_key_account";

const PLAIN_FORMAT: i64 = 0;

/// How often a vault that failed is tried again. Some ask the user to unlock them.
const VAULT_RETRY: Duration = Duration::from_secs(300);

/// Where the consoles live. It can be sent to the thread that will read and write them.
#[derive(Clone)]
pub struct ConsoleSource {
    pub path: PathBuf,
    pub secrets: Arc<dyn SecretStore>,
}

/// Everything about a console that could be sensitive. This is what gets encrypted.
#[derive(Serialize, Deserialize)]
struct Payload {
    title: String,
    sql: String,
    cursor: usize,
    file: Option<ConsoleFile>,
}

/// Row a console was read from or written to. Another window may have changed it since then.
#[derive(Clone, Copy)]
struct Row {
    id: Uuid,
    revision: i64,
}

/// Remembers the open consoles, encrypted with a key that only exists in the OS vault.
///
/// It reads the vault and writes to disk, so it must never be used from the UI thread. Rows it
/// could not read, or that another window has changed, are never overwritten nor deleted.
pub struct ConsoleStore {
    conn: Connection,
    path: PathBuf,
    secrets: Arc<dyn SecretStore>,
    key_account: String,
    cipher: Option<ConsoleCipher>,
    last_vault_attempt: Option<Instant>,
    rows: HashMap<Uuid, Row>,
    /// Encrypted rows that a vault in working order has no key for.
    discardable: usize,
    /// Consoles already reported as not saved.
    withheld: HashSet<Uuid>,
    warned_not_encrypted: bool,
    /// Plain text was replaced but the write-ahead log may still hold it.
    pending_scrub: bool,
}

impl ConsoleStore {
    /// The database must have been opened before with `AppStore`, which creates its tables.
    pub fn open(source: &ConsoleSource) -> Result<Self, StorageError> {
        let conn = Connection::open(&source.path)?;
        conn.busy_timeout(Duration::from_secs(5))?;
        // Freed pages are overwritten with zeros: no old text stays behind.
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA secure_delete = ON;")?;
        let key_account = key_account(&conn)?;
        Ok(Self {
            key_account,
            conn,
            path: source.path.clone(),
            secrets: Arc::clone(&source.secrets),
            cipher: None,
            last_vault_attempt: None,
            rows: HashMap::new(),
            discardable: 0,
            withheld: HashSet::new(),
            warned_not_encrypted: false,
            pending_scrub: false,
        })
    }

    /// Reads the consoles of the last session.
    pub fn restore(&mut self) -> Result<RestoredConsoles, StorageError> {
        let mut restored = RestoredConsoles::default();
        let has_plain_rows = self.count(PLAIN_FORMAT)? > 0;
        self.open_vault(has_plain_rows, &mut restored.notices)?;

        let mut stmt = self.conn.prepare(
            "SELECT id, is_active, connection_id, format, payload, revision
             FROM consoles ORDER BY position, updated_at",
        )?;
        let mut rows = stmt.query([])?;
        let mut unreadable = 0;
        while let Some(row) = rows.next()? {
            let connection_id: Option<String> = row.get(2)?;
            let format: i64 = row.get(3)?;
            let bytes: Vec<u8> = row.get(4)?;
            let id = Uuid::parse_str(&row.get::<_, String>(0)?).ok();
            let payload = id.and_then(|id| self.read_payload(id, format, bytes));
            let (Some(id), Some(payload)) = (id, payload) else {
                // Without a key the notice about the vault already counts them.
                if format != ENCRYPTED_FORMAT || self.cipher.is_some() {
                    unreadable += 1;
                }
                continue;
            };
            let revision = row.get(5)?;
            self.rows.insert(id, Row { id, revision });
            if row.get::<_, i64>(1)? != 0 {
                restored.active = Some(id);
            }
            restored.consoles.push(SavedConsole {
                id,
                title: payload.title,
                sql: payload.sql,
                cursor: payload.cursor,
                connection_id: connection_id.and_then(|c| Uuid::parse_str(&c).ok()),
                file: payload.file,
            });
        }
        if unreadable > 0 {
            restored.notices.push(ConsoleNotice::Unreadable {
                consoles: unreadable,
            });
        }
        restored.discardable = self.discardable;
        Ok(restored)
    }

    /// Writes what changed, all or nothing.
    pub fn save(&mut self, batch: &ConsoleBatch) -> Result<Vec<ConsoleNotice>, StorageError> {
        let mut notices = Vec::new();
        self.follow_key_account()?;
        let retry = self
            .last_vault_attempt
            .is_none_or(|at| at.elapsed() >= VAULT_RETRY);
        // Opening the app without writing anything leaves no trace in the vault.
        if self.cipher.is_none() && retry && !batch.changed.is_empty() {
            self.open_vault(true, &mut notices)?;
        }

        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        if stored_key_account(&tx)? != self.key_account {
            // Encrypted with the previous key, nobody could read them later.
            return Err(StorageError::ConsolesChanged);
        }
        let mut rows = self.rows.clone();
        for console in &batch.changed {
            if self.cipher.is_none() && redact_sql_secrets(&console.sql) != console.sql {
                // The last version without the password stays as it was.
                if self.withheld.insert(console.id) {
                    notices.push(ConsoleNotice::SecretNotSaved {
                        title: console.title.clone(),
                    });
                }
                continue;
            }
            self.withheld.remove(&console.id);
            let row = self.write_console(console, rows.get(&console.id).copied())?;
            rows.insert(console.id, row);
        }
        for id in &batch.closed {
            self.withheld.remove(id);
            if let Some(row) = rows.remove(id) {
                tx.execute(
                    "DELETE FROM consoles WHERE id = ?1 AND revision = ?2",
                    params![row.id.to_string(), row.revision],
                )?;
            }
        }
        tx.execute("UPDATE consoles SET is_active = 0 WHERE is_active <> 0", [])?;
        for (position, id) in batch.order.iter().enumerate() {
            if let Some(row) = rows.get(id) {
                tx.execute(
                    "UPDATE consoles SET position = ?1, is_active = ?2 WHERE id = ?3",
                    params![
                        position as i64,
                        i64::from(batch.active == Some(*id)),
                        row.id.to_string()
                    ],
                )?;
            }
        }
        tx.commit()?;
        self.rows = rows;
        self.scrub()?;
        Ok(notices)
    }

    /// Consoles whose current text is not saved because it has a password and cannot be encrypted.
    pub fn withheld(&self) -> Vec<Uuid> {
        self.withheld.iter().copied().collect()
    }

    fn write_console(
        &self,
        console: &SavedConsole,
        known: Option<Row>,
    ) -> Result<Row, StorageError> {
        if let Some(row) = known {
            let (format, bytes) = self.payload_for(row.id, console)?;
            let updated = self.conn.execute(
                "UPDATE consoles SET connection_id = ?1, format = ?2, payload = ?3,
                        revision = revision + 1, updated_at = ?4
                 WHERE id = ?5 AND revision = ?6",
                params![
                    console.connection_id.map(|id| id.to_string()),
                    format,
                    bytes,
                    Utc::now().to_rfc3339(),
                    row.id.to_string(),
                    row.revision,
                ],
            )?;
            if updated == 1 {
                return Ok(Row {
                    id: row.id,
                    revision: row.revision + 1,
                });
            }
        }
        // New, or changed by another window: its text goes to a row of its own.
        let taken = known.is_some() || self.row_exists(console.id)?;
        let id = if taken { Uuid::new_v4() } else { console.id };
        let (format, bytes) = self.payload_for(id, console)?;
        self.conn.execute(
            "INSERT INTO consoles (id, connection_id, format, payload, revision, updated_at)
             VALUES (?1, ?2, ?3, ?4, 1, ?5)",
            params![
                id.to_string(),
                console.connection_id.map(|id| id.to_string()),
                format,
                bytes,
                Utc::now().to_rfc3339(),
            ],
        )?;
        Ok(Row { id, revision: 1 })
    }

    fn row_exists(&self, id: Uuid) -> Result<bool, StorageError> {
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM consoles WHERE id = ?1",
                params![id.to_string()],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    fn payload_for(
        &self,
        row: Uuid,
        console: &SavedConsole,
    ) -> Result<(i64, Vec<u8>), StorageError> {
        let payload = Payload {
            title: console.title.clone(),
            sql: console.sql.clone(),
            cursor: console.cursor,
            file: console.file.clone(),
        };
        let plain = serde_json::to_vec(&payload)
            // The detail could quote the text of the console.
            .map_err(|_| StorageError::CorruptData("no se pudo preparar una consola".into()))?;
        Ok(match &self.cipher {
            Some(cipher) => (ENCRYPTED_FORMAT, cipher.seal(row, &plain)?),
            None => (PLAIN_FORMAT, plain),
        })
    }

    fn read_payload(&self, row: Uuid, format: i64, bytes: Vec<u8>) -> Option<Payload> {
        let plain = match format {
            PLAIN_FORMAT => bytes,
            ENCRYPTED_FORMAT => self.cipher.as_ref()?.open(row, &bytes)?,
            _ => return None,
        };
        serde_json::from_slice(&plain).ok()
    }

    /// Gets the key from the vault. `create` makes one if there is something to encrypt with it
    /// and nothing depends on a previous one.
    fn open_vault(
        &mut self,
        create: bool,
        notices: &mut Vec<ConsoleNotice>,
    ) -> Result<(), StorageError> {
        self.last_vault_attempt = Some(Instant::now());
        let encrypted = self.count(ENCRYPTED_FORMAT)?;
        self.discardable = 0;
        self.cipher = match ConsoleCipher::load(self.secrets.as_ref(), &self.key_account) {
            Ok(StoredKey::Ready(cipher)) => {
                self.discardable = discard::unreadable_rows(&self.conn, Some(&cipher))?.len();
                Some(cipher)
            }
            // A new key would leave those rows unreadable for good even if the old one came back.
            // Only the user can give them up.
            Ok(_) if encrypted > 0 => {
                self.discardable = encrypted;
                None
            }
            Ok(StoredKey::Invalid) => None,
            Ok(StoredKey::Missing) if !create => {
                self.last_vault_attempt = None;
                return Ok(());
            }
            Ok(StoredKey::Missing) => {
                ConsoleCipher::create(self.secrets.as_ref(), &self.key_account).ok()
            }
            Err(_) => None,
        };
        if self.cipher.is_some() {
            return self.encrypt_plain_rows(notices);
        }
        if !self.warned_not_encrypted {
            self.warned_not_encrypted = true;
            if encrypted > 0 {
                notices.push(ConsoleNotice::KeyUnavailable {
                    consoles: encrypted,
                });
            }
            notices.push(ConsoleNotice::NotEncrypted);
        }
        Ok(())
    }

    /// Another window may have changed the key. Writing with the old one would lose the text.
    fn follow_key_account(&mut self) -> Result<(), StorageError> {
        let current = stored_key_account(&self.conn)?;
        if current != self.key_account {
            self.key_account = current;
            self.cipher = None;
            self.last_vault_attempt = None;
        }
        Ok(())
    }

    fn count(&self, format: i64) -> Result<usize, StorageError> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM consoles WHERE format = ?1",
            params![format],
            |row| row.get(0),
        )?;
        Ok(count as usize)
    }

    fn encrypt_plain_rows(&mut self, notices: &mut Vec<ConsoleNotice>) -> Result<(), StorageError> {
        let Some(cipher) = &self.cipher else {
            return Ok(());
        };
        let mut consoles = 0;
        // Without plain rows nobody has to stop writing.
        if self.count(PLAIN_FORMAT)? > 0 {
            // It takes the write lock first: SQLite does not wait for others in a transaction that
            // has already read.
            let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
            let plain = tx
                .prepare("SELECT id, payload FROM consoles WHERE format = ?1")?
                .query_map(params![PLAIN_FORMAT], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<Result<Vec<(String, Vec<u8>)>, _>>()?;
            for (id, bytes) in plain {
                let Ok(row) = Uuid::parse_str(&id) else {
                    continue;
                };
                // The revision stays: the text is the same one that other windows know.
                consoles += tx.execute(
                    "UPDATE consoles SET format = ?1, payload = ?2 WHERE id = ?3",
                    params![ENCRYPTED_FORMAT, cipher.seal(row, &bytes)?, id],
                )?;
            }
            tx.commit()?;
        }
        if consoles > 0 {
            notices.push(ConsoleNotice::NowEncrypted { consoles });
        }
        // Checked even without plain rows: closing the app may have cut a previous attempt.
        self.pending_scrub = true;
        self.scrub()
    }

    /// Empties the write-ahead log, which still holds the pages as they were before. If another
    /// connection is using it, it is tried again on the next save.
    fn scrub(&mut self) -> Result<(), StorageError> {
        if self.pending_scrub {
            let busy: i64 = self
                .conn
                .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))?;
            self.pending_scrub = busy != 0;
        }
        Ok(())
    }
}

fn key_account(conn: &Connection) -> Result<String, StorageError> {
    let new = new_key_account();
    conn.execute(
        "INSERT OR IGNORE INTO app_settings (key, value) VALUES (?1, ?2)",
        params![KEY_ACCOUNT_SETTING, new],
    )?;
    stored_key_account(conn)
}

fn new_key_account() -> String {
    format!("consoles:{}", Uuid::new_v4())
}

fn stored_key_account(conn: &Connection) -> Result<String, StorageError> {
    Ok(conn.query_row(
        "SELECT value FROM app_settings WHERE key = ?1",
        params![KEY_ACCOUNT_SETTING],
        |row| row.get(0),
    )?)
}

#[cfg(test)]
mod tests;
