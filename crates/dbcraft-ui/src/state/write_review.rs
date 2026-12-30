//! Changes that agents propose, from their arrival until the user has read how they ended.
//!
//! The approval exists only here: `approve` takes the proposal out of memory and hands it over
//! once. Nothing in this file runs anything.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use dbcraft_core::{
    leading_keywords, review_write, EngineKind, Foresight, ReviewedStatement, WriteError,
    WriteReport, WriteReview, WriteTarget,
};
use dbcraft_storage::{ProposalContent, PROPOSAL_LIFETIME};
use uuid::Uuid;

use crate::state::write_reading::{CodeRows, Page, Reading};
use crate::state::write_repeats::{Approvals, Change, Repeats};
use crate::state::write_shown::ShownProposal;

pub const EXPIRED: &str =
    "Caducó: pasaron 10 minutos sin respuesta. El agente puede volver a proponerlo.";

/// A change waiting for the user. What is shown, what is warned about and what runs are this same
/// value, which nothing can alter. Without `Debug`: the SQL must not reach a log.
pub struct WriteProposal {
    id: Uuid,
    sql: Arc<str>,
    target: WriteTarget,
    /// Of the connection, so that the user knows which one it is. It decides nothing.
    group: Option<String>,
    review: WriteReview,
    change: Change,
    /// What its statements would change in tables they do not name. Empty until it is looked at.
    foresight: Foresight,
    max_rows: Option<u64>,
    client: Option<String>,
    reason: Option<String>,
    expires_at: DateTime<Utc>,
    deadline: Instant,
}

impl WriteProposal {
    /// The error says why it cannot be shown to the user.
    pub fn new(
        id: Uuid,
        content: ProposalContent,
        target: WriteTarget,
        expires_at: DateTime<Utc>,
    ) -> Result<Self, String> {
        let review = review_write(&content.sql, target.engine).map_err(|err| err.to_string())?;
        if review.changes_rows() && content.max_rows.is_none() {
            return Err("falta el máximo de filas que puede cambiar.".to_string());
        }
        let left = (expires_at - Utc::now()).to_std().unwrap_or_default();
        Ok(Self {
            id,
            sql: content.sql.into(),
            change: Change::new(&target, review.fingerprint.clone()),
            target,
            group: None,
            review,
            foresight: Foresight::default(),
            max_rows: content.max_rows,
            client: content.client,
            reason: content.reason,
            expires_at,
            deadline: Instant::now() + left.min(PROPOSAL_LIFETIME),
        })
    }

    pub fn id(&self) -> Uuid {
        self.id
    }

    pub fn sql(&self) -> &Arc<str> {
        &self.sql
    }

    pub fn target(&self) -> &WriteTarget {
        &self.target
    }

    pub fn group(&self) -> Option<&str> {
        self.group.as_deref()
    }

    pub fn set_group(&mut self, group: Option<&str>) {
        self.group = group.map(str::to_string);
    }

    pub fn statements(&self) -> &[ReviewedStatement] {
        &self.review.statements
    }

    /// Each statement, as the text the engine would run.
    pub fn sql_statements(&self) -> Vec<&str> {
        let sql = &*self.sql;
        self.review
            .statements
            .iter()
            .map(|s| &sql[s.range.clone()])
            .collect()
    }

    pub fn foresight(&self) -> &Foresight {
        &self.foresight
    }

    /// What was learned by reading the structure of the database, before asking.
    pub fn set_foresight(&mut self, foresight: Foresight) {
        self.foresight = foresight;
    }

    /// To recognise it if it is proposed again.
    pub fn change(&self) -> &Change {
        &self.change
    }

    pub fn changes_rows(&self) -> bool {
        self.review.changes_rows()
    }

    pub fn max_rows(&self) -> Option<u64> {
        self.max_rows
    }

    pub fn client(&self) -> Option<&str> {
        self.client.as_deref()
    }

    pub fn reason(&self) -> Option<&str> {
        self.reason.as_deref()
    }

    /// Time to decide. By both clocks: one can be changed, and the other may stop while the
    /// computer sleeps.
    pub fn time_left(&self) -> Duration {
        let wall = (self.expires_at - Utc::now()).to_std().unwrap_or_default();
        wall.min(self.deadline.saturating_duration_since(Instant::now()))
    }

    pub fn is_expired(&self) -> bool {
        self.time_left().is_zero()
    }
}

