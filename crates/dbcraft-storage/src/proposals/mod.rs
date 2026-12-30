//! Changes that an agent proposes, on their way from the MCP server to the window that asks the
//! user, and the answers on their way back. Everything on disk is written by someone who may not
//! be who it says: here a row never becomes an approval, which only exists in the memory of the
//! application.

mod approver;
mod seal;
mod sender;
#[cfg(test)]
mod tests;

use std::time::{Duration, Instant};

use chrono::Utc;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::agent_activity::AgentOutcome;
use crate::error::StorageError;
use crate::store::AppStore;

pub use approver::{Approver, Polled, ReceivedProposal};
pub use sender::{ProposalStatus, SentProposal};

/// From its creation, whatever happens to it.
pub const PROPOSAL_LIFETIME: Duration = Duration::from_secs(10 * 60);

/// What nobody read is deleted after this.
const KEPT_MS: i64 = 60 * 60 * 1000;

/// The longest SQL admitted fits even if JSON had to escape all of it.
const MAX_SEALED_BYTES: usize = 128 * 1024;

pub(crate) const PROPOSALS_SCHEMA: &str = r#"
    CREATE TABLE IF NOT EXISTS agent_proposals (
        id TEXT PRIMARY KEY,
        session TEXT NOT NULL,
        state TEXT NOT NULL,
        created_at INTEGER NOT NULL,
        expires_at INTEGER NOT NULL,
        sealed BLOB NOT NULL,
        answer BLOB
    );
    CREATE TABLE IF NOT EXISTS agent_approver (
        only_one INTEGER PRIMARY KEY CHECK (only_one = 1),
        session TEXT NOT NULL,
        public_key BLOB NOT NULL
    );
"#;

/// What the agent asks for. Without `Debug`: the SQL must not reach a log.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposalContent {
    pub connection_id: Uuid,
    pub sql: String,
    /// `None` if no statement writes rows.
    pub max_rows: Option<u64>,
    /// Name the client gives to itself. Nobody verifies it.
    pub client: Option<String>,
    pub reason: Option<String>,
}

/// How a proposal ended, as the application tells the server. It must have neither secrets nor
/// addresses: the agent reads it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProposalAnswer {
    Done {
        /// Rows that each statement changed, or `None` when the engine gives no number.
        affected: Vec<Option<u64>>,
        /// How many of those are not the ones that the statement speaks of. Empty if there are
        /// none.
        #[serde(default)]
        elsewhere: Vec<u64>,
        /// Before asking, it could not be known which other tables would change.
        #[serde(default)]
        unchecked: bool,
    },
    Rejected,
    /// The application did not even ask, for example because there are too many.
    NotAllowed {
        reason: String,
    },
    Expired,
    /// The connection or the permission changed, or the application closed.
    Void,
    /// It was void before starting for something that has nothing to do with the proposal.
    NotStarted {
        reason: String,
    },
    /// Nothing was saved. `statement` counts from zero.
    Failed {
        statement: Option<usize>,
        message: String,
        /// The engine did not confirm that everything was undone, so it may still have the rows
        /// locked.
        #[serde(default)]
        unconfirmed: bool,
    },
    /// It may be saved or not.
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Pending,
    Running,
    Done,
    Failed,
    Unknown,
    Rejected,
    Expired,
    Void,
    Withdrawn,
}

impl State {
    fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Unknown => "unknown",
            Self::Rejected => "rejected",
            Self::Expired => "expired",
            Self::Void => "void",
            Self::Withdrawn => "withdrawn",
        }
    }
}

impl ProposalAnswer {
    /// Saved, without anything else to say.
    pub fn done(affected: Vec<Option<u64>>) -> Self {
        Self::Done {
            affected,
            elsewhere: Vec::new(),
            unchecked: false,
        }
    }

    /// The only state it can come from, and the one it leads to.
    fn arrow(&self) -> (State, State) {
        match self {
            Self::Rejected | Self::NotAllowed { .. } => (State::Pending, State::Rejected),
            Self::Expired => (State::Pending, State::Expired),
            Self::Void | Self::NotStarted { .. } => (State::Pending, State::Void),
            Self::Done { .. } => (State::Running, State::Done),
            Self::Failed { .. } => (State::Running, State::Failed),
            Self::Unknown => (State::Running, State::Unknown),
        }
    }
}

impl ProposalAnswer {
    /// What the history says of it.
    pub fn outcome(&self) -> AgentOutcome {
        match self {
            Self::Done { .. } => AgentOutcome::Written,
            Self::Rejected => AgentOutcome::Rejected,
            Self::NotAllowed { .. } => AgentOutcome::Denied,
            Self::Expired => AgentOutcome::Expired,
            Self::Void | Self::NotStarted { .. } => AgentOutcome::Void,
            Self::Failed { .. } => AgentOutcome::Failed,
            Self::Unknown => AgentOutcome::Unknown,
        }
    }
}

impl AppStore {
    /// To ask just before the `COMMIT`: if somebody touched the row, it has to be undone.
    pub fn proposal_is_running(&self, id: Uuid) -> Result<bool, StorageError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM agent_proposals WHERE id = ?1 AND state = ?2)",
            params![id.to_string(), State::Running.as_str()],
            |row| row.get(0),
        )?)
    }
}

/// Which proposal it is and for which approver. Whatever is encrypted is tied to both.
#[derive(Clone, Copy)]
struct Ticket {
    proposal: Uuid,
    session: Uuid,
}

impl Ticket {
    /// One arrow of the diagram. `false` if the proposal was no longer in `from`.
    fn advance(
        &self,
        conn: &Connection,
        (from, to): (State, State),
        answer: Option<&[u8]>,
    ) -> Result<bool, StorageError> {
        let changed = conn.execute(
            "UPDATE agent_proposals SET state = ?4, answer = ?5
             WHERE id = ?1 AND session = ?2 AND state = ?3",
            params![
                self.proposal.to_string(),
                self.session.to_string(),
                from.as_str(),
                to.as_str(),
                answer
            ],
        )?;
        Ok(changed == 1)
    }
}

/// When a proposal expires, by both clocks: the one of the wall can be changed, and the other may
/// stop while the computer sleeps.
#[derive(Clone, Copy)]
struct Expiry {
    at_ms: i64,
    deadline: Instant,
}

impl Expiry {
    fn of(created_ms: i64) -> Self {
        let lifetime = PROPOSAL_LIFETIME.as_millis() as i64;
        let at_ms = created_ms.saturating_add(lifetime);
        // Never more than a whole life, even if it says it comes from the future.
        let left = at_ms.saturating_sub(now_ms()).clamp(0, lifetime);
        Self {
            at_ms,
            deadline: Instant::now() + Duration::from_millis(left as u64),
        }
    }

    fn is_over(&self) -> bool {
        now_ms() >= self.at_ms || Instant::now() >= self.deadline
    }
}

fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}
