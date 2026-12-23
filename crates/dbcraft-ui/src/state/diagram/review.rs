use std::collections::HashSet;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use dbcraft_core::domain::schema::{MigrationOptions, MigrationPlan, ObjectId, SchemaModel};
use dbcraft_schema::Migration;

use super::arrange::{Wake, WakeOnDrop};

/// The plan of a design, exactly as it would be applied.
pub struct Review {
    pub migration: Option<Migration>,
    /// Losses that the user has accepted, one by one.
    pub accepted: HashSet<ObjectId>,
    /// Why there is no plan.
    pub error: Option<String>,
    pending: Option<Receiver<Migration>>,
}

impl Review {
    /// Makes the plan on another thread: a big database takes a while.
    pub fn start(base: SchemaModel, design: SchemaModel, wake: Wake) -> Self {
        let (sender, receiver) = mpsc::channel();
        let started = std::thread::Builder::new()
            .name("dbcraft-plan".into())
            .spawn(move || {
                let _wake = WakeOnDrop(wake);
                let sender = sender;
                let plan = Migration::new(base, design, MigrationOptions::default());
                let _ = sender.send(plan);
            });
        Self {
            migration: None,
            accepted: HashSet::new(),
            error: started
                .err()
                .map(|e| format!("No se pudo preparar el plan: {e}")),
            pending: Some(receiver),
        }
    }

    pub fn poll(&mut self) {
        let Some(receiver) = &self.pending else {
            return;
        };
        match receiver.try_recv() {
            Ok(migration) => self.migration = Some(migration),
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                let text = "No se pudo preparar el plan de este diseño.";
                self.error.get_or_insert_with(|| text.to_string());
            }
        }
        self.pending = None;
    }

    pub fn plan(&self) -> Option<&MigrationPlan> {
        self.migration.as_ref().map(|m| &m.plan)
    }

    /// How many losses are left to accept.
    pub fn unaccepted(&self) -> usize {
        let losses = self.plan().map_or(&[][..], |plan| &plan.destructive);
        let missing = losses.iter().filter(|l| !self.accepted.contains(&l.object));
        missing.count()
    }
}
