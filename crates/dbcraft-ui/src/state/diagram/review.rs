use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use dbcraft_core::domain::schema::{
    DestructiveChange, MigrationOptions, MigrationPlan, ObjectId, SchemaModel,
};
use dbcraft_design::{loss_counts, LossCount};
use dbcraft_schema::Migration;

use super::applying::Failure;
use super::arrange::{Wake, WakeOnDrop};

/// The plan of a design, exactly as it would be applied.
pub struct Review {
    pub migration: Option<Migration>,
    /// Losses that the user has accepted, one by one.
    pub accepted: HashSet<ObjectId>,
    /// Why there is no plan.
    pub error: Option<String>,
    /// What went wrong when it was applied.
    pub failure: Option<Failure>,
    /// How many rows or values each loss is, as they are known. `None` is that there is no way.
    pub counts: HashMap<ObjectId, Option<i64>>,
    /// The count being waited for.
    pub counting: Option<u64>,
    pending: Option<Receiver<Migration>>,
}

impl Review {
    /// What has to be asked about the losses, the first time that it can be asked.
    pub fn questions(&self) -> Vec<(ObjectId, Option<String>)> {
        let Some(migration) = &self.migration else {
            return Vec::new();
        };
        if self.counting.is_some() || !self.counts.is_empty() {
            return Vec::new();
        }
        let questions = self.loss_counts(migration).into_iter();
        questions.map(|c| (c.object, c.sql)).collect()
    }

    fn loss_counts(&self, migration: &Migration) -> Vec<LossCount> {
        let losses = &migration.plan.destructive;
        loss_counts(&migration.base, &migration.design, losses)
    }

    /// What is known about the size of a loss, ready to be shown.
    pub fn count_text(&self, loss: &DestructiveChange) -> String {
        match (self.counts.get(&loss.object), &self.migration) {
            (Some(Some(count)), Some(migration)) => {
                let loss = std::slice::from_ref(loss);
                let units = loss_counts(&migration.base, &migration.design, loss);
                units[0].unit.describe(*count)
            }
            (Some(_), _) => "no se pudo contar".to_string(),
            (None, _) if self.counting.is_some() => "contando...".to_string(),
            _ => "sin contar".to_string(),
        }
    }

    pub fn counted(&mut self, work_id: u64, object: ObjectId, count: Option<i64>) {
        if self.counting != Some(work_id) {
            return;
        }
        self.counts.insert(object, count);
        let losses = self.plan().map_or(&[][..], |plan| &plan.destructive);
        if losses.iter().all(|l| self.counts.contains_key(&l.object)) {
            self.counting = None;
        }
    }

    /// Makes the plan on another thread: a big database takes a while.
    pub fn start(
        base: SchemaModel,
        design: SchemaModel,
        options: MigrationOptions,
        wake: Wake,
    ) -> Self {
        let (sender, receiver) = mpsc::channel();
        let started = std::thread::Builder::new()
            .name("dbcraft-plan".into())
            .spawn(move || {
                let _wake = WakeOnDrop(wake);
                let sender = sender;
                let plan = Migration::new(base, design, options);
                let _ = sender.send(plan);
            });
        Self {
            migration: None,
            accepted: HashSet::new(),
            error: started
                .err()
                .map(|e| format!("No se pudo preparar el plan: {e}")),
            failure: None,
            counts: HashMap::new(),
            counting: None,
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

    /// The migration, if there is nothing left to decide about it.
    pub fn ready_to_apply(&self) -> Option<&Migration> {
        let is_stale = self.failure.as_ref().is_some_and(|f| f.is_stale);
        self.migration.as_ref().filter(|m| {
            let plan = &m.plan;
            let is_possible = plan.unsupported.is_empty() && !plan.is_empty();
            is_possible && !is_stale && self.unaccepted() == 0
        })
    }

    /// How many losses are left to accept.
    pub fn unaccepted(&self) -> usize {
        let losses = self.plan().map_or(&[][..], |plan| &plan.destructive);
        let missing = losses.iter().filter(|l| !self.accepted.contains(&l.object));
        missing.count()
    }
}
