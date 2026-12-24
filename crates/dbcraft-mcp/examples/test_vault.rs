//! The same server as the real one, except that the secrets come from variables instead of the
//! credential vault of the user, which no test may touch. It does not read their `known_hosts`
//! either. Only the tests that need PostgreSQL use it.
use std::io::{self, BufReader};
use std::path::PathBuf;
use std::sync::Arc;

use dbcraft_mcp::{serve, tunnels, Engines, Limits, Server};
use dbcraft_postgres::PostgresDriver;
use dbcraft_storage::{AppStore, SecretStore, StorageError};
use uuid::Uuid;

struct Vault {
    password: String,
    /// Password of the SSH server.
    ssh: Option<String>,
}

impl SecretStore for Vault {
    fn set_password(&self, _: Uuid, _: &str) -> Result<(), StorageError> {
        Ok(())
    }

    fn get_password(&self, _: Uuid) -> Result<Option<String>, StorageError> {
        Ok(Some(self.password.clone()))
    }

    fn delete_password(&self, _: Uuid) -> Result<(), StorageError> {
        Ok(())
    }

    // The server never writes a secret.
    fn set_secret(&self, _: &str, _: &str) -> Result<(), StorageError> {
        unreachable!()
    }

    fn get_secret(&self, account: &str) -> Result<Option<String>, StorageError> {
        // The password of a database behind a tunnel has an account of its own.
        Ok(match account.starts_with("ssh-") {
            true => self.ssh.clone(),
            false => Some(self.password.clone()),
        })
    }

    fn delete_secret(&self, _: &str) -> Result<(), StorageError> {
        unreachable!()
    }
}

fn main() {
    let variable = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"));
    let path = PathBuf::from(variable("DBCRAFT_DATA_DIR")).join("dbcraft.sqlite");
    let vault = Vault {
        password: variable("DBCRAFT_TEST_PASSWORD"),
        ssh: std::env::var("DBCRAFT_TEST_SSH_PASSWORD").ok(),
    };
    let store = AppStore::open_as_guest(&path, Arc::new(vault)).expect("cannot open the store");
    let mut engines = Engines::default();
    engines.register(PostgresDriver::new());
    engines.set_tunnels(tunnels(&store, None));
    let server = Server::new(store, engines, Limits::default());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("cannot start");
    runtime.block_on(serve(server, BufReader::new(io::stdin()), io::stdout()));
    runtime.shutdown_background();
}
