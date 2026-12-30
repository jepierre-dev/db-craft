//! The same change proposed more than once. An agent that got no answer, or that insists, can make
//! the user approve twice what was only meant to happen once.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use dbcraft_core::{Destination, WriteError, WriteFingerprint, WriteTarget};
use uuid::Uuid;

use crate::state::write_review::{WriteEnd, WriteProposal};

/// How long an approval is remembered to say it.
const REMEMBERED: Duration = Duration::from_secs(60 * 60);
const MAX_REMEMBERED: usize = 50;

/// What makes two proposals the same change: the SQL, and where it goes. The name of the connection
/// does not count, nor does the maximum of rows. Without `Debug`: the SQL must not reach a log.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Change {
    destination: Destination,
    fingerprint: WriteFingerprint,
}

impl Change {
    pub fn new(target: &WriteTarget, fingerprint: WriteFingerprint) -> Self {
        Self {
            destination: target.destination(),
            fingerprint,
        }
    }
}

/// How an approved change ended, as far as repeating it matters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ended {
    NotYet,
    Saved,
    Nothing,
    Unknown,
}

struct Approval {
    id: Uuid,
    change: Change,
    at: Instant,
    ended: Ended,
}

/// What this window approved a short while ago. Only in memory.
#[derive(Default)]
pub struct Approvals(VecDeque<Approval>);

impl Approvals {
    pub fn add(&mut self, proposal: &WriteProposal) {
        if self.0.len() == MAX_REMEMBERED {
            self.0.pop_front();
        }
        self.0.push_back(Approval {
            id: proposal.id(),
            change: proposal.change().clone(),
            at: Instant::now(),
            ended: Ended::NotYet,
        });
    }

    pub fn finish(&mut self, id: Uuid, end: &WriteEnd) {
        if let Some(approval) = self.0.iter_mut().find(|approval| approval.id == id) {
            approval.ended = match end {
                WriteEnd::Ran(Ok(_)) => Ended::Saved,
                WriteEnd::Ran(Err(WriteError::Unknown(_))) => Ended::Unknown,
                WriteEnd::Ran(Err(_)) | WriteEnd::NotRun(_) => Ended::Nothing,
            };
        }
    }

    fn last(&self, proposal: &WriteProposal) -> Option<Approved> {
        let same = |approval: &&Approval| {
            approval.at.elapsed() < REMEMBERED && approval.change == *proposal.change()
        };
        // One that was saved matters more than a later one that changed nothing.
        let all = || self.0.iter().rev().filter(same);
        let last = all().find(|a| a.ended != Ended::Nothing).or(all().next())?;
        Some(Approved {
            at: last.at,
            ended: last.ended,
        })
    }
}

struct Approved {
    at: Instant,
    ended: Ended,
}

/// Looked for when something arrives or leaves, and not in each frame: comparing is reading the
/// whole SQL.
#[derive(Default)]
pub struct Repeats {
    waiting: usize,
    approved: Option<Approved>,
}

impl Repeats {
    pub fn of<'a>(
        proposal: &WriteProposal,
        waiting: impl Iterator<Item = &'a WriteProposal>,
        approvals: &Approvals,
    ) -> Self {
        Self {
            waiting: waiting.filter(|p| p.change() == proposal.change()).count(),
            approved: approvals.last(proposal),
        }
    }

    /// What to say in the dialog.
    pub fn notes(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(Approved { at, ended }) = &self.approved {
            let when = match at.elapsed().as_secs() / 60 {
                0 => "hace menos de 1 min".to_string(),
                minutes => format!("hace {minutes} min"),
            };
            let end = match ended {
                Ended::NotYet => "todavía no ha terminado",
                Ended::Saved => "se guardó. Si lo apruebas, se hará otra vez",
                Ended::Nothing => "no cambió nada",
                Ended::Unknown => "no se sabe si se guardó. Compruébalo antes de aprobarlo",
            };
            out.push(format!("Ya aprobaste este mismo cambio {when}, y {end}."));
        }
        match self.waiting {
            0 => {}
            1 => out.push(
                "Este mismo cambio está propuesto dos veces. Aprobar esta no responde a la otra; \
                 rechazarla rechaza las dos."
                    .to_string(),
            ),
            n => out.push(format!(
                "Este mismo cambio está propuesto {} veces. Aprobar esta no responde a las demás; \
                 rechazarla las rechaza todas.",
                n + 1
            )),
        }
        out
    }
}
