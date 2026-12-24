use dbcraft_core::{parameter_names, substitute_parameters, TableQuery};
use uuid::Uuid;

use crate::app::DbCraftApp;
use crate::state::{Level, ParameterPrompt, ParameterUse, QueryTab};

impl DbCraftApp {
    /// Runs the statements, asking first for the value of their `:name` parameters.
    pub(super) fn run_with_parameters(&mut self, tab_id: Uuid, statements: Vec<String>) {
        let names = parameter_names(statements.iter().map(String::as_str), self.active_engine());
        let epoch = self.active_connection.as_ref().map(|c| c.epoch);
        let running = self.tabs.iter().any(|t| t.id == tab_id && t.is_running());
        match epoch {
            Some(epoch) if !names.is_empty() && !running => {
                let tab = self.tabs.iter().find(|t| t.id == tab_id);
                let query = tab.and_then(|tab| listed_query(tab, &statements));
                let remembered = &self.parameter_memory;
                let mut prompt = ParameterPrompt::new(tab_id, epoch, statements, names, remembered);
                if let Some(query) = query {
                    prompt.purpose = ParameterUse::ListTable(query);
                }
                self.parameter_prompt = Some(prompt);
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
        if let ParameterUse::ListTable(query) = prompt.purpose {
            self.list_table(prompt.tab_id, query, values);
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

/// The table query these statements are, if the console still shows the one of its table. Running
/// it from the editor is then the same as filtering: the result can still be edited and sorted.
fn listed_query(tab: &QueryTab, statements: &[String]) -> Option<TableQuery> {
    let [sql] = statements else {
        return None;
    };
    (tab.preview.is_some() && *sql == tab.view.shown).then(|| tab.view.query.clone())
}
