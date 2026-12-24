//! What the application puts in order when it starts: the secrets that earlier versions left
//! where they should not be.

use uuid::Uuid;

use super::{tunnel_target, AppStore};
use crate::error::StorageError;

#[cfg(test)]
mod tests;

impl AppStore {
    /// Puts everything in order if the vault is not needed. Otherwise it does nothing, and returns
    /// the connections that nobody should use until another thread ends `protect_secrets`.
    pub fn protect_without_vault(&self) -> Option<Vec<Uuid>> {
        let waiting = self.waiting_for_vault();
        if let Ok(None) = waiting {
            self.protect_secrets();
            return None;
        }
        // What cannot be read is not going to be opened either.
        Some(waiting.ok().flatten().unwrap_or_default())
    }

    /// What fails is tried again on the next start: it must not keep the user from the app.
    pub fn protect_secrets(&self) {
        self.protect_plaintext_secrets();
        self.protect_tunnels();
    }

    fn waiting_for_vault(&self) -> Result<Option<Vec<Uuid>>, StorageError> {
        let urls = self.urls_with_password()?.into_iter();
        let mut ids: Vec<String> = urls
            .filter(|found| !found.password.is_empty())
            .map(|found| found.connection_id)
            .collect();
        ids.extend(tunnel_target::unprotected(&self.conn)?);
        // The vault may still keep passwords of tunnels that were removed.
        ids.extend(tunnel_target::with_deleted_tunnel(&self.conn)?);
        let sql = "SELECT EXISTS (SELECT 1 FROM deleted_tunnels)";
        let some_deleted: bool = self.conn.query_row(sql, [], |row| row.get(0))?;
        let is_needed = some_deleted || !ids.is_empty();
        let ids = ids.iter().filter_map(|id| Uuid::parse_str(id).ok());
        Ok(is_needed.then(|| ids.collect()))
    }
}
