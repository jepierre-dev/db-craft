//! Passwords that version 0.1.0 leaves in plain text, inside connection URLs and in the SQL
//! history, also in its errors. It can still open a database already updated, so every start looks for them.

use dbcraft_core::{redact_sql_error, redact_sql_secrets, split_url_password};
use rusqlite::params;
use uuid::Uuid;

use super::AppStore;
use crate::error::StorageError;

#[cfg(test)]
mod tests;

/// `user_version` while there may be plain text to remove, also as leftovers in the file.
const PENDING: i64 = 0;
/// Version 1 did not look at the errors of the history.
const CLEAN: i64 = 2;

pub(super) struct UrlWithPassword {
    pub connection_id: String,
    url: String,
    without_password: String,
    pub password: String,
}

impl AppStore {
    /// Moves the passwords of the URLs to the credential vault and masks those of the history.
    /// Whatever fails is left as it was and tried again on the next start: it must neither lose
    /// a password nor keep the user from opening the app.
    pub(super) fn protect_plaintext_secrets(&self) {
        let _ = self.try_to_protect();
    }

    fn try_to_protect(&self) -> Result<(), StorageError> {
        let found = self.urls_with_password()?;
        let version: i64 = self
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version >= CLEAN {
            if found.is_empty() {
                return Ok(());
            }
            // Before touching anything: if the app is cut halfway, the next start still knows
            // that the file has to be cleaned.
            self.conn.pragma_update(None, "user_version", PENDING)?;
        }

        let mut changed = self.redact_history()?;
        let mut all_moved = true;
        for item in &found {
            match self.move_to_vault(item) {
                Ok(()) => changed = true,
                Err(_) => all_moved = false,
            }
        }
        // With nothing changed and the vault still down, there is nothing new to clean.
        if (changed || all_moved) && self.erase_leftovers()? && all_moved {
            self.conn.pragma_update(None, "user_version", CLEAN)?;
        }
        Ok(())
    }

    /// Reads only the URLs, so that a damaged connection does not stop the others.
    pub(super) fn urls_with_password(&self) -> Result<Vec<UrlWithPassword>, StorageError> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, url FROM connections WHERE url IS NOT NULL")?;
        let rows = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<(String, String)>, _>>()?;
        let with_password = rows.into_iter().filter_map(|(connection_id, url)| {
            let (without_password, password) = split_url_password(&url);
            Some(UrlWithPassword {
                connection_id,
                url,
                without_password,
                password: password?,
            })
        });
        Ok(with_password.collect())
    }

    /// The vault goes first: if it fails, the row keeps the only copy of the password.
    fn move_to_vault(&self, item: &UrlWithPassword) -> Result<(), StorageError> {
        let id = Uuid::parse_str(&item.connection_id)
            .map_err(|err| StorageError::CorruptData(err.to_string()))?;
        // Somebody may have saved it since it was read, with another password.
        let _lock = self.lock_connection(id)?;
        let sql = "SELECT EXISTS (SELECT 1 FROM connections WHERE id = ?1 AND url = ?2)";
        let is_the_same: bool =
            self.conn
                .query_row(sql, params![item.connection_id, item.url], |row| row.get(0))?;
        if !is_the_same {
            return Err(StorageError::ConnectionChanged);
        }
        if !item.password.is_empty() {
            self.secrets.set_password(id, &item.password)?;
        }
        self.conn.execute(
            "UPDATE connections SET url = ?1, has_password = MAX(has_password, ?2)
             WHERE id = ?3 AND url = ?4",
            params![
                item.without_password,
                i64::from(!item.password.is_empty()),
                item.connection_id,
                item.url
            ],
        )?;
        Ok(())
    }

    fn redact_history(&self) -> Result<bool, StorageError> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, sql, error_message FROM query_history")?;
        let rows = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<Result<Vec<(i64, String, Option<String>)>, _>>()?;
        let mut changed = false;
        for (id, sql, error) in rows {
            let clean_sql = redact_sql_secrets(&sql);
            // The statement tells which passwords to look for, so both change together.
            let clean_error = error.as_deref().map(|e| redact_sql_error(&sql, e));
            if clean_sql != sql || clean_error != error {
                self.conn.execute(
                    "UPDATE query_history SET sql = ?1, error_message = ?2 WHERE id = ?3",
                    params![clean_sql, clean_error, id],
                )?;
                changed = true;
            }
        }
        Ok(changed)
    }

    /// Rewrites the file and empties the write-ahead log, so that no old page keeps the plain
    /// text. Returns `false` if another program was using the log and it could not be emptied.
    fn erase_leftovers(&self) -> Result<bool, StorageError> {
        self.conn.execute_batch("VACUUM")?;
        let busy: i64 = self
            .conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))?;
        Ok(busy == 0)
    }
}
