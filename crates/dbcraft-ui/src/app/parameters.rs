use dbcraft_core::{parameter_names, substitute_parameters};
use uuid::Uuid;

use crate::app::DbCraftApp;
use crate::state::{Level, ParameterPrompt};

impl DbCraftApp {
    /// Runs the statements, asking first for the value of their `:name` parameters.
    pub(super) fn run_with_parameters(&mut self, tab_id: Uuid, statements: Vec<String>) {
        let names = parameter_names(statements.iter().map(String::as_str));
        let epoch = self.active_connection.as_ref().map(|c| c.epoch);
        let running = self.tabs.iter().any(|t| t.id == tab_id && t.is_running());
        match epoch {
            Some(epoch) if !names.is_empty() && !running => {
                let remembered = &self.parameter_memory;
                self.parameter_prompt = Some(ParameterPrompt::new(
                    tab_id, epoch, statements, names, remembered,
                ));
            }
            _ => self.request_run(tab_id, statements),
        }
    }

    /// Runs what the dialog was asking about. The risk is assessed over the final SQL.
    pub(crate) fn accept_parameters(&mut self) {
        let Some(values) = self.parameter_prompt.as_ref().and_then(|p| p.values()) else {
            return;
        };
        let Some(prompt) = self.parameter_prompt.take() else {
            return;
        };
        self.parameter_memory.extend(prompt.fields);
        if self.active_connection.as_ref().map(|c| c.epoch) != Some(prompt.epoch) {
            self.messages.notify(
                Level::Warning,
                "No se ejecutó: la conexión cambió mientras escribías los parámetros.",
            );
            return;
        }
        let engine = self.active_engine();
        let statements = prompt
            .statements
            .iter()
            .map(|sql| substitute_parameters(sql, &values, engine))
            .collect();
        self.request_run(prompt.tab_id, statements);
    }
}
