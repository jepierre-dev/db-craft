//! Leaving a diagram with changes that are not in the database.

use std::path::PathBuf;

use crate::app::DbCraftApp;
use crate::runtime::{DesignCommand, UiCommand};
use crate::state::{Confirmation, ConfirmedAction, DiagramView, ScriptCopy};

impl DbCraftApp {
    /// Opens a diagram, or the example, asking first if the one open would lose something.
    pub(crate) fn request_diagram(&mut self, ctx: &egui::Context, view: Option<DiagramView>) {
        if let Some(view) = view.as_ref().filter(|view| self.has_open_diagram(view)) {
            // Nothing is lost by going back to it.
            self.show_diagram(ctx, view.clone());
            return;
        }
        let action = ConfirmedAction::ReplaceDiagram(view);
        self.leave_design("¿Abrir otro diagrama?", "Abrir otro", action, ctx);
    }

    pub(crate) fn request_close_diagram(&mut self, ctx: &egui::Context) {
        let action = ConfirmedAction::CloseDiagram;
        self.leave_design("¿Cerrar el diagrama?", "Cerrar", action, ctx);
    }

    pub(crate) fn request_stop_design(&mut self, ctx: &egui::Context) {
        let action = ConfirmedAction::DiscardDesign;
        self.leave_design("¿Descartar los cambios?", "Descartar", action, ctx);
    }

    fn leave_design(
        &mut self,
        title: &str,
        accept_label: &'static str,
        action: ConfirmedAction,
        ctx: &egui::Context,
    ) {
        if let Some(diagram) = &mut self.diagram {
            diagram.finish_draft();
        }
        match self.design_lost_on_exit() {
            None => self.run_confirmed(action, ctx),
            Some(reason) => {
                self.confirmation = Some(Confirmation {
                    title: title.to_string(),
                    reasons: vec![reason],
                    sql: None,
                    accept_label,
                    action,
                });
            }
        }
    }

    /// Whether the question on the screen is about losing the changes of the diagram, so that
    /// saving them as a script is worth offering.
    pub(crate) fn offers_script(&self, action: &ConfirmedAction) -> bool {
        let Some(diagram) = &self.diagram else {
            return false;
        };
        if diagram.is_applying() || !diagram.has_unapplied_changes() {
            return false;
        }
        match action {
            ConfirmedAction::CloseApp
            | ConfirmedAction::ReplaceDiagram(_)
            | ConfirmedAction::CloseDiagram
            | ConfirmedAction::DiscardDesign => true,
            ConfirmedAction::Connect(_) | ConfirmedAction::Disconnect => self.can_refresh_diagram(),
            ConfirmedAction::DeleteConnection(id) => {
                diagram.connection.as_ref().is_some_and(|c| c.id == *id)
            }
            _ => false,
        }
    }

    pub(crate) fn save_design_script(&mut self, path: PathBuf) {
        let Some(diagram) = &mut self.diagram else {
            return;
        };
        let Some(editing) = &diagram.editing else {
            return;
        };
        let options = diagram.options_of_plan().clone();
        diagram.script = ScriptCopy::Saving;
        let design = &editing.design;
        self.worker
            .send(UiCommand::Design(DesignCommand::SaveScript {
                path,
                base: Box::new(design.base().clone()),
                design: Box::new(design.current().clone()),
                options,
            }));
    }

    pub(crate) fn forget_script(&mut self) {
        if let Some(diagram) = &mut self.diagram {
            diagram.script = ScriptCopy::NotAsked;
        }
    }

    /// Reads the database again with the changes over it.
    pub(crate) fn refresh_keeping_changes(&mut self) {
        if let Some(diagram) = &mut self.diagram {
            diagram.refresh_prompt = None;
            diagram.keeps_changes = true;
            // Its plan is of no use any more, and while it is in view nothing new is shown.
            let review = diagram.editing.as_ref().and_then(|e| e.review.as_ref());
            if review.is_some_and(|r| r.failure.as_ref().is_some_and(|f| f.is_stale)) {
                self.close_review();
            }
        }
        self.refresh_diagram();
    }

    pub(crate) fn refresh_without_changes(&mut self) {
        if let Some(diagram) = &mut self.diagram {
            diagram.refresh_prompt = None;
            diagram.stop_editing();
        }
        self.refresh_diagram();
    }
}

#[cfg(test)]
#[path = "design_tests.rs"]
mod tests;
