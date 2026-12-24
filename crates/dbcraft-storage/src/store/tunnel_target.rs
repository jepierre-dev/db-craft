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
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::AppStore;
use crate::connection_secrets::SecretChanges;
use crate::error::StorageError;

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

/// Connections saved before the destination was kept apart.
const TOGETHER: &str = "ssh_config IS NOT NULL AND tunnel_target IS NULL";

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

/// Its secrets have to go. If they cannot now, the next start tries again.
pub(super) fn remember_deleted_tunnel(conn: &Connection, id: Uuid) -> Result<(), StorageError> {
    let sql = "INSERT OR IGNORE INTO deleted_tunnels (connection_id) VALUES (?1)";
    conn.execute(sql, params![id.to_string()])?;
    Ok(())
}

/// An earlier version has saved them, or their password has not been deleted yet.
fn unhidden() -> String {
    format!(
        "tunnel_target IS NOT NULL AND ssh_config IS NOT NULL
         AND (host IS NOT '{NO_HOST}' OR port IS NOT {NO_PORT} OR url IS NOT NULL
              OR has_password <> 0)"
    )
}

fn ids_where(conn: &Connection, condition: &str) -> Result<Vec<String>, StorageError> {
    let mut stmt = conn.prepare(&format!("SELECT id FROM connections WHERE {condition}"))?;
    let ids = stmt.query_map([], |row| row.get(0))?;
    Ok(ids.collect::<Result<_, _>>()?)
}

/// The connections that `protect_tunnels` is going to change.
pub(super) fn unprotected(conn: &Connection) -> Result<Vec<String>, StorageError> {
    ids_where(conn, &format!("{TOGETHER} OR {}", unhidden()))
}

/// The connections that `purge_deleted_tunnels` is going to hold.
pub(super) fn with_deleted_tunnel(conn: &Connection) -> Result<Vec<String>, StorageError> {
    ids_where(conn, "id IN (SELECT connection_id FROM deleted_tunnels)")
}

impl AppStore {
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

    fn separate_old_targets(&self) -> Result<(), StorageError> {
        for (config, read) in self.connections_where(TOGETHER)? {
            let url = config.url.as_deref();
            // Its password could not be moved to the vault, so this would lose it.
            if url.is_some_and(|url| split_url_password(url).1.is_some()) {
                continue;
            }
            // Left halfway: its password may not be for this destination, so the user decides.
            if self.connection_version(config.id)?.is_settled() {
                let _ = self.save_connection_over(&config, Some(&read));
            }
        }
        Ok(())
    }

    fn hide_targets_again(&self) -> Result<(), StorageError> {
        for stored_id in ids_where(&self.conn, &unhidden())? {
            let Ok(id) = Uuid::parse_str(&stored_id) else {
                continue;
            };
            // Whoever is saving it hides them too.
            let Ok(_lock) = self.lock_connection(id) else {
                continue;
            };
            let hide = format!(
                "UPDATE connections SET host = ?2, port = ?3, url = NULL, has_password = 1
                 WHERE id = ?1 AND {}",
                unhidden()
            );
            let hidden = self
                .conn
                .execute(&hide, params![stored_id, NO_HOST, NO_PORT])?;
            if hidden > 0 {
                let _ = self.forget_direct_password(id);
            }
        }
        Ok(())
    }

    fn purge_deleted_tunnels(&self) -> Result<(), StorageError> {
        let mut stmt = self
            .conn
            .prepare("SELECT connection_id FROM deleted_tunnels")?;
        let deleted = stmt
            .query_map([], |row| row.get(0))?
            .collect::<Result<Vec<String>, _>>()?;
        for stored_id in deleted {
            if let Ok(id) = Uuid::parse_str(&stored_id) {
                let Ok(_lock) = self.lock_connection(id) else {
                    continue;
                };
                let is_done = match self.connection_version(id)?.stored {
                    None => SecretChanges::to_delete(id, None).apply(self.secrets.as_ref()),
                    // Only the tunnel was removed.
                    Some(stored) if !stored.has_tunnel() => {
                        SecretChanges::to_forget_tunnel(id).apply(self.secrets.as_ref())
                    }
                    Some(_) => Ok(false),
                };
                is_done?;
            }
            self.forget_deleted_tunnel(&stored_id)?;
        }
        Ok(())
    }
}