/// What the user has decided, for whoever talks to the database and to the agent.
pub enum WriteDecision {
    /// The only copy there is: the proposal cannot be approved again.
    Approve(Box<WriteProposal>),
    Reject {
        id: Uuid,
        /// Agents must not propose more changes on that connection.
        withdraw_permission: bool,
    },
    /// Undo what is running.
    Stop(Uuid),
}

/// How an approved change ended.
pub enum WriteEnd {
    Ran(Result<WriteReport, WriteError>),
    /// It was stopped before touching the database. With the reason.
    NotRun(String),
}

/// What the dialog says. Only `Asking` has something to approve.
pub enum Stage {
    Asking(WriteProposal),
    /// It can still be read, and why it can no longer be approved.
    Stale(WriteProposal, String),
    Running {
        id: Uuid,
        change: ChangeSummary,
        stopping: bool,
    },
    Ended(ChangeSummary, WriteEnd),
}

/// What is left to show of a proposal that has been handed over.
pub struct ChangeSummary {
    pub connection: String,
    pub group: Option<String>,
    /// First word of each statement.
    pub statements: Vec<String>,
    pub engine: EngineKind,
    /// Before asking, it could not be known which other tables would change.
    pub unchecked: bool,
}

impl ChangeSummary {
    fn of(proposal: &WriteProposal) -> Self {
        let verb = |statement: &ReviewedStatement| {
            let sql = &proposal.sql[statement.range.clone()];
            let words = leading_keywords(sql, proposal.target.engine);
            words.into_iter().next().unwrap_or_default()
        };
        Self {
            connection: proposal.target.name.clone(),
            group: proposal.group.clone(),
            statements: proposal.statements().iter().map(verb).collect(),
            engine: proposal.target.engine,
            unchecked: proposal.foresight.incomplete,
        }
    }
}

pub struct WriteDialog {
    pub stage: Stage,
    /// Tells this dialog from any other one, so that it inherits neither its keyboard nor how far
    /// it was read.
    pub number: u64,
    /// The same for what it says.
    pub step: u32,
    /// Which lines have been on screen, and on which page: another one starts over.
    pub reading: Reading,
    pub page: Option<Page>,
    pub rows: CodeRows,
    /// The user wants to see the first line that is missing.
    pub goes_to_unseen: bool,
    pub repeats: Repeats,
    /// Prepared once by whoever paints it, who knows the font.
    pub shown: Option<Box<ShownProposal>>,
}

impl WriteDialog {
    fn go_to(&mut self, stage: impl FnOnce(Stage) -> Stage) {
        let gone = Stage::Ended(
            ChangeSummary {
                connection: String::new(),
                group: None,
                statements: Vec::new(),
                engine: EngineKind::Sqlite,
                unchecked: false,
            },
            WriteEnd::NotRun(String::new()),
        );
        self.stage = stage(std::mem::replace(&mut self.stage, gone));
        self.step += 1;
    }
}

#[derive(Default)]
pub struct AgentWrites {
    /// The oldest first.
    waiting: VecDeque<WriteProposal>,
    pub dialog: Option<WriteDialog>,
    decisions: Vec<WriteDecision>,
    approvals: Approvals,
    opened: u64,
    calls_for_attention: bool,
}

/// For whoever receives the proposals and runs them.
impl AgentWrites {
    pub fn receive(&mut self, proposal: WriteProposal) {
        self.waiting.push_back(proposal);
        self.calls_for_attention = true;
        self.look_for_repeats();
    }

    /// It can no longer be approved. If the user is reading it, the dialog says why.
    pub fn withdraw(&mut self, id: Uuid, why: &str) {
        self.waiting.retain(|proposal| proposal.id != id);
        self.make_stale(|proposal| proposal.id == id, why);
        self.look_for_repeats();
    }

    pub fn take_decisions(&mut self) -> Vec<WriteDecision> {
        std::mem::take(&mut self.decisions)
    }

    pub fn finish(&mut self, id: Uuid, end: WriteEnd) {
        self.approvals.finish(id, &end);
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        if matches!(&dialog.stage, Stage::Running { id: running, .. } if *running == id) {
            dialog.go_to(|stage| match stage {
                Stage::Running { change, .. } => Stage::Ended(change, end),
                other => other,
            });
        }
    }
}

impl AgentWrites {
    pub fn waiting(&self) -> usize {
        self.waiting.len()
    }

    /// The one that `review` would open.
    pub fn next(&self) -> Option<&WriteProposal> {
        self.waiting.front()
    }

    /// Whether something has arrived since the last time.
    pub fn take_call_for_attention(&mut self) -> bool {
        std::mem::take(&mut self.calls_for_attention)
    }

