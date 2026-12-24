//! Changes to the database prepared on its diagram.

use std::time::Instant;

use dbcraft_core::domain::schema::{
    MigrationError, MigrationOptions, MigrationPlan, MigrationRequest, SchemaModel,
};
use dbcraft_core::services::MigrationPolicy;
use dbcraft_core::{EngineKind, TxState};
use dbcraft_schema::MigrationResult;

use crate::app::DbCraftApp;
use crate::runtime::{DesignCommand, DesignEvent, UiCommand};
use crate::state::{Applying, Failure, Hold, Level, QueryTab, ScriptCopy};
use crate::views::database_label;
use crate::views::diagram::Target;

impl DbCraftApp {
    pub(crate) fn start_design(&mut self) {
        if let Some(diagram) = &mut self.diagram {
            diagram.start_editing();
        }
    }

    pub(crate) fn stop_design(&mut self) {
        if let Some(diagram) = &mut self.diagram {
            diagram.stop_editing();
        }
    }

    pub(crate) fn close_review(&mut self) {
        let editing = self.diagram.as_mut().and_then(|d| d.editing.as_mut());
        if let Some(editing) = editing {
            editing.review = None;
            editing.outcome = None;
        }
    }

    /// Where the plan in view would go, and why it cannot from here. The same policy decides
    /// again in the driver.
    pub(crate) fn migration_target(&self) -> Target {
        let diagram = self.diagram.as_ref();
        let name = diagram.map(|d| d.name.clone()).unwrap_or_default();
        let active = self.active_connection.as_ref();
        let Some(active) = active.filter(|_| self.can_refresh_diagram()) else {
            let refusal = match self.diagram_has_another_destination() {
                true => {
                    "Estos cambios se prepararon sobre otra base: esta conexión lleva ahora a un \
                     destino distinto. Guarda el script, o vuelve a poner el destino anterior y \
                     conéctate."
                }
                false => "Conéctate de nuevo a esta base de datos para aplicar los cambios.",
            };
            return Target {
                name,
                refusal: Some(refusal.to_string()),
            };
        };
        let request = empty_request(active.info.engine);
        let refusal = active.guard.authorize(&request, TxState::Idle).err();
        // The session keeps the restriction until somebody connects again.
        let mut saved = self.saved_connections.iter();
        let saved = saved.find(|c| c.id == active.config.id);
        let is_lifted = saved.is_some_and(|config| {
            let policy = MigrationPolicy::new(config);
            policy.authorize(&request, TxState::Idle).is_ok()
        });
        Target {
            name: database_label(active).to_string(),
            refusal: refusal.map(|e| match is_lifted {
                true => "Esta conexión estaba protegida cuando se abrió. Vuelve a conectarte \
                         para aplicar los cambios."
                    .to_string(),
                false => format!("{e}."),
            }),
        }
    }

    /// Asks how much each loss of the plan is, once. A count for a plan that is no longer in
    /// view is stopped.
    pub(crate) fn follow_review(&mut self) {
        let is_connected = self.can_refresh_diagram();
        let (Some(diagram), Some(active)) = (&mut self.diagram, &self.active_connection) else {
            return;
        };
        // The changes are applied in a new session, which starts with this path.
        let watch = self.schema_watch.as_ref().filter(|_| is_connected);
        if let Some(watch) = watch.filter(|w| w.connection == active.config.id) {
            let known = &mut diagram.plan_options.search_path;
            if known != watch.default_path() {
                *known = watch.default_path().to_vec();
            }
        }
        let editing = diagram.editing.as_mut();
        let review = editing.and_then(|e| e.review.as_mut());
        let counting = review.as_ref().and_then(|r| r.counting);
        if let Some(old) = diagram.counting.filter(|old| counting != Some(*old)) {
            let stop = DesignCommand::Interrupt { work_id: old };
            self.worker.send(UiCommand::Design(stop));
        }
        diagram.counting = counting;
        let Some(review) = review.filter(|_| is_connected) else {
            return;
        };
        let questions = review.questions();
        if questions.is_empty() {
            return;
        }
        let work_id = self.next_run_id;
        self.next_run_id += 1;
        review.counting = Some(work_id);
        diagram.counting = Some(work_id);
        self.worker.send(UiCommand::Design(DesignCommand::Count {
            epoch: active.epoch,
            work_id,
            questions,
        }));
    }

