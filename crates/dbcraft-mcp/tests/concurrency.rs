//! The limits that would take too long to reach with their usual values.
mod common;

use std::io::{pipe, BufReader};
use std::time::Duration;

use common::{allow, Answer, Client, Folder, ENDLESS};
use dbcraft_core::AgentAccess;
use dbcraft_mcp::{serve, Engines, Limits, Server};
use dbcraft_sqlite::SqliteDriver;
use serde_json::json;

#[test]
fn only_some_calls_run_at_once_and_only_some_wait() {
    let folder = Folder::new();
    let shop = folder.sqlite("shop", "CREATE TABLE t (id INTEGER)");
    allow(&folder.store(), &shop, AgentAccess::Read);
    let mut engines = Engines::default();
    engines.register(SqliteDriver::new());
    let limits = Limits {
        max_running: 1,
        queue_timeout: Duration::from_millis(300),
        max_pending: 2,
        ..Limits::default()
    };
    let server = Server::new(folder.store(), engines, limits);
    let (input, to_server) = pipe().unwrap();
    let (from_server, output) = pipe().unwrap();
    let serving = std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(serve(server, BufReader::new(input), output));
    });
    let mut client = Client::over(to_server, from_server);

    let endless = json!({ "connection": "shop", "sql": ENDLESS });
    let quick = json!({ "connection": "shop", "sql": "SELECT 1" });
    let running = client.start_call("run_read_query", endless);
    std::thread::sleep(Duration::from_millis(100));
    let waiting = client.start_call("run_read_query", quick.clone());
    // There is no room for a third one, not even waiting.
    let extra = client.start_call("run_read_query", quick.clone());
    let answer = client.receive();
    assert_eq!(answer["id"], extra);
    assert_eq!(answer["error"]["code"], -32600);
    let answer = client.receive();
    assert_eq!(answer["id"], waiting);
    assert!(Answer::from(answer).error().notes.contains("a la vez"));

    client.cancel(running);
    client.call("run_read_query", quick).ok();
    // The server closes the files before their folder is deleted.
    drop(client);
    serving.join().unwrap();
}
