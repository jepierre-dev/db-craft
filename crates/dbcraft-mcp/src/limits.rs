use std::time::Duration;

/// Bounds that do not depend on the agent behaving. It may ask for less, never for more.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub default_rows: usize,
    pub max_rows: usize,
    pub max_cell_bytes: usize,
    /// Size of the data in one answer. About 16 000 tokens.
    pub max_response_bytes: usize,
    pub default_timeout: Duration,
    pub max_timeout: Duration,
    /// Reading the structure of a database, connecting included.
    pub schema_timeout: Duration,
    /// How long a call waits for the credential vault, which may be asking the user.
    pub vault_timeout: Duration,
    pub max_sql_bytes: usize,
    /// Calls that use a database at the same time.
    pub max_running: usize,
    /// How long a call waits for its turn.
    pub queue_timeout: Duration,
    /// Requests without an answer yet, queued ones included.
    pub max_pending: usize,
    /// How long a call waits for the user to answer a proposal.
    pub proposal_wait: Duration,
    /// How often it looks whether they have.
    pub proposal_poll: Duration,
    /// Proposals without an answer yet.
    pub max_proposals: usize,
    pub max_reason_chars: usize,
    /// Size of a message from the client.
    pub max_message_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            default_rows: 100,
            max_rows: 1_000,
            max_cell_bytes: 4 * 1024,
            max_response_bytes: 64 * 1024,
            default_timeout: Duration::from_secs(15),
            // With the vault and the queue, under the 60 seconds that some clients wait.
            max_timeout: Duration::from_secs(30),
            schema_timeout: Duration::from_secs(30),
            vault_timeout: Duration::from_secs(15),
            max_sql_bytes: 64 * 1024,
            max_running: 4,
            queue_timeout: Duration::from_secs(10),
            max_pending: 32,
            // Well under those 60 seconds: after this the agent asks again.
            proposal_wait: Duration::from_secs(25),
            proposal_poll: Duration::from_millis(250),
            max_proposals: 3,
            max_reason_chars: 300,
            max_message_bytes: 1024 * 1024,
        }
    }
}
