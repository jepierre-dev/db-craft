//! Local MCP server: lets AI agents use the DB Craft connections the user allows, without ever
//! seeing a password.
//!
//! - `server` talks to the client; `tools` does the work.
//! - `clients` registers the server in the configuration of AI applications. The desktop app is
//!   its user, and it does not depend on the rest.
pub mod clients;
mod desk;
mod engines;
mod gate;
mod limits;
mod protocol;
mod reply;
mod schema_session;
mod server;
mod ssh_errors;
mod supervise;
mod tools;
mod tunnels;
mod vault;

pub use engines::Engines;
pub use limits::Limits;
pub use server::{serve, Server};
pub use tunnels::tunnels;
