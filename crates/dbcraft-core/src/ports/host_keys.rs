use crate::domain::HostFingerprint;

/// Port to the app's own list of trusted SSH servers, kept apart from the user's `known_hosts`.
///
/// Calls may block; the tunnel makes them outside the async runtime.
pub trait HostKeyStore: Send + Sync {
    fn trusted(&self, host: &str, port: u16) -> Result<Vec<HostFingerprint>, String>;

    /// Records a server the user has just accepted after `SshError::UnknownHost`. It must fail
    /// instead of replacing another fingerprint: a changed key is never accepted on the spot.
    fn trust(&self, host: &str, port: u16, fingerprint: &HostFingerprint) -> Result<(), String>;
}
