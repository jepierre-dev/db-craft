//! The approver: receives the changes that agents propose, passes to the window the ones that
//! the user can decide about, and runs the ones they approve. It has its own thread and its own
//! connection to the local database.
//!
//! Nothing read from disk approves anything. `claim` is only called with the proposal that the
//! button took out of the memory of the window.
//!
//! This thread is the one that stops what is running, so nothing here may wait for a server or for
//! the vault: that is for `write_lookups` and `write_run`. Nor for another program that is writing in
//! the local database: whatever has to be written down goes first to a list, and is tried for an
//! instant at each look. Only an approval waits, because then there is nothing to stop. The user is
//! always told before any of that.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dbcraft_core::{
    visible_line, AgentAccess, ConnectionConfig, DriverRegistry, Foresight, WriteFingerprint,
    WriteTarget,
};
use dbcraft_storage::{
    AgentCall, AgentOutcome, AppStore, Approver, ProposalAnswer, ReceivedProposal, StorageError,
    StoreSource,
};
use tokio::runtime::Handle;
use uuid::Uuid;

use crate::runtime::vault_turn::VaultTurn;
use crate::runtime::write_limits::{ProposalLimits, Waiting};
use crate::runtime::write_lookups::Lookups;
use crate::runtime::write_run::{
    local_trouble, not_started, propose_again, run, sentence, still_allowed, Guard, Order, RunEnd,
    APP_IS_CLOSING, STOPPED_BY_USER,
};
use crate::state::agents::ANSWERED_CHANGE;
use crate::state::connection_groups::group_of;
use crate::state::write_review::{WriteDecision, WriteEnd, WriteProposal, EXPIRED};

const POLL: Duration = Duration::from_secs(1);
/// While agents may not write anywhere. Another window, or this one, can allow it at any time.
const IDLE: Duration = Duration::from_secs(5);
/// For what was running to be undone when the application closes.
const EXIT_WAIT: Duration = Duration::from_secs(5);
/// For the local database, while another program is writing in it.
const HURRY: Duration = Duration::from_millis(50);
/// The same for what cannot be left for later. Whatever is tried again is not told before this.
const PATIENCE: Duration = Duration::from_secs(5);
/// Proposals that are over, but the user may still be answering.
const MAX_REMEMBERED: usize = 16;

const CHANGED: &str = "La conexión o su permiso cambió desde que se propuso.";
const GONE: &str = "Ya no espera respuesta: el agente la retiró, o alguien la alteró.";
/// The user answered another proposal of the same change.
const REJECTED_WITH_ANOTHER: &str = "Rechazaste este mismo cambio en otra propuesta.";

pub enum DeskEvent {
    Received(Box<WriteProposal>),
    /// It can no longer be approved.
    Withdrawn {
        id: Uuid,
        why: &'static str,
    },
    Ended {
        id: Uuid,
        end: WriteEnd,
    },
    Failed(String),
}

enum Message {
    Decided(WriteDecision),
    Ran(RunEnd),
    Looked(Uuid, Foresight),
    /// The permissions may have changed: there is no need to wait for the next look.
    Look,
    Close,
}

pub struct WriteDesk {
    tx: Sender<Message>,
    events: Receiver<DeskEvent>,
    unsaved: Arc<AtomicUsize>,
}

/// A reason can carry the name of a table, which must not look like more lines of the answer.
fn in_a_line(reason: &str) -> String {
    let shown = visible_line(reason, |_| true).segments.into_iter();
    shown.map(|segment| segment.text).collect()
}