    pub(crate) fn apply_design(&mut self) {
        if self.migration_target().refusal.is_some() {
            return;
        }
        let (Some(diagram), Some(active)) = (&mut self.diagram, &self.active_connection) else {
            return;
        };
        let Some(editing) = &mut diagram.editing else {
            return;
        };
        let can_apply = editing.applying.is_none() && editing.errors() == 0;
        let Some(review) = editing.review.as_mut().filter(|_| can_apply) else {
            return;
        };
        let Some(migration) = review.ready_to_apply().cloned() else {
            return;
        };
        let work_id = self.next_run_id;
        self.next_run_id += 1;
        review.failure = None;
        // It would only be in the way.
        review.counting = None;
        let confirmed = review.accepted.iter().cloned().collect();
        editing.applying = Some(Applying {
            work_id,
            started: Instant::now(),
            interrupted: false,
        });
        self.worker.send(UiCommand::Design(DesignCommand::Apply {
            epoch: active.epoch,
            work_id,
            migration: Box::new(migration),
            confirmed,
        }));
    }

    pub(crate) fn interrupt_design(&mut self) {
        let editing = self.diagram.as_mut().and_then(|d| d.editing.as_mut());
        if let Some(applying) = editing.and_then(|e| e.applying.as_mut()) {
            applying.interrupted = true;
            let work_id = applying.work_id;
            self.worker
                .send(UiCommand::Design(DesignCommand::Interrupt { work_id }));
        }
    }

    pub(super) fn finish_design_work(&mut self, event: DesignEvent) {
        match event {
            DesignEvent::Counted {
                work_id,
                object,
                count,
            } => {
                let editing = self.diagram.as_mut().and_then(|d| d.editing.as_mut());
                if let Some(review) = editing.and_then(|e| e.review.as_mut()) {
                    review.counted(work_id, object, count);
                }
            }
            DesignEvent::Applied { work_id, result } => self.finish_applying(work_id, *result),
            DesignEvent::ScriptSaved(result) => {
                let copy = match result {
                    Ok(path) => {
                        let text = format!("Script guardado en {}", path.display());
                        self.messages.notify(Level::Success, text);
                        ScriptCopy::Saved
                    }
                    Err(err) => {
                        let text = format!("No se pudo guardar el script: {err}");
                        self.messages.notify(Level::Error, text.clone());
                        ScriptCopy::Failed(text)
                    }
                };
                // Unless the user has given up what it was for.
                let diagram = self.diagram.as_mut();
                if let Some(d) = diagram.filter(|d| d.script == ScriptCopy::Saving) {
                    d.script = copy;
                }
            }
        }
    }