    pub fn forget_expired(&mut self) {
        let before = self.waiting.len();
        self.waiting.retain(|proposal| !proposal.is_expired());
        self.make_stale(WriteProposal::is_expired, EXPIRED);
        if self.waiting.len() != before {
            self.look_for_repeats();
        }
    }

    fn look_for_repeats(&mut self) {
        if let Some(dialog) = &mut self.dialog {
            if let Stage::Asking(proposal) = &dialog.stage {
                dialog.repeats = Repeats::of(proposal, self.waiting.iter(), &self.approvals);
            }
        }
    }

    fn make_stale(&mut self, is_it: impl FnOnce(&WriteProposal) -> bool, why: &str) {
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        if matches!(&dialog.stage, Stage::Asking(proposal) if is_it(proposal)) {
            dialog.go_to(|stage| match stage {
                Stage::Asking(proposal) => Stage::Stale(proposal, why.to_string()),
                other => other,
            });
        }
    }

    /// Opens the oldest one, because the user has asked for it.
    pub fn review(&mut self) {
        self.forget_expired();
        if self.dialog.is_some() {
            return;
        }
        if let Some(proposal) = self.waiting.pop_front() {
            self.opened += 1;
            self.dialog = Some(WriteDialog {
                stage: Stage::Asking(proposal),
                number: self.opened,
                step: 0,
                reading: Reading::default(),
                page: None,
                rows: CodeRows::default(),
                goes_to_unseen: false,
                repeats: Repeats::default(),
                shown: None,
            });
            self.look_for_repeats();
        }
    }

    /// Closes the dialog without deciding: the proposal goes on waiting, and expiring. While it
    /// runs there is nothing to put off.
    pub fn close(&mut self) {
        match self.dialog.take() {
            Some(WriteDialog {
                stage: Stage::Asking(proposal),
                ..
            }) => self.waiting.push_front(proposal),
            Some(
                dialog @ WriteDialog {
                    stage: Stage::Running { .. },
                    ..
                },
            ) => self.dialog = Some(dialog),
            _ => {}
        }
    }

    /// The click of the user. Only what is on screen, seen line by line and still waiting.
    pub fn approve(&mut self) {
        self.forget_expired();
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        if !dialog.reading.is_complete() {
            return;
        }
        let mut approved = None;
        if matches!(dialog.stage, Stage::Asking(_)) {
            dialog.go_to(|stage| match stage {
                Stage::Asking(proposal) => {
                    let running = Stage::Running {
                        id: proposal.id,
                        change: ChangeSummary::of(&proposal),
                        stopping: false,
                    };
                    self.approvals.add(&proposal);
                    approved = Some(proposal);
                    running
                }
                other => other,
            });
        }
        let approved = approved.map(|p| WriteDecision::Approve(Box::new(p)));
        self.decisions.extend(approved);
    }

    pub fn reject(&mut self, withdraw_permission: bool) {
        let Some(Stage::Asking(proposal)) = self.dialog.as_ref().map(|d| &d.stage) else {
            return;
        };
        self.decisions.push(WriteDecision::Reject {
            id: proposal.id,
            withdraw_permission,
        });
        // The answer is for the change, however many times it was proposed.
        self.waiting.retain(|other| other.change != proposal.change);
        self.dialog = None;
    }

    pub fn stop(&mut self) {
        if let Some(Stage::Running { id, stopping, .. }) =
            self.dialog.as_mut().map(|d| &mut d.stage)
        {
            if !std::mem::replace(stopping, true) {
                self.decisions.push(WriteDecision::Stop(*id));
            }
        }
    }
}

/// Invented proposals.
#[cfg(test)]
pub mod samples {
    use dbcraft_core::{ConnectionConfig, SshAuthMethod, SshConfig};

    use super::*;

    pub struct Sample {
        pub sql: &'static str,
        pub max_rows: Option<u64>,
        pub client: Option<&'static str>,
        pub reason: Option<&'static str>,
        pub lifetime: Duration,
        /// Another one each time if it is not said.
        pub connection: Option<Uuid>,
        pub name: &'static str,
        pub engine: EngineKind,
        pub foresight: Foresight,
    }

    impl Default for Sample {
        fn default() -> Self {
            Self {
                sql: "UPDATE pedido SET estado = 'nulo' WHERE id = 7",
                max_rows: Some(20),
                client: Some("claude-code 2.1"),
                reason: Some("Corregir los pedidos duplicados"),
                lifetime: PROPOSAL_LIFETIME,
                connection: None,
                name: "ventas",
                engine: EngineKind::Postgres,
                foresight: Foresight::default(),
            }
        }
    }