impl WriteDesk {
    pub fn start(
        source: StoreSource,
        registry: DriverRegistry,
        runtime: Handle,
        ctx: egui::Context,
    ) -> std::io::Result<Self> {
        let (tx, messages) = channel();
        let (event_tx, events) = channel();
        let from_runs = tx.clone();
        let tx_of_lookups = tx.clone();
        let unsaved = Arc::new(AtomicUsize::new(0));
        let unsaved_of_desk = Arc::clone(&unsaved);
        std::thread::Builder::new()
            .name("dbcraft-writes".to_string())
            .spawn(move || {
                let vault = VaultTurn::new();
                let from_lookups = tx_of_lookups;
                let lookups = Lookups::new(
                    source.clone(),
                    registry.clone(),
                    runtime.clone(),
                    vault.clone(),
                    move |id, found| {
                        let _ = from_lookups.send(Message::Looked(id, found));
                    },
                );
                let emit = move |event| {
                    let _ = event_tx.send(event);
                    ctx.request_repaint();
                };
                match source.open() {
                    Ok(store) => Desk {
                        source,
                        store,
                        registry,
                        runtime,
                        from_runs,
                        emit,
                        approver: None,
                        waiting: Vec::new(),
                        over: Vec::new(),
                        running: None,
                        lookups,
                        vault,
                        untold: Vec::new(),
                        limits: ProposalLimits::default(),
                        is_failing: false,
                        busy_since: None,
                        unwritten: Vec::new(),
                        lowering: Vec::new(),
                        unsaved: unsaved_of_desk,
                    }
                    .attend(&messages),
                    Err(err) => emit(DeskEvent::Failed(err.to_string())),
                }
            })?;
        Ok(Self {
            tx,
            events,
            unsaved,
        })
    }

    /// Whether the user has taken away a permission that is not written yet.
    pub fn is_taking_permission_away(&self) -> bool {
        self.unsaved.load(Ordering::SeqCst) > 0
    }

    pub fn decide(&self, decision: WriteDecision) {
        // From this moment, even if the thread has not seen it.
        if let WriteDecision::Reject {
            withdraw_permission: true,
            ..
        } = decision
        {
            self.unsaved.fetch_add(1, Ordering::SeqCst);
        }
        let _ = self.tx.send(Message::Decided(decision));
    }

    pub fn look_now(&self) {
        let _ = self.tx.send(Message::Look);
    }

    pub fn drain_events(&self) -> Vec<DeskEvent> {
        self.events.try_iter().collect()
    }

    /// Undoes what is running and gives up what is waiting.
    pub fn finish(self) {
        let _ = self.tx.send(Message::Close);
        let deadline = Instant::now() + EXIT_WAIT * 2;
        // The channel closes when the thread ends.
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            if self.events.recv_timeout(left).is_err() {
                break;
            }
        }
    }
}

impl Drop for WriteDesk {
    fn drop(&mut self) {
        let _ = self.tx.send(Message::Close);
    }
}

/// Why something approved does not run.
struct Refused {
    for_user: String,
    /// What is left to tell the agent and to write down.
    unasked: Option<Box<(Asked, ProposalAnswer)>>,
}

/// Without `Debug`, because of its SQL.
struct Asked {
    received: ReceivedProposal,
    target: WriteTarget,
    fingerprint: WriteFingerprint,
    since: Instant,
    /// The user can answer it. Before, DB Craft is still looking at what it would change.
    is_shown: bool,
}

struct Running {
    id: Uuid,
    server: Uuid,
    /// In the record of what agents do. Until it is closed it says that nobody knows.
    entry: i64,
    since: Instant,
    guard: Arc<Guard>,
}

/// Something for the record of what agents do.
struct Unwritten {
    line: Line,
    outcome: AgentOutcome,
    rows: Option<u64>,
    elapsed: u64,
}

enum Line {
    New(AgentCall),
    /// It was already there, without saying how it ended.
    Open(i64),
}

