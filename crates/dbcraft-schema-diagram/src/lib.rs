//! Turns the schema of a database, or a design over it, into the graph that `dbcraft-diagram` draws. It is a crate of
//! its own so that the app and the MCP server draw the same, and `dbcraft-diagram` keeps having
//! no dependencies.
mod keys_only;
mod source;

pub use keys_only::only_keys;
pub use source::{match_tables, DiagramSource, TableKey, Undrawn, UndrawnKind};
