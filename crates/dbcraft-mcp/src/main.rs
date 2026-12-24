//! Composition root of the server. It opens no port: it only talks through the standard streams,
//! and nothing but the protocol goes to the output.
use std::io::{self, BufReader};
use std::process::ExitCode;

use dbcraft_mcp::{serve, tunnels, Engines, Limits, Server};
use dbcraft_postgres::PostgresDriver;
use dbcraft_sqlite::SqliteDriver;
use dbcraft_ssh::default_known_hosts;
use dbcraft_storage::AppStore;

fn main() -> ExitCode {
    match std::env::args().nth(1).as_deref() {
        None => {}
        Some("--version") => {
            println!("dbcraft-mcp {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Some(_) => {
            eprintln!("Uso: dbcraft-mcp [--version]\nLo inicia el cliente de IA, no una persona.");
            return ExitCode::FAILURE;
        }
    }
    // The usual message of a panic could quote a query or its data.
    std::panic::set_hook(Box::new(|info| {
        let place = info.location().map(ToString::to_string);
        eprintln!(
            "dbcraft-mcp: error interno en {}",
            place.unwrap_or_default()
        );
    }));

    let store = match AppStore::open_default_as_guest() {
        Ok(store) => store,
        Err(_) => {
            eprintln!("dbcraft-mcp: no se pudieron abrir los datos de DB Craft");
            return ExitCode::FAILURE;
        }
    };
    let mut engines = Engines::default();
    engines.register(SqliteDriver::new());
    engines.register(PostgresDriver::new());
    engines.set_tunnels(tunnels(&store, default_known_hosts()));
    let server = Server::new(store, engines, Limits::default());

    // One thread is enough: it only waits for databases.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let Ok(runtime) = runtime else {
        eprintln!("dbcraft-mcp: no se pudo iniciar");
        return ExitCode::FAILURE;
    };
    runtime.block_on(serve(server, BufReader::new(io::stdin()), io::stdout()));
    // The thread that reads the input may still be waiting, so it is not joined.
    runtime.shutdown_background();
    ExitCode::SUCCESS
}
