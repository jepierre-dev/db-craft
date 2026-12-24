//! Where the connections with an SSH tunnel really go.
//!
//! The versions before 0.3.0 do not know about tunnels and would open these connections
//! directly, with the password. So the columns they read hold a name that never resolves and
//! that explains why, and the real destination is in a column they do not know. The password of
//! the database is in an account of the vault they do not know either.
//!
//! Those versions can also save the connection. The tunnel and its destination survive, since
//! they leave alone the columns they do not know, and the next start puts everything back.

use dbcraft_core::{split_url_password, ConnectionConfig};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::AppStore;
use crate::error::StorageError;
use crate::ssh;

#[cfg(test)]
mod tests;

/// `.invalid` is reserved and never resolves (RFC 2606).
const NO_HOST: &str = "conexion-con-tunel-ssh.abrir-con-db-craft-0-3-o-posterior.invalid";
/// No server can listen here, so it does not connect even where every name resolves.
const NO_PORT: u16 = 0;

/// The versions before 0.3.0 only delete the row and the password they know.
const DELETED_TUNNELS: &str = "
    CREATE TABLE IF NOT EXISTS deleted_tunnels (connection_id TEXT PRIMARY KEY);

    CREATE TRIGGER IF NOT EXISTS remember_deleted_tunnel
    AFTER DELETE ON connections WHEN OLD.ssh_config IS NOT NULL
    BEGIN
        INSERT OR IGNORE INTO deleted_tunnels (connection_id) VALUES (OLD.id);
    END;";

#[derive(Serialize, Deserialize)]
struct Target {
    host: Option<String>,
    port: Option<u16>,
    url: Option<String>,
}

/// The destination as it is saved.
pub(super) struct Columns {
    pub host: Option<String>,
    pub port: Option<u16>,
    pub url: Option<String>,
    pub tunnel_target: Option<String>,
}

impl Columns {
    pub fn of(config: &ConnectionConfig) -> Result<Self, StorageError> {
        let (host, port, url) = (config.host.clone(), config.port, config.url.clone());
        if config.ssh.is_none() {
            return Ok(Self {
                host,
                port,
                url,
                tunnel_target: None,
            });
        }
        let target = serde_json::to_string(&Target { host, port, url }).map_err(unreadable)?;
        Ok(Self {
            host: Some(NO_HOST.to_string()),
            port: Some(NO_PORT),
            url: None,
            tunnel_target: Some(target),
        })
    }
}

fn unreadable(err: serde_json::Error) -> StorageError {
    StorageError::CorruptData(format!("destino del túnel SSH: {err}"))
}

/// Puts the real destination in a connection just read. Whatever an earlier version wrote in the
/// columns it knows is ignored: it is not where the user wanted to go through the tunnel.
pub(super) fn restore(
    config: &mut ConnectionConfig,
    tunnel_target: Option<&str>,
) -> Result<(), StorageError> {
    let (Some(_), Some(stored)) = (&config.ssh, tunnel_target) else {
        return Ok(());
    };
    let target: Target = serde_json::from_str(stored).map_err(unreadable)?;
    (config.host, config.port, config.url) = (target.host, target.port, target.url);
    Ok(())
}

pub(super) fn init(conn: &Connection) -> Result<(), StorageError> {
    Ok(conn.execute_batch(DELETED_TUNNELS)?)
}

fn account(id: Uuid) -> String {
    format!("tunnel-database:{id}")
}

/// What decides in which account the password of a saved connection is.
#[derive(Clone, Copy)]
pub(super) struct Stored {
    /// Saved with its real destination apart.
    has_target: bool,
    has_tunnel: bool,
    has_password: bool,
}

impl Stored {
    pub(super) fn has_tunnel(&self) -> bool {
        self.has_tunnel
    }
}

impl AppStore {
    pub(super) fn stored(&self, id: Uuid) -> Result<Option<Stored>, StorageError> {
        let sql = "SELECT ssh_config IS NOT NULL, tunnel_target IS NOT NULL, has_password
                   FROM connections WHERE id = ?1";
        let row = self.conn.query_row(sql, params![id.to_string()], |row| {
            let has_tunnel = row.get(0)?;
            Ok(Stored {
                has_target: has_tunnel && row.get(1)?,
                has_tunnel,
                has_password: row.get(2)?,
            })
        });
        Ok(row.optional()?)
    }

    pub(super) fn load_password(&self, id: Uuid) -> Result<Option<String>, StorageError> {
        let stored = self.stored(id)?;
        if stored.is_some_and(|s| s.has_target) {
            return self.secrets.get_secret(&account(id));
        }
        let password = self.secrets.get_password(id)?;
        // The application may have just moved it.
        if password.is_none() && stored.is_some_and(|s| s.has_tunnel) {
            return self.secrets.get_secret(&account(id));
        }
        Ok(password)
    }

