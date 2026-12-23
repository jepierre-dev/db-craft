//! The real executable with a password kept in the credential vault of the system.
//!
//! It is the only test that touches the vault, so it has to be asked for twice, with `--ignored`
//! and with a variable. It uses one credential of its own, under a new identifier, and always
//! deletes it. It never lists nor reads any other:
//! `DBCRAFT_TEST_KEYRING=1 DBCRAFT_TEST_PG_URL=postgres://user:pass@host:5432/db cargo test -p dbcraft-mcp --test keyring -- --ignored`
mod common;

use std::path::Path;
use std::sync::Arc;

use common::{Client, Folder};
use dbcraft_core::{AgentAccess, ConnectionConfig};
use dbcraft_storage::{AgentOutcome, AppStore, KeyringSecretStore, SecretStore};
use serde_json::json;
use uuid::Uuid;

/// Deletes the credential when the test ends, however it ends.
struct Credential(Uuid);

impl Credential {
    fn new(id: Uuid) -> Self {
        let found = KeyringSecretStore::new().get_password(id).unwrap();
        assert!(
            found.is_none(),
            "there is already a credential with this id"
        );
        Self(id)
    }
}

impl Drop for Credential {
    fn drop(&mut self) {
        let vault = KeyringSecretStore::new();
        let deleted = vault.delete_password(self.0);
        let left = vault.get_password(self.0);
        let is_gone = deleted.is_ok() && matches!(left, Ok(None));
        if !is_gone {
            eprintln!(
                "delete by hand the credential «conn:{}» of «db-craft»",
                self.0
            );
        }
        assert!(is_gone || std::thread::panicking());
    }
}

#[test]
#[ignore = "writes in the credential vault; needs DBCRAFT_TEST_KEYRING and a PostgreSQL server"]
fn the_password_goes_from_the_vault_to_the_database_and_nowhere_else() {
    std::env::var("DBCRAFT_TEST_KEYRING").expect("DBCRAFT_TEST_KEYRING is not set");
    let url = std::env::var("DBCRAFT_TEST_PG_URL").expect("DBCRAFT_TEST_PG_URL is not set");
    let mut config = ConnectionConfig::postgres("pg", "", 0, "", "", None);
    config.url = Some(url);
    config.move_url_password_to_secret();
    let password = config
        .password
        .clone()
        .expect("the URL must have a password");

    let folder = Folder::new();
    let _credential = Credential::new(config.id);
    let path = folder.0.join("dbcraft.sqlite");
    let store = AppStore::open_at_path(&path, Arc::new(KeyringSecretStore::new())).unwrap();
    // The same call the application makes when a connection is saved.
    store.save_connection(&config).unwrap();
    store.set_agents_enabled(true).unwrap();
    store
        .set_agent_access(config.id, AgentAccess::Read)
        .unwrap();

    let program = Path::new(env!("CARGO_BIN_EXE_dbcraft-mcp"));
    let mut client = Client::start(program, &folder, "");
    let query = json!({ "connection": "pg", "sql": "SELECT 40 + 2 AS answer" });
    let rows = client.call("run_read_query", query.clone()).ok();
    assert_eq!(rows.data["rows"], json!([[42]]));

    // Without the credential it cannot connect, so the password came from there.
    let vault = KeyringSecretStore::new();
    vault.delete_password(config.id).unwrap();
    client.call("run_read_query", query).error();

    let errors = client.finish();
    let activity = store.list_agent_activity(10).unwrap();
    assert_eq!(activity[1].outcome, AgentOutcome::Completed);
    let record = format!("{activity:?}");
    for text in [&client.output, &errors, &record] {
        assert!(!text.contains(&password), "the password leaked");
    }
    for file in std::fs::read_dir(&folder.0).unwrap() {
        let bytes = std::fs::read(file.unwrap().path()).unwrap();
        let found = bytes
            .windows(password.len())
            .any(|w| w == password.as_bytes());
        assert!(!found, "the password is on disk");
    }
}
