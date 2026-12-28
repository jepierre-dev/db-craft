//! The side of the MCP server.

use rusqlite::{params, OptionalExtension};
use uuid::Uuid;

use super::seal::{seal, AnswerKey, Body};
use super::{now_ms, Expiry, ProposalAnswer, ProposalContent, State, Ticket};
use crate::agent_activity::AgentOutcome;
use crate::error::StorageError;
use crate::store::AppStore;

type StateAndAnswer = (String, Option<Vec<u8>>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProposalStatus {
    /// The user has not decided yet.
    Pending,
    Running,
    /// By this server, before anybody approved it.
    Withdrawn,
    Answered(ProposalAnswer),
}

impl ProposalStatus {
    /// What the history says of it. `None` until it ends.
    pub fn outcome(&self) -> Option<AgentOutcome> {
        match self {
            Self::Pending | Self::Running => None,
            Self::Withdrawn => Some(AgentOutcome::Cancelled),
            Self::Answered(answer) => Some(answer.outcome()),
        }
    }
}

/// A proposal of this process. Nobody else can read its answer.
pub struct SentProposal {
    ticket: Ticket,
    answer_key: AnswerKey,
    expiry: Expiry,
    seen_running: bool,
    /// How it ended, once it is known. The row no longer exists.
    end: Option<ProposalStatus>,
}

impl AppStore {
    /// Leaves a proposal for the window that asks the user. `None`, without storing anything, if
    /// there is none. `server` identifies this process, so that each one has its limit.
    pub fn deliver_proposal(
        &self,
        server: Uuid,
        content: &ProposalContent,
    ) -> Result<Option<SentProposal>, StorageError> {
        self.deliver_proposal_of(now_ms(), server, content)
    }

    /// As if it had been sent at another time. Whoever opens it does not believe that it lasts
    /// longer than any other.
    #[doc(hidden)]
    pub fn deliver_proposal_of(
        &self,
        created_ms: i64,
        server: Uuid,
        content: &ProposalContent,
    ) -> Result<Option<SentProposal>, StorageError> {
        if !self.has_approver()? {
            return Ok(None);
        }
        let Some((session, public_key)) = self.published_approver()? else {
            return Ok(None);
        };
        let ticket = Ticket {
            proposal: Uuid::new_v4(),
            session,
        };
        let body = Body {
            content: content.clone(),
            server,
            created_ms,
            answer_key: AnswerKey::generate()?,
        };
        let sealed = seal(&public_key, ticket, &body)?;
        let expiry = Expiry::of(created_ms);
        // Another window may have taken over meanwhile, and it could not open this.
        let stored = self.conn.execute(
            "INSERT INTO agent_proposals (id, session, state, created_at, expires_at, sealed)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6
             WHERE EXISTS (SELECT 1 FROM agent_approver WHERE session = ?2)",
            params![
                ticket.proposal.to_string(),
                session.to_string(),
                State::Pending.as_str(),
                created_ms,
                expiry.at_ms,
                sealed
            ],
        )?;
        Ok((stored == 1).then_some(SentProposal {
            ticket,
            answer_key: body.answer_key,
            expiry,
            seen_running: false,
            end: None,
        }))
    }

    /// Session and public key of the last approver, which may have ended.
    pub(super) fn published_approver(&self) -> Result<Option<(Uuid, [u8; 32])>, StorageError> {
        let found = self.conn.query_row(
            "SELECT session, public_key FROM agent_approver",
            [],
            |row| Ok((row.get::<_, String>(0).ok(), row.get(1).ok())),
        );
        Ok(match found.optional()? {
            Some((Some(session), Some(key))) => {
                Uuid::parse_str(&session).ok().map(|session| (session, key))
            }
            _ => None,
        })
    }
}

impl SentProposal {
    pub fn id(&self) -> Uuid {
        self.ticket.proposal
    }

    /// How it goes. What the row says is only believed if nothing was run in any case, or if the
    /// approver signs it with the key that went inside the proposal.
    pub fn check(&mut self, store: &AppStore) -> Result<ProposalStatus, StorageError> {
        if let Some(end) = &self.end {
            return Ok(end.clone());
        }
        // Before reading the row: whatever an approver wrote before ending is then in it.
        let is_gone = self.approver_is_gone(store)?;
        let Some((state, answer)) = self.read(store)? else {
            return self.finish(store, ProposalStatus::Answered(ProposalAnswer::Unknown));
        };
        if let Some(answer) = answer.and_then(|sealed| self.answer_key.open(self.ticket, &sealed)) {
            return self.finish(store, ProposalStatus::Answered(answer));
        }
        let is = |expected: State| state == expected.as_str();
        let end = if is(State::Pending) {
            let end = if self.expiry.is_over() {
                ProposalAnswer::Expired
            } else if is_gone {
                ProposalAnswer::Void
            } else {
                return Ok(ProposalStatus::Pending);
            };
            if !self.ticket.advance(&store.conn, end.arrow(), None)? {
                // It has just changed: the next time tells how.
                return Ok(ProposalStatus::Pending);
            }
            end
        } else if is(State::Running) {
            self.seen_running = true;
            if !is_gone {
                return Ok(ProposalStatus::Running);
            }
            ProposalAnswer::Unknown
        } else if is(State::Void)
            && !self.seen_running
            && (is_gone || self.approver_is_gone(store)?)
        {
            // By the next approver, which does not have the key to say so.
            ProposalAnswer::Void
        } else {
            ProposalAnswer::Unknown
        };
        self.finish(store, ProposalStatus::Answered(end))
    }

    /// Takes it back. If it is too late, returns how it goes.
    pub fn withdraw(&mut self, store: &AppStore) -> Result<ProposalStatus, StorageError> {
        let arrow = (State::Pending, State::Withdrawn);
        if self.end.is_none() && self.ticket.advance(&store.conn, arrow, None)? {
            return self.finish(store, ProposalStatus::Withdrawn);
        }
        self.check(store)
    }

    fn finish(
        &mut self,
        store: &AppStore,
        end: ProposalStatus,
    ) -> Result<ProposalStatus, StorageError> {
        self.end = Some(end.clone());
        // If it cannot be, the approver deletes it later.
        let _ = store.conn.execute(
            "DELETE FROM agent_proposals WHERE id = ?1",
            params![self.id().to_string()],
        );
        Ok(end)
    }

    fn approver_is_gone(&self, store: &AppStore) -> Result<bool, StorageError> {
        let published = store.published_approver()?.map(|(session, _)| session);
        Ok(published != Some(self.ticket.session) || !store.has_approver()?)
    }

    fn read(&self, store: &AppStore) -> Result<Option<StateAndAnswer>, StorageError> {
        let found = store.conn.query_row(
            "SELECT state, answer FROM agent_proposals WHERE id = ?1 AND session = ?2",
            params![self.id().to_string(), self.ticket.session.to_string()],
            // Anything of another type was not written by DB Craft.
            |row| Ok((row.get(0).unwrap_or_default(), row.get(1).ok())),
        );
        Ok(found.optional()?)
    }
}