    pub fn target() -> WriteTarget {
        let mut config =
            ConnectionConfig::postgres("ventas", "db.interna", 5432, "app", "ana", None);
        config.color_tag = Some("staging".to_string());
        config.ssh = Some(SshConfig {
            host: "bastion".to_string(),
            port: 22,
            username: "ana".to_string(),
            auth: SshAuthMethod::Agent,
        });
        WriteTarget::of(&config)
    }

    pub fn try_proposal(sample: Sample) -> Result<WriteProposal, String> {
        let mut target = target();
        if let Some(id) = sample.connection {
            target.connection_id = id;
        }
        target.name = sample.name.to_string();
        target.engine = sample.engine;
        let content = ProposalContent {
            connection_id: target.connection_id,
            sql: sample.sql.to_string(),
            max_rows: sample.max_rows,
            client: sample.client.map(String::from),
            reason: sample.reason.map(String::from),
        };
        let expires_at = Utc::now() + sample.lifetime;
        let mut proposal = WriteProposal::new(Uuid::new_v4(), content, target, expires_at)?;
        proposal.set_foresight(sample.foresight);
        Ok(proposal)
    }

    pub fn proposal(sample: Sample) -> WriteProposal {
        try_proposal(sample).unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::samples::{proposal, try_proposal, Sample};
    use super::*;

    fn with(proposals: usize) -> (AgentWrites, Vec<Uuid>) {
        let mut writes = AgentWrites::default();
        let ids = (0..proposals).map(|_| {
            let proposal = proposal(Sample::default());
            let id = proposal.id;
            writes.receive(proposal);
            id
        });
        let ids = ids.collect();
        (writes, ids)
    }

    /// The connection was changed between the two, and maybe only its name.
    #[test]
    fn a_copy_that_goes_to_another_place_has_its_own_answer() {
        let elsewhere = |change: fn(&mut WriteTarget)| {
            let mut target = samples::target();
            target.connection_id = Uuid::nil();
            change(&mut target);
            let content = ProposalContent {
                connection_id: target.connection_id,
                sql: "DELETE FROM a".to_string(),
                max_rows: Some(1),
                client: None,
                reason: None,
            };
            let expires_at = Utc::now() + PROPOSAL_LIFETIME;
            WriteProposal::new(Uuid::new_v4(), content, target, expires_at).unwrap()
        };
        let other = |target: &mut WriteTarget| target.database = "otra".to_string();
        let renamed = |target: &mut WriteTarget| target.name = "otro nombre".to_string();
        let mut writes = AgentWrites::default();
        writes.receive(elsewhere(|_| {}));
        writes.receive(elsewhere(other));
        writes.receive(elsewhere(renamed));
        let left = writes.waiting[1].id;
        writes.review();
        let notes = |writes: &AgentWrites| writes.dialog.as_ref().unwrap().repeats.notes();
        assert!(notes(&writes)[0].contains("dos veces"), "only the renamed");
        writes.reject(false);
        assert_eq!(writes.take_decisions().len(), 1);
        assert_eq!(writes.waiting(), 1);
        writes.review();
        assert!(matches!(stage(&writes), Stage::Asking(p) if p.id == left));

        // Neither does an approval count for the other place.
        read(&mut writes);
        writes.approve();
        let decisions = writes.take_decisions();
        assert!(matches!(&decisions[..], [WriteDecision::Approve(p)] if p.id == left));
        writes.finish(left, WriteEnd::NotRun(String::new()));
        writes.close();
        writes.receive(elsewhere(|_| {}));
        writes.review();
        assert!(notes(&writes).is_empty());
        writes.reject(false);
        writes.receive(elsewhere(other));
        writes.review();
        assert!(notes(&writes)[0].contains("Ya aprobaste"));
    }

    fn read(writes: &mut AgentWrites) {
        let reading = &mut writes.dialog.as_mut().unwrap().reading;
        reading.start(0..1);
        for now in 0..5 {
            reading.look(0..1, f64::from(now));
        }
    }

    fn stage(writes: &AgentWrites) -> &Stage {
        &writes.dialog.as_ref().unwrap().stage
    }

    #[test]
    fn an_approval_hands_the_proposal_over_once() {
        let (mut writes, ids) = with(1);
        writes.approve();
        writes.review();
        writes.approve();
        assert!(writes.take_decisions().is_empty(), "nobody has read it");
        read(&mut writes);
        writes.approve();
        writes.approve();
        writes.reject(false);
        writes.close();
        let decisions = writes.take_decisions();
        assert_eq!(decisions.len(), 1);
        assert!(matches!(&decisions[0], WriteDecision::Approve(p)
            if p.id == ids[0] && **p.sql() == *Sample::default().sql));
        assert!(matches!(stage(&writes), Stage::Running { .. }));
        assert_eq!(writes.waiting(), 0);
    }

    #[test]
    fn putting_it_off_keeps_its_place_and_forgets_that_it_was_read() {
        let (mut writes, ids) = with(2);
        writes.review();
        read(&mut writes);
        writes.close();
        assert_eq!(writes.waiting(), 2);
        assert!(writes.take_decisions().is_empty());
        writes.review();
        assert!(matches!(stage(&writes), Stage::Asking(p) if p.id == ids[0]));
        assert!(!writes.dialog.as_ref().unwrap().reading.is_complete());
        writes.reject(true);
        let decisions = writes.take_decisions();
        assert!(
            matches!(decisions[..], [WriteDecision::Reject { id, withdraw_permission: true }]
            if id == ids[0])
        );
        assert!(writes.dialog.is_none(), "the next one waits to be opened");
        assert_eq!(writes.waiting(), 1);
    }

    #[test]
    fn what_changes_while_it_is_open_cannot_be_approved() {
        let (mut writes, ids) = with(2);
        writes.review();
        read(&mut writes);
        writes.withdraw(ids[1], "otra");
        assert!(matches!(stage(&writes), Stage::Asking(_)));
        assert_eq!(writes.waiting(), 0);
        writes.withdraw(ids[0], "La conexión cambió.");
        writes.approve();
        writes.reject(false);
        assert!(writes.take_decisions().is_empty());
        assert!(matches!(stage(&writes), Stage::Stale(_, why) if why == "La conexión cambió."));
        writes.close();
        assert!(writes.dialog.is_none() && writes.waiting() == 0);
    }

    #[test]
    fn an_expired_proposal_is_never_approved() {
        let expired = || {
            proposal(Sample {
                lifetime: Duration::ZERO,
                ..Sample::default()
            })
        };
        let mut writes = AgentWrites::default();
        writes.receive(expired());
        writes.review();
        assert!(writes.dialog.is_none() && writes.waiting() == 0);

        // Between the last frame and the click.
        writes.receive(proposal(Sample::default()));
        writes.review();
        read(&mut writes);
        writes.dialog.as_mut().unwrap().stage = Stage::Asking(expired());
        writes.approve();
        assert!(writes.take_decisions().is_empty());
        assert!(matches!(stage(&writes), Stage::Stale(..)));
        // The other clock alone is enough, and nobody can ask for a longer life.
        let mut late = proposal(Sample::default());
        late.deadline = Instant::now();
        assert!(late.is_expired());
        let mut late = proposal(Sample {
            lifetime: PROPOSAL_LIFETIME * 5,
            ..Sample::default()
        });
        assert!(late.time_left() <= PROPOSAL_LIFETIME);
        late.expires_at = Utc::now();
        assert!(late.is_expired());
    }

    #[test]
    fn it_is_stopped_once_and_the_end_stays_until_it_is_closed() {
        let (mut writes, ids) = with(1);
        writes.review();
        read(&mut writes);
        writes.approve();
        writes.take_decisions();
        writes.stop();
        writes.stop();
        let decisions = writes.take_decisions();
        assert!(matches!(decisions[..], [WriteDecision::Stop(id)] if id == ids[0]));
        writes.finish(Uuid::new_v4(), WriteEnd::NotRun("otra".to_string()));
        assert!(matches!(stage(&writes), Stage::Running { .. }));
        let end = WriteEnd::Ran(Err(WriteError::Unknown("se cortó".to_string())));
        writes.finish(ids[0], end);
        writes.receive(proposal(Sample::default()));
        writes.review();
        assert!(
            matches!(stage(&writes), Stage::Ended(change, WriteEnd::Ran(Err(_)))
            if change.statements == ["UPDATE"] && change.connection == "ventas")
        );
        writes.close();
        assert!(writes.dialog.is_none() && writes.waiting() == 1);
    }

    #[test]
    fn what_cannot_be_judged_is_not_shown() {
        for (sql, max_rows) in [
            ("SELECT 1", Some(1)),
            ("DO $$ BEGIN END $$", None),
            ("DELETE FROM a WHERE b = 1", None),
            ("DELETE FROM a\0", Some(1)),
        ] {
            let sample = Sample {
                sql,
                max_rows,
                ..Sample::default()
            };
            assert!(try_proposal(sample).is_err(), "{sql:?}");
        }
    }
}
