//! Changes to the database prepared on its diagram.

use dbcraft_core::domain::schema::{
    MigrationOptions, MigrationPlan, MigrationRequest, SchemaModel,
};
use dbcraft_core::services::MigrationPolicy;
use dbcraft_core::{EngineKind, TxState};

use crate::app::DbCraftApp;
use crate::state::Level;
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
        }
    }

    /// Where the plan in view would go, and why it cannot from here. The same policy decides
    /// again in the driver.
    pub(crate) fn migration_target(&self) -> Target {
        let diagram = self.diagram.as_ref();
        let name = diagram.map(|d| d.name.clone()).unwrap_or_default();
        let active = self.active_connection.as_ref();
        let Some(active) = active.filter(|_| self.can_refresh_diagram()) else {
            let refusal = "Conéctate de nuevo a esta base de datos para aplicar los cambios.";
            return Target {
                name,
                refusal: Some(refusal.to_string()),
            };
        };
        let request = empty_request(active.info.engine);
        let policy = MigrationPolicy::new(&active.config);
        let refusal = policy.authorize(&request, TxState::Idle).err();
        Target {
            name: database_label(active).to_string(),
            refusal: refusal.map(|e| format!("{e}.")),
        }
    }

    pub(crate) fn apply_design(&mut self) {
        let text = "Aplicar todavía no está conectado en esta versión.";
        self.messages.notify(Level::Warning, text.to_string());
    }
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
