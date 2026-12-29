use dbcraft_core::{ConnectionConfig, DbError, HostFingerprint, SshError};

/// Something about the SSH server that only the user can answer or has to know.
pub enum SshQuestion {
    UnknownHost {
        fingerprint: HostFingerprint,
    },
    /// Only informs: the connection is refused whatever the user thinks.
    HostKeyChanged {
        received: HostFingerprint,
        known: Vec<HostFingerprint>,
    },
    /// Only informs.
    HostKeyRevoked {
        received: HostFingerprint,
    },
    Passphrase {
        wrong: bool,
        text: String,
        remember: bool,
    },
}

/// What was being done, to do it again with the answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SshRetry {
    Connect,
    /// The connection form is still open behind.
    Test,
}

pub struct SshPrompt {
    /// Of the attempt that failed, secrets included.
    pub config: ConnectionConfig,
    pub question: SshQuestion,
    pub retry: SshRetry,
    /// The accepted fingerprint is being saved.
    pub saving: bool,
    pub error: Option<String>,
    /// What to show if the user does not answer.
    pub unsolved: Option<DbError>,
    /// When it appeared, or when somebody stopped writing somewhere else after that. A click or a
    /// key already on its way must not accept anything.
    pub shown_at: Option<f64>,
}

impl SshPrompt {
    /// `None` if the error is not something to ask about.
    pub fn new(config: ConnectionConfig, retry: SshRetry, error: &DbError) -> Option<Self> {
        let DbError::Ssh(error) = error else {
            return None;
        };
        let question = match error {
            SshError::UnknownHost { fingerprint, .. } => SshQuestion::UnknownHost {
                fingerprint: fingerprint.clone(),
            },
            SshError::HostKeyChanged {
                received, known, ..
            } => SshQuestion::HostKeyChanged {
                received: received.clone(),
                known: known.clone(),
            },
            SshError::HostKeyRevoked { received, .. } => SshQuestion::HostKeyRevoked {
                received: received.clone(),
            },
            SshError::PassphraseRequired | SshError::WrongPassphrase => SshQuestion::Passphrase {
                wrong: *error == SshError::WrongPassphrase,
                text: String::new(),
                remember: true,
            },
            _ => return None,
        };
        Some(Self {
            config,
            question,
            retry,
            saving: false,
            error: None,
            unsolved: None,
            shown_at: None,
        })
    }

    /// Whether an answer lets the connection go on.
    pub fn can_be_solved(&self) -> bool {
        matches!(
            self.question,
            SshQuestion::UnknownHost { .. } | SshQuestion::Passphrase { .. }
        )
    }

    /// `host:port` of the SSH server.
    pub fn server(&self) -> String {
        let ssh = self.config.ssh.as_ref();
        ssh.map(|ssh| format!("{}:{}", ssh.host, ssh.port))
            .unwrap_or_default()
    }
}

/// Connection in progress through a tunnel. Its secrets may not be stored anywhere else.
pub struct SshAttempt {
    pub config: ConnectionConfig,
    /// Keep the passphrase in the vault once it has proved to be right.
    pub remember: bool,
}