    fn finish_applying(&mut self, work_id: u64, result: Result<MigrationResult, MigrationError>) {
        let consoles = self.consoles_in_the_way();
        let editing = self.diagram.as_mut().and_then(|d| d.editing.as_mut());
        let expected =
            editing.filter(|e| e.applying.as_ref().is_some_and(|a| a.work_id == work_id));
        let steps = expected.map(|editing| {
            editing.applying = None;
            let plan = editing.review.as_ref().and_then(|r| r.plan());
            plan.map_or(0, |plan| plan.steps.len())
        });
        match result {
            Ok(done) => {
                let text = match &done.report.backups[..] {
                    [] => "Los cambios del diagrama están aplicados.".to_string(),
                    paths => format!(
                        "Los cambios del diagrama están aplicados. Copia anterior: {}",
                        paths.join(", ")
                    ),
                };
                self.tell(steps.is_some(), Level::Success, text);
                let was_read = done.schema.is_some();
                if let (Some(steps), Some(diagram)) = (steps, &mut self.diagram) {
                    let places = diagram.applied(done, steps);
                    self.keep_places(places);
                    if !was_read {
                        self.refresh_diagram();
                    }
                }
                self.refresh_schema();
            }
            Err(error) => {
                let text = match error.is_uncertain() {
                    true => format!("No se sabe si se aplicó el diseño: {error}"),
                    false => format!("No se aplicó el diseño: {error}"),
                };
                self.tell(steps.is_some(), Level::Error, text);
                // It may have been left halfway. If nothing was done, asking costs little.
                self.refresh_completion_schema();
                let editing = self.diagram.as_mut().and_then(|d| d.editing.as_mut());
                let review = editing.and_then(|e| e.review.as_mut());
                if let (Some(_), Some(review)) = (steps, review) {
                    review.failure = Some(Failure::new(error, &consoles));
                }
            }
        }
    }

    /// A notice would cover the buttons of the page that already says the same.
    fn tell(&mut self, has_page: bool, level: Level, text: String) {
        let is_in_view = has_page && self.diagram.as_ref().is_some_and(|d| d.visible);
        match is_in_view {
            true => self.messages.log(level, text),
            false => self.messages.notify(level, text),
        }
    }

    /// Consoles that may be keeping the database busy, and what each one is doing.
    fn consoles_in_the_way(&self) -> Vec<(String, Hold)> {
        let hold = |tab: &QueryTab| {
            if tab.tx_state != TxState::Idle {
                return Some(Hold::Transaction);
            }
            if tab.is_running() {
                return Some(Hold::Query);
            }
            let paging = &tab.view.paging;
            let is_waiting = paging.time_left().is_some_and(|left| !left.is_zero());
            let is_reading = paging.request.is_some() || is_waiting;
            is_reading.then_some(Hold::Read)
        };
        let tabs = self.tabs.iter();
        tabs.filter_map(|t| Some((t.title.clone(), hold(t)?)))
            .collect()
    }

    /// What closing the app would lose of the diagram, for the only question before doing it.
    pub(crate) fn design_lost_on_exit(&self) -> Option<String> {
        let diagram = self.diagram.as_ref()?;
        if diagram.is_applying() {
            return Some(applying_text(&diagram.title()));
        }
        diagram.has_unapplied_changes().then(|| {
            format!(
                "«{}» tiene cambios sin aplicar: se perderán.",
                diagram.title()
            )
        })
    }

    /// The same for losing the connection, which leaves the changes in view.
    pub(super) fn design_without_connection(&self) -> Option<String> {
        let diagram = self.diagram.as_ref()?;
        if !self.can_refresh_diagram() {
            return None;
        }
        if diagram.is_applying() {
            return Some(applying_text(&diagram.title()));
        }
        diagram.has_unapplied_changes().then(|| {
            format!(
                "«{}» tiene cambios sin aplicar: solo podrás aplicarlos si vuelves a conectar \
                 antes de cerrarlo.",
                diagram.title()
            )
        })
    }
}

fn applying_text(title: &str) -> String {
    format!("«{title}» está aplicando cambios a la base: se interrumpirán.")
}

/// Enough to ask what a connection admits, whatever the plan is.
fn empty_request(engine: EngineKind) -> MigrationRequest {
    MigrationRequest {
        plan: MigrationPlan {
            engine,
            options: MigrationOptions::default(),
            opening: Vec::new(),
            checks: Vec::new(),
            steps: Vec::new(),
            destructive: Vec::new(),
            unsupported: Vec::new(),
            databases: Vec::new(),
        },
        expected: SchemaModel::empty(engine),
        confirmed: Vec::new(),
    }
}