    /// Saves the password, or takes the stored one to where it belongs now. Goes before saving
    /// the connection, and returns whether there is one.
    pub(super) fn save_password(
        &self,
        config: &ConnectionConfig,
        before: Option<Stored>,
    ) -> Result<bool, StorageError> {
        let id = config.id;
        let has_tunnel = config.ssh.is_some();
        let set = |password: &str| match has_tunnel {
            true => self.secrets.set_secret(&account(id), password),
            false => self.secrets.set_password(id, password),
        };
        if let Some(password) = config.password.as_deref().filter(|p| !p.is_empty()) {
            set(password)?;
            return Ok(true);
        }
        // Without a vault, connections that need no password can still be saved.
        let Some(before) = before.filter(|b| b.has_target != has_tunnel) else {
            let kept = match has_tunnel {
                true => self.secrets.get_secret(&account(id)),
                false => self.secrets.get_password(id),
            };
            return Ok(kept.is_ok_and(|password| password.is_some()));
        };
        match self.load_password(id) {
            Ok(Some(password)) => set(&password).map(|()| true),
            Ok(None) => {
                // One typed in an earlier version was never meant for this destination.
                match has_tunnel {
                    true => self.secrets.delete_secret(&account(id))?,
                    false => self.secrets.delete_password(id)?,
                }
                Ok(false)
            }
            Err(err) if before.has_password || before.has_target => Err(err),
            Err(_) => Ok(false),
        }
    }

    /// The password that a connection with a tunnel left where earlier versions look for it.
    /// `has_password` stays set until it is gone, so the next start tries again.
    pub(super) fn forget_direct_password(&self, id: Uuid) -> Result<(), StorageError> {
        self.secrets.delete_password(id)?;
        self.conn.execute(
            "UPDATE connections SET has_password = 0 WHERE id = ?1 AND tunnel_target IS NOT NULL",
            params![id.to_string()],
        )?;
        Ok(())
    }

    pub(super) fn forget_tunnel_password(&self, id: Uuid) -> Result<(), StorageError> {
        self.secrets.delete_secret(&account(id))
    }

    /// Once the row is gone, and with it the secrets.
    pub(super) fn forget_deleted_tunnel(&self, id: &str) -> Result<(), StorageError> {
        let sql = "DELETE FROM deleted_tunnels WHERE connection_id = ?1";
        self.conn.execute(sql, params![id])?;
        Ok(())
    }

    /// Undoes what an earlier version did to the connections with a tunnel. What fails is tried
    /// again on the next start: it must not keep the user from opening the app.
    pub(super) fn protect_tunnels(&self) {
        let _ = self.separate_old_targets();
        let _ = self.hide_targets_again();
        let _ = self.purge_deleted_tunnels();
    }

    /// Connections saved before the destination was kept apart.
    fn separate_old_targets(&self) -> Result<(), StorageError> {
        for config in self.connections_where("ssh_config IS NOT NULL AND tunnel_target IS NULL")? {
            let url = config.url.as_deref();
            // Its password could not be moved to the vault, so this would lose it.
            if url.is_some_and(|url| split_url_password(url).1.is_some()) {
                continue;
            }
            let _ = self.write_connection(&config);
        }
        Ok(())
    }

    fn hide_targets_again(&self) -> Result<(), StorageError> {
        let mut stmt = self.conn.prepare(
            "SELECT id FROM connections WHERE tunnel_target IS NOT NULL AND ssh_config IS NOT NULL
             AND (host IS NOT ?1 OR port IS NOT ?2 OR url IS NOT NULL OR has_password <> 0)",
        )?;
        let changed = stmt
            .query_map(params![NO_HOST, NO_PORT], |row| row.get(0))?
            .collect::<Result<Vec<String>, _>>()?;
        for id in changed {
            self.conn.execute(
                "UPDATE connections SET host = ?2, port = ?3, url = NULL, has_password = 1
                 WHERE id = ?1",
                params![id, NO_HOST, NO_PORT],
            )?;
            if let Ok(id) = Uuid::parse_str(&id) {
                let _ = self.forget_direct_password(id);
            }
        }
        Ok(())
    }

    fn purge_deleted_tunnels(&self) -> Result<(), StorageError> {
        let mut stmt = self.conn.prepare(
            "SELECT connection_id, connection_id IN (SELECT id FROM connections)
             FROM deleted_tunnels",
        )?;
        let deleted = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<(String, bool)>, _>>()?;
        for (stored_id, exists_again) in deleted {
            if let (Ok(id), false) = (Uuid::parse_str(&stored_id), exists_again) {
                ssh::delete_secrets(self.secrets.as_ref(), id)?;
                self.forget_tunnel_password(id)?;
            }
            self.forget_deleted_tunnel(&stored_id)?;
        }
        Ok(())
    }
}
