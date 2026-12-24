//! The part of a saved connection that goes to the vault: which accounts it uses, and what has to
//! change in them. Nobody else decides it. The vault may wait for the user as long as it likes,
//! so nothing here holds the database.
//!
//! The password of a connection with a tunnel is in an account that the versions before 0.3.0 do
//! not know: they would send it to the server without the tunnel.

use std::sync::Arc;

use dbcraft_core::{ConnectionConfig, EngineKind};
use uuid::Uuid;

use crate::error::StorageError;
use crate::secrets::{password_account, SecretStore};
use crate::ssh;
use crate::store::ConnectionVersion;

#[cfg(test)]
mod tests;

pub(crate) fn tunnel_password_account(id: Uuid) -> String {
    format!("tunnel-database:{id}")
}

/// What a saved row says about where its secrets are.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Stored {
    has_tunnel: bool,
    /// Saved with its real destination apart, and so with its password apart too.
    has_target: bool,
    /// With a tunnel, it is about the account that earlier versions use.
    has_password: bool,
    ssh_accounts: Vec<String>,
}

impl Stored {
    pub fn new(id: Uuid, ssh: Option<&str>, has_target: bool, has_password: bool) -> Self {
        let ssh_accounts = match ssh::decode(ssh) {
            Ok(tunnel) => tunnel
                .and_then(|t| ssh::account(id, &t))
                .into_iter()
                .collect(),
            // It could have been any, and saving is the way to repair it.
            Err(_) => ssh::accounts(id).to_vec(),
        };
        Self {
            has_tunnel: ssh.is_some(),
            has_target: ssh.is_some() && has_target,
            has_password,
            ssh_accounts,
        }
    }

    pub fn has_tunnel(&self) -> bool {
        self.has_tunnel
    }
}

/// Reads the secrets of the connections, and nothing else.
#[derive(Clone)]
pub struct SecretReader(Arc<dyn SecretStore>);

impl SecretReader {
    pub fn new(secrets: Arc<dyn SecretStore>) -> Self {
        Self(secrets)
    }

    /// Whether `config` lacks something that may be in the vault.
    pub fn are_missing(config: &ConnectionConfig) -> bool {
        let tunnel = config.ssh.as_ref();
        let uses_secret = tunnel.is_some_and(|s| ssh::account(config.id, s).is_some());
        config.engine != EngineKind::Sqlite && config.password.is_none()
            || uses_secret && config.ssh_secret.is_none()
    }

    /// Adds the stored secrets that `config` does not bring. `version` says where they are.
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
            hydrated.password = load_password(&*self.0, config.id, version.stored.as_ref())?;
        }
        let tunnel = config.ssh.as_ref();
        let account = tunnel.and_then(|s| ssh::account(config.id, s));
        if let (None, Some(account)) = (&hydrated.ssh_secret, account) {
            hydrated.ssh_secret = self.0.get_secret(&account)?;
        }
        Ok(hydrated)
    }
}

fn load_password(
    secrets: &dyn SecretStore,
    id: Uuid,
    stored: Option<&Stored>,
) -> Result<Option<String>, StorageError> {
    if stored.is_some_and(|s| s.has_target) {
        return secrets.get_secret(&tunnel_password_account(id));
    }
    let password = secrets.get_password(id)?;
    // The application may have just moved it.
    if password.is_none() && stored.is_some_and(|s| s.has_tunnel) {
        return secrets.get_secret(&tunnel_password_account(id));
    }
    Ok(password)
}

/// Takes the stored password to the account where it belongs now.
struct Move {
    from: Stored,
    to: String,
}

/// What the vault has to do to save or delete a connection.
#[derive(Default)]
pub(crate) struct SecretChanges {
    id: Uuid,
    set: Vec<(String, String)>,
    moved: Option<Move>,
    delete: Vec<String>,
    /// To delete once the row is saved: until then, it is where the row says that they are.
    pub leftovers: Vec<String>,
    has_tunnel: bool,
    /// Some secret is deleted without the user having asked for it.
    pub forgets: bool,
    /// The connection has a password, as far as it is known without asking.
    has_password: bool,
}

