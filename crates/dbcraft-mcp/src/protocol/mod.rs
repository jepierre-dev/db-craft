//! The part of the Model Context Protocol this server needs, written against the specification
//! of 2026-07-28 and the handshake of the revisions before it.
mod era;
mod message;

pub(crate) use era::{discover, Era, Legacy};
pub(crate) use message::{parse, Incoming, Request, RpcError};
