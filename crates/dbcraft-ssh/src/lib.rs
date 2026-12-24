//! SSH tunnels that hand over a stream instead of opening a local port, which any other process
//! of this computer could use.

mod agent;
mod auth;
mod host_key;
mod kill_switch;
mod known_hosts;
mod private_key;
mod provider;
mod stream;
mod tunnel;
mod write_buffer;

pub use host_key::HostTrust;
pub use known_hosts::default_known_hosts;
pub use provider::SshTunnels;
pub use stream::SshStream;
pub use tunnel::{SshTunnel, TunnelOptions};