struct Desk<E> {
    source: StoreSource,
    store: AppStore,
    registry: DriverRegistry,
    /// The one of the other connections, which share their SSH tunnels.
    runtime: Handle,
    from_runs: Sender<Message>,
    emit: E,
    /// `None` while agents may not write anywhere, or if another window has the job.
    approver: Option<Approver>,
    waiting: Vec<Asked>,
    /// With why, in case the user has pressed the button before knowing it.
    over: Vec<(Asked, &'static str)>,
    running: Option<Running>,
    /// Of the ones in `waiting` that are not shown yet.
    lookups: Lookups,
    vault: VaultTurn,
    /// Answers that are not written yet.
    untold: Vec<(Uuid, ProposalAnswer)>,
    limits: ProposalLimits,
    is_failing: bool,
    /// Since when the local database has been busy, if it is.
    busy_since: Option<Instant>,
    /// For the record, in order. Without the endings it would go on saying that nobody knows whether
    /// something was saved.
    unwritten: Vec<Unwritten>,
    /// Connections where the user has just taken away the permission to write.
    lowering: Vec<Uuid>,
    /// How many times it was asked, and neither written nor told that it could not be.
    unsaved: Arc<AtomicUsize>,
}

impl<E: Fn(DeskEvent)> Desk<E> {
    fn attend(mut self, messages: &Receiver<Message>) {
        self.set_patience(HURRY);
        loop {
            let looked = self.look();
            self.report(looked);
            let waiting = &self.waiting;
            self.lookups
                .tend(|id| waiting.iter().any(|asked| asked.received.id == id));
            let rest = match self.approver.is_some() || self.is_allowed_somewhere().unwrap_or(false)
            {
                true => POLL,
                false => IDLE,
            };
            match messages.recv_timeout(rest) {
                Ok(Message::Decided(decision)) => self.decided(decision),
                Ok(Message::Ran(end)) => self.ended(end),
                Ok(Message::Looked(id, found)) => self.looked(id, found),
                Ok(Message::Look) | Err(RecvTimeoutError::Timeout) => {}
                Ok(Message::Close) | Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        self.close(messages);
    }

    fn set_patience(&self, patience: Duration) {
        // It only keeps a number.
        let _ = self.store.set_patience(patience);
        if let Some(approver) = &self.approver {
            let _ = approver.set_patience(patience);
        }
    }

    /// Said once, however many times in a row it fails. That it is busy, only if it goes on.
    fn report(&mut self, result: Result<(), StorageError>) {
        let Err(err) = result else {
            self.is_failing = false;
            self.busy_since = None;
            return;
        };
        let mut text = err.to_string();
        if err.is_busy() {
            let since = *self.busy_since.get_or_insert_with(Instant::now);
            if since.elapsed() < PATIENCE {
                return;
            }
            let pending = match self.lowering.is_empty() {
                true => "",
                false => " Todavía no se ha guardado que los agentes dejen de escribir.",
            };
            text = format!(
                "{}{pending} DB Craft lo sigue intentando.",
                sentence(local_trouble(&err))
            );
        }
        if !std::mem::replace(&mut self.is_failing, true) {
            (self.emit)(DeskEvent::Failed(text));
        }
    }

    fn is_allowed_somewhere(&self) -> Result<bool, StorageError> {
        let connections = self.store.connections_for_agents()?;
        Ok(connections.iter().any(|(_, a)| *a == AgentAccess::Write))
    }

    fn look(&mut self) -> Result<(), StorageError> {
        // What the user has just decided, which the rest has to see.
        let before = self.write_down();
        let looked = self.look_around();
        // What came out of it, unless it is clear that it has to wait.
        let after = before.and_then(|()| self.write_down());
        looked.and(after)
    }

    /// If the permission is still there. What the user took away is gone, written or not.
    fn still_allowed(
        &self,
        target: &WriteTarget,
    ) -> Result<Option<ConnectionConfig>, StorageError> {
        match self.is_lowering(target.connection_id) {
            true => Ok(None),
            false => still_allowed(&self.store, target),
        }
    }

    fn is_lowering(&self, connection: Uuid) -> bool {
        self.lowering.contains(&connection)
    }

    fn look_around(&mut self) -> Result<(), StorageError> {
        // First of all, so that nothing goes on waiting under a permission that is gone.
        for asked in std::mem::take(&mut self.waiting) {
            // If it cannot be read now, the approval will look at it again.
            match self.still_allowed(&asked.target) {
                Ok(None) => self.give_up(asked, &ProposalAnswer::Void, CHANGED),
                Ok(Some(_)) | Err(_) => self.waiting.push(asked),
            }
        }
        // If it cannot be read nobody has taken it away, and the proposals would be lost.
        if self.running.is_none() && !self.is_allowed_somewhere()? {
            // Without it nobody could write the answers that are left.
            if self.untold.is_empty() {
                self.approver = None;
            }
            return Ok(());
        }
        if self.approver.is_none() {
            self.become_approver()?;
        }
        let Some(approver) = &mut self.approver else {
            return Ok(());
        };
        let polled = approver.poll()?;
        for id in polled.gone {
            if let Some(asked) = take(&mut self.waiting, id) {
                match asked.received.is_expired() {
                    true => self.lost(asked, AgentOutcome::Expired, EXPIRED),
                    false => self.lost(asked, AgentOutcome::Void, GONE),
                }
            }
        }
        if polled.replaced {
            // Somebody published another key, so nobody can hear these answers any more. The lock
            // has to be let go before taking it again.
            self.approver = None;
            for asked in std::mem::take(&mut self.waiting) {
                self.lost(asked, AgentOutcome::Void, GONE);
            }
            return self.become_approver();
        }
        for received in polled.new {
            self.receive(received);
        }
        Ok(())
    }

    /// It opens the local database again, which waits for others, so not while something runs.
    fn become_approver(&mut self) -> Result<(), StorageError> {
        if self.running.is_none() {
            self.approver = self.store.become_approver()?;
            self.set_patience(HURRY);
        }
        Ok(())
    }

    fn receive(&mut self, received: ReceivedProposal) {
        let id = received.id;
        match self.judge(&received) {
            Ok((config, proposal)) => {
                self.waiting.push(Asked {
                    target: proposal.target().clone(),
                    fingerprint: proposal.fingerprint().clone(),
                    received,
                    since: Instant::now(),
                    is_shown: false,
                });
                self.lookups.add(config, proposal);
            }
            Err(reason) => {
                self.tell(id, ProposalAnswer::NotAllowed { reason });
                let connection = received.content.connection_id;
                let connections = self.store.list_connections().unwrap_or_default();
                let named = connections.into_iter().find(|c| c.id == connection);
                let call = call(&received, named.map(|c| (c.id, c.name)));
                self.note(&call, AgentOutcome::Denied, Instant::now());
            }
        }
    }

    /// The error says why the user is not even asked. It is for the agent.
    fn judge(
        &self,
        received: &ReceivedProposal,
    ) -> Result<(ConnectionConfig, WriteProposal), String> {
        let content = &received.content;
        let connections = self.store.connections_for_agents();
        let connections = connections.map_err(|err| propose_again(&err))?;
        if self.is_lowering(content.connection_id) {
            return Err(CHANGED.to_string());
        }
        let allowed = connections
            .iter()
            .find(|(c, access)| c.id == content.connection_id && *access == AgentAccess::Write);
        let (config, _) = allowed.ok_or(CHANGED)?;
        let target = WriteTarget::of(config);
        let expires_at = received.expires_at();
        let mut proposal = WriteProposal::new(received.id, content.clone(), target, expires_at)?;
        proposal.set_group(group_of(config));
        let servers = self.waiting.iter().map(|asked| asked.received.server);
        let servers = servers.chain(self.running.iter().map(|running| running.server));
        let waiting = Waiting {
            all: servers.clone().count(),
            same_server: servers.filter(|server| *server == received.server).count(),
        };
        let (connection, now) = (content.connection_id, Instant::now());
        let fingerprint = proposal.fingerprint();
        if let Some(reason) = self.limits.refusal(connection, fingerprint, &waiting, now) {
            return Err(reason);
        }
        Ok((config.clone(), proposal))
    }

    /// Now it is known which other tables would change, or that it cannot be known.
    fn looked(&mut self, id: Uuid, foresight: Foresight) {
        let Some(mut proposal) = self.lookups.take(id) else {
            return;
        };
        if let Some(refusal) = &foresight.refusal {
            if let Some(asked) = take(&mut self.waiting, id) {
                let reason = sentence(&in_a_line(refusal));
                self.tell(id, ProposalAnswer::NotAllowed { reason });
                self.note(&asked.call(), AgentOutcome::Denied, asked.since);
            }
            return;
        }
        let Some(asked) = self.waiting.iter_mut().find(|a| a.received.id == id) else {
            return;
        };
        if asked.received.is_expired() {
            // The next look closes it.
            return;
        }
        asked.is_shown = true;
        proposal.set_foresight(foresight);
        (self.emit)(DeskEvent::Received(proposal));
    }

    fn decided(&mut self, decision: WriteDecision) {
        match decision {
            WriteDecision::Approve(proposal) => {
                let id = proposal.id();
                // Nothing else runs meanwhile, or it is refused before writing.
                self.set_patience(PATIENCE);
                let approved = self.approve(proposal);
                self.set_patience(HURRY);
                if let Err(refused) = approved {
                    let end = WriteEnd::NotRun(refused.for_user);
                    (self.emit)(DeskEvent::Ended { id, end });
                    if let Some(unasked) = refused.unasked {
                        let (asked, answer) = *unasked;
                        self.close_unasked(&asked, &answer);
                    }
                }
            }
            WriteDecision::Reject {
                id,
                withdraw_permission,
            } => self.reject(id, withdraw_permission),
            WriteDecision::Stop(id) => {
                if let Some(running) = self.running.as_ref().filter(|r| r.id == id) {
                    running.guard.stop(STOPPED_BY_USER);
                }
            }
        }
    }

    fn approve(&mut self, proposal: Box<WriteProposal>) -> Result<(), Refused> {
        let id = proposal.id();
        let Some(asked) = take(&mut self.waiting, id) else {
            let over = self.over.iter().find(|(asked, _)| asked.received.id == id);
            return Err(Refused {
                for_user: over.map_or(GONE, |(_, why)| why).to_string(),
                unasked: None,
            });
        };
        let guard_and_order = self.check_and_claim(&asked, proposal);
        let (guard, order) = match guard_and_order {
            Ok(ready) => ready,
            Err((for_user, answer)) => {
                return Err(Refused {
                    for_user,
                    unasked: Some(Box::new((asked, answer))),
                })
            }
        };
        let since = Instant::now();
        let call = asked.call();
        let entry = match self.store.begin_agent_write(&call) {
            Ok(entry) => entry,
            Err(err) => {
                // Without the entry nobody would know that it ran.
                let answer = ProposalAnswer::Failed {
                    statement: None,
                    message: propose_again(&err),
                    unconfirmed: false,
                };
                return Err(Refused {
                    for_user: not_started(&err),
                    unasked: Some(Box::new((asked, answer))),
                });
            }
        };
        self.limits.approve(asked.target.connection_id);
        self.running = Some(Running {
            id,
            server: asked.received.server,
            entry,
            since,
            guard: Arc::clone(&guard),
        });
        let (source, registry) = (self.source.clone(), self.registry.clone());
        let work = self
            .runtime
            .spawn(run(order, guard, source, registry, self.vault.clone()));
        let tx = self.from_runs.clone();
        self.runtime.spawn(async move {
            // Without an answer the dialog would wait forever.
            let end = work.await.unwrap_or_else(|_| RunEnd::crashed());
            let _ = tx.send(Message::Ran(end));
        });
        Ok(())
    }

    /// The last look before running, and the claim on disk. The error says why not, to the user and
    /// to the agent.
    fn check_and_claim(
        &mut self,
        asked: &Asked,
        proposal: Box<WriteProposal>,
    ) -> Result<(Arc<Guard>, Order), (String, ProposalAnswer)> {
        let void = |why: &str| (why.to_string(), ProposalAnswer::Void);
        let expired = || (EXPIRED.to_string(), ProposalAnswer::Expired);
        let trouble = |err: StorageError| {
            let reason = propose_again(&err);
            (not_started(&err), ProposalAnswer::NotStarted { reason })
        };
        if self.running.is_some() {
            return Err(void("Otro cambio se está ejecutando todavía."));
        }
        if proposal.is_expired() || asked.received.is_expired() {
            return Err(expired());
        }
        // What was on screen, not what was noted when it arrived.
        match self.still_allowed(proposal.target()) {
            Ok(Some(_)) => {}
            Ok(None) => return Err(void(CHANGED)),
            Err(err) => return Err(trouble(err)),
        }
        let id = proposal.id();
        let order = Order::new(proposal);
        // Before claiming it: from then on, the agent is told that it ran or that it failed.
        let store = self.source.open();
        let store = store.map_err(trouble)?;
        let guard = Arc::new(Guard::new(store, &order));
        match self.approver.as_mut().map(|approver| approver.claim(id)) {
            Some(Ok(true)) => Ok((guard, order)),
            // It could not be written, which is not the agent taking it back.
            Some(Err(err)) => Err(trouble(err)),
            // Waiting to write it may have taken the time that was left.
            _ if asked.received.is_expired() => Err(expired()),
            Some(Ok(false)) | None => Err(void(GONE)),
        }
    }

    fn ended(&mut self, RunEnd { end, answer }: RunEnd) {
        let Some(running) = self.running.take() else {
            return;
        };
        let rows = match &answer {
            ProposalAnswer::Done { affected, .. } => affected
                .iter()
                .flatten()
                .copied()
                .reduce(u64::saturating_add),
            _ => None,
        };
        let ending = Unwritten {
            line: Line::Open(running.entry),
            outcome: answer.outcome(),
            rows,
            elapsed: millis(running.since),
        };
        let id = running.id;
        (self.emit)(DeskEvent::Ended { id, end });
        self.unwritten.push(ending);
        self.tell(id, answer);
    }

    /// Everything that is pending. What cannot be written now is tried again at the next look, so
    /// that a busy database takes three instants and not one for each thing.
    fn write_down(&mut self) -> Result<(), StorageError> {
        let lowered = self.lower();
        let written = self.write_lines();
        let answered = self.write_answers();
        lowered.and(written).and(answered)
    }

    fn write_lines(&mut self) -> Result<(), StorageError> {
        while let Some(next) = self.unwritten.first_mut() {
            let entry = match &next.line {
                Line::Open(entry) => *entry,
                Line::New(call) => self.store.begin_agent_call(call)?,
            };
            next.line = Line::Open(entry);
            self.store
                .finish_agent_call(entry, next.outcome, next.rows, next.elapsed)?;
            self.unwritten.remove(0);
        }
        Ok(())
    }

    fn write_answers(&mut self) -> Result<(), StorageError> {
        let Some(approver) = &mut self.approver else {
            // Another window has the job, and has closed what was left.
            self.untold.clear();
            return Ok(());
        };
        while let Some((id, answer)) = self.untold.first() {
            approver.settle(*id, answer)?;
            self.untold.remove(0);
        }
        Ok(())
    }

    fn lower(&mut self) -> Result<(), StorageError> {
        while let Some(connection) = self.lowering.first() {
            // Only downwards: another window may have left less than reading.
            let lowered = self
                .store
                .lower_agent_access(*connection, AgentAccess::Read);
            if let Err(err) = lowered {
                // Tried until it is done. Whoever closes before is told.
                if err.is_busy() {
                    return Err(err);
                }
                self.lowering.remove(0);
                self.not_lowered(&err.to_string());
                continue;
            }
            self.lowering.remove(0);
            self.unsaved.fetch_sub(1, Ordering::SeqCst);
        }
        Ok(())
    }

    /// The user has to do it in another place, and nothing else will.
    fn not_lowered(&self, why: &str) {
        let text = "No se pudo quitar la escritura a los agentes. Quítala en «Agentes de IA».";
        (self.emit)(DeskEvent::Failed(format!("{text} {why}").trim_end().into()));
        self.unsaved.fetch_sub(1, Ordering::SeqCst);
    }

    fn reject(&mut self, id: Uuid, withdraw_permission: bool) {
        // The user may have answered while it was being withdrawn, and that counts too.
        let asked = match take(&mut self.waiting, id) {
            Some(asked) => {
                self.close_unasked(&asked, &ProposalAnswer::Rejected);
                asked
            }
            None => match self.over.iter().position(|(o, _)| o.received.id == id) {
                Some(at) => self.over.remove(at).0,
                None => {
                    if withdraw_permission {
                        self.not_lowered("");
                    }
                    return;
                }
            },
        };
        let connection = asked.target.connection_id;
        // The answer is for the change: the same one proposed again does not ask twice.
        let (same, others) = std::mem::take(&mut self.waiting)
            .into_iter()
            .partition(|other| {
                other.target.connection_id == connection && other.fingerprint == asked.fingerprint
            });
        self.waiting = others;
        for other in same {
            self.give_up(other, &ProposalAnswer::Rejected, REJECTED_WITH_ANOTHER);
        }
        self.limits
            .reject(connection, asked.fingerprint, Instant::now());
        if withdraw_permission {
            self.lowering.push(connection);
        }
    }

    /// Answers and records something that never ran.
    fn close_unasked(&mut self, asked: &Asked, answer: &ProposalAnswer) {
        self.tell(asked.received.id, answer.clone());
        self.note(&asked.call(), answer.outcome(), asked.since);
    }

    fn give_up(&mut self, asked: Asked, answer: &ProposalAnswer, why: &'static str) {
        self.tell(asked.received.id, answer.clone());
        self.lost(asked, answer.outcome(), why);
    }

    /// It ended without the user, and the agent already knows it or cannot be told.
    fn lost(&mut self, asked: Asked, outcome: AgentOutcome, why: &'static str) {
        self.note(&asked.call(), outcome, asked.since);
        if !asked.is_shown {
            return;
        }
        let id = asked.received.id;
        (self.emit)(DeskEvent::Withdrawn { id, why });
        self.over.push((asked, why));
        if self.over.len() > MAX_REMEMBERED {
            self.over.remove(0);
        }
    }

    fn tell(&mut self, id: Uuid, answer: ProposalAnswer) {
        self.untold.push((id, answer));
    }

    fn note(&mut self, call: &AgentCall, outcome: AgentOutcome, since: Instant) {
        self.unwritten.push(Unwritten {
            line: Line::New(call.clone()),
            outcome,
            rows: None,
            elapsed: millis(since),
        });
    }

    fn close(mut self, messages: &Receiver<Message>) {
        if let Some(running) = &self.running {
            running.guard.stop(APP_IS_CLOSING);
            let deadline = Instant::now() + EXIT_WAIT;
            while self.running.is_some() {
                let left = deadline.saturating_duration_since(Instant::now());
                match messages.recv_timeout(left) {
                    Ok(Message::Ran(end)) => self.ended(end),
                    // Nobody decides anything any more.
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
        }
        for asked in std::mem::take(&mut self.waiting) {
            self.close_unasked(&asked, &ProposalAnswer::Void);
        }
        // There will be no other look.
        self.set_patience(PATIENCE);
        let _ = self.write_down();
    }
}

impl Asked {
    fn call(&self) -> AgentCall {
        let WriteTarget {
            connection_id,
            name,
            ..
        } = &self.target;
        call(&self.received, Some((*connection_id, name.clone())))
    }
}

fn call(received: &ReceivedProposal, connection: Option<(Uuid, String)>) -> AgentCall {
    AgentCall {
        client: received.content.client.clone(),
        connection,
        tool: ANSWERED_CHANGE.to_string(),
        sql: Some(received.content.sql.clone()),
    }
}

fn take(asked: &mut Vec<Asked>, id: Uuid) -> Option<Asked> {
    let at = asked.iter().position(|asked| asked.received.id == id)?;
    Some(asked.remove(at))
}

fn millis(since: Instant) -> u64 {
    u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
#[path = "write_desk_tests.rs"]
mod tests;
