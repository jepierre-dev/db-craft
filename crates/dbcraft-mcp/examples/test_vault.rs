//! The same server as the real one, except that the password comes from a variable instead of
//! the credential vault of the user, which no test may touch. Only `tests/postgres.rs` uses it.
use std::io::{self, BufReader};
use std::path::PathBuf;
use std::sync::Arc;

use dbcraft_mcp::{serve, Engines, Limits, Server};
use dbcraft_postgres::PostgresDriver;
use dbcraft_storage::{AppStore, SecretStore, StorageError};
use uuid::Uuid;

struct Vault(String);

impl SecretStore for Vault {
    fn set_password(&self, _: Uuid, _: &str) -> Result<(), StorageError> {
        Ok(())
    }

    fn get_password(&self, _: Uuid) -> Result<Option<String>, StorageError> {
        Ok(Some(self.0.clone()))
    }

    fn delete_password(&self, _: Uuid) -> Result<(), StorageError> {
        Ok(())
    }

    // The server has nothing to do with any other secret.
    fn set_secret(&self, _: &str, _: &str) -> Result<(), StorageError> {
        unreachable!()
    }

    fn get_secret(&self, _: &str) -> Result<Option<String>, StorageError> {
        unreachable!()
    }

    fn delete_secret(&self, _: &str) -> Result<(), StorageError> {
        unreachable!()
    }
}

fn main() {
    let variable = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"));
    let path = PathBuf::from(variable("DBCRAFT_DATA_DIR")).join("dbcraft.sqlite");
    let vault = Vault(variable("DBCRAFT_TEST_PASSWORD"));
    let store = AppStore::open_as_guest(&path, Arc::new(vault)).expect("cannot open the store");
    let mut engines = Engines::default();
    engines.register(PostgresDriver::new());
    let server = Server::new(store, engines, Limits::default());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("cannot start");
    runtime.block_on(serve(server, BufReader::new(io::stdin()), io::stdout()));
    runtime.shutdown_background();
}
