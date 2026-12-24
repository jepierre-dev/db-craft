//! SSH side of a saved connection: its settings go to SQLite and its secret to the vault.

use dbcraft_core::{ConnectionConfig, SshAuthMethod, SshConfig};
use rusqlite::{params, Connection, OptionalExtension};
use uuid::Uuid;

use crate::error::StorageError;
use crate::secrets::SecretStore;

pub(crate) fn encode(ssh: Option<&SshConfig>) -> Result<Option<String>, StorageError> {
    ssh.map(serde_json::to_string)
        .transpose()
        .map_err(|e| StorageError::CorruptData(format!("configuración SSH: {e}")))
}

/// A tunnel that can't be read is an error: ignoring it would connect directly.
pub(crate) fn decode(stored: Option<&str>) -> Result<Option<SshConfig>, StorageError> {
    stored
        .map(serde_json::from_str)
        .transpose()
        .map_err(|e| StorageError::CorruptData(format!("configuración SSH: {e}")))
}

/// Saves the new secret, if there is one, and deletes the one that is no longer used.
///
/// Connections that never had a tunnel don't touch the vault: it may not be available.
pub(crate) fn save_secret(
    conn: &Connection,
    secrets: &dyn SecretStore,
    config: &ConnectionConfig,
) -> Result<(), StorageError> {
    let account = |ssh: &SshConfig| account(config.id, &ssh.auth);
    let current = config.ssh.as_ref().and_then(account);
    let secret = config.ssh_secret.as_deref().filter(|s| !s.is_empty());
    if let (Some(account), Some(secret)) = (&current, secret) {
        secrets.set_secret(account, secret)?;
    }

    let stored: Option<Option<String>> = conn
        .query_row(
            "SELECT ssh_config FROM connections WHERE id = ?1",
            params![config.id.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    if stored.flatten().is_some() {
        for unused in accounts(config.id) {
            if current.as_ref() != Some(&unused) {
                secrets.delete_secret(&unused)?;
            }
        }
    }
    Ok(())
}

pub(crate) fn load_secret(
    secrets: &dyn SecretStore,
    config: &ConnectionConfig,
) -> Result<Option<String>, StorageError> {
    let ssh = config.ssh.as_ref();
    match ssh.and_then(|ssh| account(config.id, &ssh.auth)) {
        Some(account) => secrets.get_secret(&account),
        None => Ok(None),
    }
}

pub(crate) fn delete_secrets(secrets: &dyn SecretStore, id: Uuid) -> Result<(), StorageError> {
    accounts(id)
        .iter()
        .try_for_each(|account| secrets.delete_secret(account))
}

/// Separate accounts, so that a password is never tried as a passphrase or the other way round.
fn account(id: Uuid, auth: &SshAuthMethod) -> Option<String> {
    let [password, passphrase] = accounts(id);
    match auth {
        SshAuthMethod::Password => Some(password),
        SshAuthMethod::PrivateKey { .. } => Some(passphrase),
        SshAuthMethod::Agent => None,
    }
}

fn accounts(id: Uuid) -> [String; 2] {
    [format!("ssh-password:{id}"), format!("ssh-passphrase:{id}")]
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use super::*;
    use crate::{AppStore, MemorySecretStore};

    struct Fixture {
        dir: PathBuf,
        secrets: Arc<MemorySecretStore>,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("dbcraft-ssh-store-{}", Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            let secrets = Arc::new(MemorySecretStore::new());
            Self { dir, secrets }
        }

        fn open(&self) -> AppStore {
            let secrets: Arc<dyn SecretStore> = self.secrets.clone();
            AppStore::open_at_path(&self.dir.join("app.sqlite"), secrets).unwrap()
        }

        fn stored(&self, id: Uuid) -> [Option<String>; 2] {
            accounts(id).map(|account| self.secrets.get_secret(&account).unwrap())
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn connection(auth: SshAuthMethod, secret: Option<&str>) -> ConnectionConfig {
        let mut config = ConnectionConfig::postgres("pg", "db.interna", 5432, "app", "ana", None);
        config.ssh = Some(SshConfig {
            host: "bastion".to_string(),
            port: 2222,
            username: "ana".to_string(),
            auth,
        });
        config.ssh_secret = secret.map(str::to_string);
        config
    }

    fn private_key() -> SshAuthMethod {
        SshAuthMethod::PrivateKey {
            path: "claves/id_ed25519".into(),
        }
    }

    #[test]
    fn settings_survive_and_secrets_only_reach_the_vault() {
        let fixture = Fixture::new();
        let store = fixture.open();
        for auth in [SshAuthMethod::Password, private_key(), SshAuthMethod::Agent] {
            let config = connection(auth.clone(), Some("secreto-del-tunel"));
            store.save_connection(&config).unwrap();
            let all = store.list_connections().unwrap();
            let loaded = all.iter().find(|c| c.id == config.id).unwrap();
            assert_eq!(loaded.ssh, config.ssh);
            assert_eq!(loaded.ssh_secret, None);

            let expected = (auth != SshAuthMethod::Agent).then_some("secreto-del-tunel");
            let resolved = store.resolve_with_secret(loaded).unwrap();
            assert_eq!(resolved.ssh_secret.as_deref(), expected);
        }
        for entry in std::fs::read_dir(&fixture.dir).unwrap() {
            let bytes = std::fs::read(entry.unwrap().path()).unwrap();
            assert!(!bytes.windows(17).any(|w| w == b"secreto-del-tunel"));
        }
    }

    #[test]
    fn saving_without_a_secret_keeps_it_and_changing_the_method_deletes_it() {
        let fixture = Fixture::new();
        let store = fixture.open();
        let mut config = connection(SshAuthMethod::Password, Some("clave"));
        store.save_connection(&config).unwrap();

        config.ssh_secret = None;
        store.save_connection(&config).unwrap();
        assert_eq!(fixture.stored(config.id), [Some("clave".into()), None]);

        config.ssh.as_mut().unwrap().auth = private_key();
        config.ssh_secret = Some("frase".into());
        store.save_connection(&config).unwrap();
        assert_eq!(fixture.stored(config.id), [None, Some("frase".into())]);

        config.ssh = None;
        config.ssh_secret = None;
        store.save_connection(&config).unwrap();
        assert_eq!(fixture.stored(config.id), [None, None]);
        assert_eq!(store.list_connections().unwrap()[0].ssh, None);
    }

    #[test]
    fn deleting_a_connection_deletes_its_secrets() {
        let fixture = Fixture::new();
        let store = fixture.open();
        let mut config = connection(SshAuthMethod::Password, Some("clave"));
        config.password = Some("de-la-base".into());
        store.save_connection(&config).unwrap();
        store.delete_connection(config.id).unwrap();
        assert_eq!(fixture.stored(config.id), [None, None]);
        assert_eq!(fixture.secrets.get_password(config.id).unwrap(), None);
    }

    #[test]
    fn databases_from_before_tunnels_are_updated() {
        let fixture = Fixture::new();
        let old = ConnectionConfig::postgres("vieja", "db", 5432, "app", "ana", None);
        let path = fixture.dir.join("app.sqlite");
        fixture.open().save_connection(&old).unwrap();
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                "DROP TRIGGER agent_access_forget_confirmation_of_tunnel;
                 DROP TRIGGER agent_access_forget_confirmation_of_target;
                 DROP TRIGGER remember_deleted_tunnel;
                 ALTER TABLE connections DROP COLUMN tunnel_target;
                 ALTER TABLE connections DROP COLUMN ssh_config;
                 DROP TABLE ssh_host_keys;",
            )
            .unwrap();

        let store = fixture.open();
        let mut loaded = store.list_connections().unwrap().remove(0);
        assert_eq!((loaded.name.as_str(), &loaded.ssh), ("vieja", &None));
        loaded.ssh = connection(SshAuthMethod::Agent, None).ssh;
        store.save_connection(&loaded).unwrap();
        assert_eq!(store.list_connections().unwrap()[0].ssh, loaded.ssh);
        assert!(store.host_keys().is_some());
    }

    #[test]
    fn an_unreadable_tunnel_never_becomes_a_direct_connection() {
        let fixture = Fixture::new();
        let store = fixture.open();
        store
            .save_connection(&connection(SshAuthMethod::Agent, None))
            .unwrap();
        Connection::open(fixture.dir.join("app.sqlite"))
            .unwrap()
            .execute("UPDATE connections SET ssh_config = '{'", [])
            .unwrap();
        let error = store.list_connections().unwrap_err();
        assert!(matches!(error, StorageError::CorruptData(_)), "{error}");
    }
}
