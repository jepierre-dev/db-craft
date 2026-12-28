//! The changes proposed by this process. Only it can ask how they go, and it takes them back
//! when its client leaves.
use std::sync::PoisonError;

use dbcraft_storage::{AppStore, ProposalAnswer, ProposalContent, ProposalStatus, SentProposal};
use tokio::time::Instant;
use uuid::Uuid;

use crate::gate::{CallError, Gate};

/// Answers that can still be asked for again.
const MAX_KEPT: usize = 32;

/// A proposal ready to go, and the entry of the activity record that tells its story.
pub(crate) struct Outgoing {
    pub content: ProposalContent,
    pub connection_name: String,
    pub entry: i64,
    pub started: Instant,
}

pub(crate) enum Delivery {
    Sent(Uuid),
    TooMany,
    /// There is no window of DB Craft that can ask the user.
    NobodyToAsk,
}

pub(crate) struct Desk {
    /// Tells the approver which proposals come from the same process.
    server: Uuid,
    /// The oldest first.
    sent: Vec<Sent>,
    is_closed: bool,
}

struct Sent {
    proposal: SentProposal,
    connection: (Uuid, String),
    status: ProposalStatus,
    /// Nobody wants it any more, but it could not be taken back yet.
    is_unwanted: bool,
    /// Open until the proposal ends, however many calls that takes.
    entry: i64,
    started: Instant,
}

impl Desk {
    pub fn new() -> Self {
        Self {
            server: Uuid::new_v4(),
            sent: Vec::new(),
            is_closed: false,
        }
    }

    fn refresh(&mut self, store: &AppStore) {
        for sent in &mut self.sent {
            sent.refresh(store);
        }
        let mut extra = self.sent.len().saturating_sub(MAX_KEPT);
        self.sent.retain(|sent| {
            let is_dropped = extra > 0 && sent.has_ended();
            extra -= usize::from(is_dropped);
            !is_dropped
        });
    }

    fn find(&mut self, id: Uuid) -> Option<&mut Sent> {
        self.sent.iter_mut().find(|sent| sent.proposal.id() == id)
    }
}

impl Sent {
    fn has_ended(&self) -> bool {
        self.status.outcome().is_some()
    }

    /// If the local data cannot be read, what was known stays: the agent must not think that a
    /// change that is still waiting has failed.
    fn refresh(&mut self, store: &AppStore) {
        if self.has_ended() {
            return;
        }
        let status = if self.is_unwanted {
            self.proposal.withdraw(store)
        } else {
            self.proposal.check(store)
        };
        let Ok(status) = status else { return };
        self.status = status;
        if let Some(outcome) = self.status.outcome() {
            let elapsed = u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX);
            let rows = affected_rows(&self.status);
            // The entry stays as not finished.
            let _ = store.finish_agent_call(self.entry, outcome, rows, elapsed);
        }
    }
}

/// All the statements together. `None` if the engine counted none.
fn affected_rows(status: &ProposalStatus) -> Option<u64> {
    let ProposalStatus::Answered(ProposalAnswer::Done { affected, .. }) = status else {
        return None;
    };
    affected
        .iter()
        .flatten()
        .copied()
        .reduce(u64::saturating_add)
}

impl Gate {
    /// Leaves the proposal for the window of DB Craft and notes it down, both or none.
    pub async fn deliver(&self, outgoing: Outgoing, max: usize) -> Result<Delivery, CallError> {
        let delivery = self.at_desk(move |desk, store| {
            desk.refresh(store);
            if desk.is_closed {
                return Ok(Err(CallError::Cancelled));
            }
            if desk.sent.iter().filter(|sent| !sent.has_ended()).count() >= max {
                return Ok(Ok(Delivery::TooMany));
            }
            let Some(proposal) = store.deliver_proposal(desk.server, &outgoing.content)? else {
                return Ok(Ok(Delivery::NobodyToAsk));
            };
            let id = proposal.id();
            desk.sent.push(Sent {
                proposal,
                connection: (outgoing.content.connection_id, outgoing.connection_name),
                status: ProposalStatus::Pending,
                is_unwanted: false,
                entry: outgoing.entry,
                started: outgoing.started,
            });
            Ok(Ok(Delivery::Sent(id)))
        });
        delivery.await?
    }

    /// The connection it was for. `None` if this process did not propose it.
    pub async fn proposed_for(&self, id: Uuid) -> Result<Option<(Uuid, String)>, CallError> {
        let found = move |desk: &mut Desk, _: &AppStore| {
            Ok(desk.find(id).map(|sent| sent.connection.clone()))
        };
        self.at_desk(found).await
    }

    pub async fn proposal(&self, id: Uuid) -> Result<Option<ProposalStatus>, CallError> {
        self.look(id, false).await
    }

    /// Takes it back, unless the user has already approved it.
    pub async fn withdraw(&self, id: Uuid) -> Result<Option<ProposalStatus>, CallError> {
        self.look(id, true).await
    }

    async fn look(&self, id: Uuid, is_unwanted: bool) -> Result<Option<ProposalStatus>, CallError> {
        self.at_desk(move |desk, store| {
            Ok(desk.find(id).map(|sent| {
                sent.is_unwanted |= is_unwanted;
                sent.refresh(store);
                sent.status.clone()
            }))
        })
        .await
    }

    /// The client has left: takes everything back, and nothing else can be proposed.
    pub async fn close_desk(&self) {
        let close = |desk: &mut Desk, store: &AppStore| {
            desk.is_closed = true;
            for sent in &mut desk.sent {
                sent.is_unwanted = true;
            }
            desk.refresh(store);
            Ok(())
        };
        // Already reported to the error stream. What is left expires on its own.
        let _ = self.at_desk(close).await;
    }

    async fn at_desk<T: Send + 'static>(
        &self,
        action: impl FnOnce(&mut Desk, &AppStore) -> Result<T, dbcraft_storage::StorageError>
            + Send
            + 'static,
    ) -> Result<T, CallError> {
        let desk = self.desk();
        self.with(move |store| {
            action(
                &mut desk.lock().unwrap_or_else(PoisonError::into_inner),
                store,
            )
        })
        .await
    }
}