impl SecretChanges {
    /// A secret left blank stays as it was. But if `before` was left halfway, nobody knows which
    /// destination it was for, and it is forgotten: the user has to type it again.
    pub fn to_save(config: &ConnectionConfig, before: &ConnectionVersion) -> Self {
        fn typed(secret: &Option<String>) -> Option<String> {
            secret.clone().filter(|s| !s.is_empty())
        }
        let (id, has_tunnel) = (config.id, config.ssh.is_some());
        let stored = before.stored.as_ref();
        let mut changes = Self {
            id,
            has_tunnel,
            ..Self::default()
        };

        let current = config.ssh.as_ref().and_then(|s| ssh::account(id, s));
        if let Some(account) = &current {
            match typed(&config.ssh_secret) {
                Some(secret) => changes.set.push((account.clone(), secret)),
                None if !before.is_settled() => {
                    changes.delete.push(account.clone());
                    changes.forgets = true;
                }
                None => {}
            }
        }
        let used = stored.into_iter().flat_map(|s| &s.ssh_accounts);
        let unused = used.filter(|account| current.as_ref() != Some(account));
        match has_tunnel {
            true => changes.delete.extend(unused.cloned()),
            // The next start tries again with all the secrets of a tunnel that is gone.
            false => changes.leftovers.extend(unused.cloned()),
        }

        let account = match has_tunnel {
            true => tunnel_password_account(id),
            false => password_account(id),
        };
        match (typed(&config.password), stored) {
            (Some(password), _) => {
                changes.set.push((account, password));
                changes.has_password = true;
            }
            _ if !before.is_settled() => {
                changes.delete.push(account);
                changes.forgets = true;
            }
            (None, Some(from)) if from.has_target != has_tunnel => {
                let from = from.clone();
                changes.moved = Some(Move { from, to: account });
            }
            (None, Some(from)) => changes.has_password = from.has_password,
            (None, None) => {}
        }
        match stored {
            Some(s) if has_tunnel && (s.has_password || !s.has_target) => {
                changes.leftovers.push(password_account(id));
            }
            Some(s) if !has_tunnel && s.has_tunnel => {
                changes.leftovers.push(tunnel_password_account(id));
            }
            _ => {}
        }
        changes
    }

    /// The ones in use go first: if the vault fails right away, nothing has been lost.
    pub fn to_delete(id: Uuid, stored: Option<&Stored>) -> Self {
        let mut delete = stored.map_or_else(Vec::new, |s| s.ssh_accounts.clone());
        let mut passwords = [password_account(id), tunnel_password_account(id)];
        if stored.is_some_and(|s| s.has_target) {
            passwords.reverse();
        }
        delete.extend(passwords);
        delete.extend(ssh::accounts(id));
        let mut seen = std::collections::HashSet::new();
        delete.retain(|account| seen.insert(account.clone()));
        Self {
            id,
            delete,
            ..Self::default()
        }
    }

    /// Whether the vault has to be bothered.
    pub fn need_vault(&self) -> bool {
        self.moved.is_some()
            || !(self.set.is_empty() && self.delete.is_empty() && self.leftovers.is_empty())
    }

    /// The accounts that only a connection with a tunnel uses.
    pub fn to_forget_tunnel(id: Uuid) -> Self {
        let mut delete = ssh::accounts(id).to_vec();
        delete.push(tunnel_password_account(id));
        Self {
            id,
            delete,
            ..Self::default()
        }
    }

    /// Everything but the leftovers. Returns what the row has to say in `has_password`.
    pub fn apply(&self, secrets: &dyn SecretStore) -> Result<bool, StorageError> {
        for (account, secret) in &self.set {
            secrets.set_secret(account, secret)?;
        }
        let moved = match &self.moved {
            Some(moved) => moved.apply(secrets, self.id)?,
            None => false,
        };
        let mut unused = self.delete.iter();
        unused.try_for_each(|account| secrets.delete_secret(account))?;
        Ok(match self.has_tunnel {
            // The next start looks for it if it is still there.
            true => !self.leftovers.is_empty(),
            false => self.has_password || moved,
        })
    }
}

impl Move {
    fn apply(&self, secrets: &dyn SecretStore, id: Uuid) -> Result<bool, StorageError> {
        match load_password(secrets, id, Some(&self.from)) {
            Ok(Some(password)) => secrets.set_secret(&self.to, &password).map(|()| true),
            // One typed in an earlier version was never meant for this destination.
            Ok(None) => secrets.delete_secret(&self.to).map(|()| false),
            Err(err) if self.from.has_password || self.from.has_target => Err(err),
            // Without a vault, connections that need no password can still be saved.
            Err(_) => Ok(false),
        }
    }
}
