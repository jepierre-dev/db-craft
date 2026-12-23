//! End-to-end tests against an SSH server that lives in the test itself. None of them reads the
//! user's `~/.ssh` or talks to their agent: every path is given explicitly.

mod authentication;
mod forwarding;
mod host_keys;
mod lifecycle;
mod postgres;
mod support;
