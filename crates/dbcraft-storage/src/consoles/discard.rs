//! Giving up the consoles whose key is lost, so that the rest can be encrypted again.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::path::Path;

use super::*;

impl ConsoleStore {
    /// How many consoles could be discarded. It is zero while the vault is locked or failing: a
    /// key that cannot be read is not a lost key.
    pub fn discardable(&self) -> usize {
        self.discardable
    }

    /// Writes the unreadable consoles, still encrypted, to a file of their own. It is a local
    /// database like any other: if the key ever comes back, opening it brings them back.
    pub fn copy_unreadable(&self, target: &Path) -> Result<(), StorageError> {
        let refuse = |reason: &str| StorageError::Io(std::io::Error::other(reason.to_string()));
        let name = target
            .file_name()
            .ok_or_else(|| refuse("falta el nombre del archivo"))?;
        if self.is_own_file(target, name) {
            return Err(refuse(
                "es el archivo que usa DB Craft; elige otro nombre o carpeta",
            ));
        }
        let account = stored_key_account(&self.conn)?;
        let key = ConsoleCipher::load(self.secrets.as_ref(), &account)?.cipher();
        let rows = unreadable_rows(&self.conn, key.as_ref())?;

        // Renamed at the end: a full disk never leaves half a copy that looks complete.
        let temporary = target.with_file_name(format!(
            ".{}.{}.tmp",
            name.to_string_lossy(),
            Uuid::new_v4().simple()
        ));
        let written = self
            .write_copy(&temporary, &account, &rows)
            .and_then(|()| Ok(std::fs::rename(&temporary, target)?));
        if written.is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
        written
    }

    /// Deletes the consoles that cannot be read and moves the others to a new key, all or
    /// nothing. `expected` is how many the user agreed to lose. Returns how many were deleted:
    /// zero when the key has come back and there was nothing to give up.
    pub fn discard_unreadable(&mut self, expected: usize) -> Result<usize, StorageError> {
        self.follow_key_account()?;
        self.discardable = 0;
        let old = ConsoleCipher::load(self.secrets.as_ref(), &self.key_account)?.cipher();
        self.discardable = unreadable_rows(&self.conn, old.as_ref())?.len();
        if self.discardable == 0 {
            self.last_vault_attempt = None;
            return Ok(0);
        }
        if self.discardable != expected {
            return Err(StorageError::ConsolesChanged);
        }

        // Under another name, so the previous key is still there if anything fails, and the copy
        // of the consoles keeps pointing to its own.
        let account = new_key_account();
        let replaced = ConsoleCipher::create(self.secrets.as_ref(), &account).and_then(|new| {
            self.move_to_key(old.as_ref(), &new, &account, expected)?;
            Ok(new)
        });
        match replaced {
            Ok(new) => {
                self.key_account = account;
                self.cipher = Some(new);
                self.discardable = 0;
                self.pending_scrub = true;
                // The consoles are safe already: if this fails, the next save tries again.
                let _ = self.scrub();
                Ok(expected)
            }
            Err(err) => {
                // Unless the database says otherwise, nobody uses the new key.
                if stored_key_account(&self.conn).is_ok_and(|current| current != account) {
                    let _ = self.secrets.delete_secret(&account);
                }
                Err(err)
            }
        }
    }

    fn move_to_key(
        &self,
        old: Option<&ConsoleCipher>,
        new: &ConsoleCipher,
        account: &str,
        expected: usize,
    ) -> Result<(), StorageError> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        // Nobody can write from here on, so what is checked now is what gets deleted.
        let lost = unreadable_rows(&tx, old)?;
        if lost.len() != expected || stored_key_account(&tx)? != self.key_account {
            return Err(StorageError::ConsolesChanged);
        }
        for id in &lost {
            tx.execute("DELETE FROM consoles WHERE id = ?1", params![id])?;
        }
        for (id, format, bytes) in stored_rows(&tx)? {
            let Ok(row) = Uuid::parse_str(&id) else {
                continue;
            };
            let plain = match format {
                PLAIN_FORMAT => Some(bytes),
                ENCRYPTED_FORMAT => old.and_then(|key| key.open(row, &bytes)),
                // Written by a newer version, which knows what to do with it.
                _ => continue,
            };
            let plain = plain.ok_or(StorageError::ConsolesChanged)?;
            // The revision stays: the text is the same one that other windows know.
            tx.execute(
                "UPDATE consoles SET format = ?1, payload = ?2 WHERE id = ?3",
                params![ENCRYPTED_FORMAT, new.seal(row, &plain)?, id],
            )?;
        }
        tx.execute(
            "UPDATE app_settings SET value = ?1 WHERE key = ?2",
            params![account, KEY_ACCOUNT_SETTING],
        )?;
        tx.commit()?;
        Ok(())
    }

    fn write_copy(
        &self,
        path: &Path,
        account: &str,
        ids: &HashSet<String>,
    ) -> Result<(), StorageError> {
        let copy = Connection::open(path)?;
        copy.execute_batch(CONSOLES_SCHEMA)?;
        copy.execute_batch(
            "CREATE TABLE app_settings (key TEXT PRIMARY KEY, value TEXT NOT NULL)",
        )?;
        let tx = copy.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO app_settings (key, value) VALUES (?1, ?2)",
            params![KEY_ACCOUNT_SETTING, account],
        )?;
        let columns =
            "id, position, is_active, connection_id, format, payload, revision, updated_at";
        let mut read = self
            .conn
            .prepare(&format!("SELECT {columns} FROM consoles WHERE id = ?1"))?;
        for id in ids {
            let values = read.query_row(params![id], |row| {
                (0..8)
                    .map(|i| row.get::<_, rusqlite::types::Value>(i))
                    .collect::<Result<Vec<_>, _>>()
            })?;
            tx.execute(
                &format!(
                    "INSERT INTO consoles ({columns}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)"
                ),
                rusqlite::params_from_iter(values),
            )?;
        }
        tx.commit()?;
        copy.close().map_err(|(_, err)| err)?;
        Ok(())
    }

    /// True for the database in use and the files SQLite keeps next to it.
    fn is_own_file(&self, target: &Path, name: &OsStr) -> bool {
        let folder = |path: &Path| {
            let parent = path.parent().filter(|p| !p.as_os_str().is_empty());
            std::fs::canonicalize(parent.unwrap_or(Path::new("."))).ok()
        };
        let own = self.path.file_name().unwrap_or_default().to_string_lossy();
        let name = name.to_string_lossy().to_lowercase();
        folder(target) == folder(&self.path) && name.starts_with(&own.to_lowercase())
    }
}

/// Rows encrypted by this version that the key does not open, or all of them without a key.
pub(super) fn unreadable_rows(
    conn: &Connection,
    key: Option<&ConsoleCipher>,
) -> Result<HashSet<String>, StorageError> {
    let opens = |id: &str, bytes: &[u8]| {
        let row = Uuid::parse_str(id).ok()?;
        key?.open(row, bytes)
    };
    Ok(stored_rows(conn)?
        .into_iter()
        .filter(|(id, format, bytes)| *format == ENCRYPTED_FORMAT && opens(id, bytes).is_none())
        .map(|(id, _, _)| id)
        .collect())
}

fn stored_rows(conn: &Connection) -> Result<Vec<(String, i64, Vec<u8>)>, StorageError> {
    Ok(conn
        .prepare("SELECT id, format, payload FROM consoles")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<Result<_, _>>()?)
}

#[cfg(test)]
mod tests;
