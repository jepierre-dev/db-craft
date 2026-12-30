use std::time::Instant;

use dbcraft_core::{assess_risk, build_explain_sql, ObjectKind, ObjectPath};
use uuid::Uuid;

use crate::app::editing::place_cursor;
use crate::app::DbCraftApp;
use crate::runtime::UiCommand;
use crate::state::{
    BottomTab, Confirmation, ConfirmedAction, ConnectionRef, Level, Run, RunScope, Script,
};
use crate::theme;

/// Another statement could be run instead of the one that is pointed at.
const UNSURE_CURSOR: &str = "No se ejecutó: este texto tiene caracteres con los que no se puede \
    saber en qué sentencia está el cursor. Deja en la consola solo lo que quieras ejecutar y usa \
    Ejecutar todo (Ctrl+Mayús+Enter).";

impl DbCraftApp {
    pub(crate) fn run_active_tab(&mut self, scope: RunScope) {
        if !self.require_connection() {
            return;
        }
        let Some(tab) = self.active_tab() else {
            return;
        };
        if scope == RunScope::Current && !tab.cursor_is_sure {
            self.messages
                .notify(Level::Warning, theme::keys(&self.ctx, UNSURE_CURSOR));
            return;
        }
        let (id, statements) = (tab.id, tab.statements_to_run(scope, self.active_engine()));
        if statements.is_empty() {
            self.messages
                .notify(Level::Info, "No hay ninguna sentencia SQL que ejecutar.");
            return;
        }
        self.run_with_parameters(id, statements);
    }

    pub(crate) fn explain_active_tab(&mut self) {
        if !self.require_connection() {
            return;
        }
        let engine = self.active_engine();
        let Some(tab) = self.active_tab() else {
            return;
        };
        if !tab.cursor_is_sure {
            self.messages
                .notify(Level::Warning, theme::keys(&self.ctx, UNSURE_CURSOR));
            return;
        }
        let id = tab.id;
        if let Some(sql) = tab
            .statements_to_run(RunScope::Current, self.active_engine())
            .first()
        {
            self.run_with_parameters(id, vec![build_explain_sql(engine, sql)]);
        }
    }

    pub(crate) fn open_table_preview(&mut self, path: ObjectPath) {
        // Already open: go there instead of piling up copies or discarding its draft.
        if let Some(idx) = self
            .tabs
            .iter()
            .position(|t| t.preview.as_ref().is_some_and(|(p, _)| *p == path))
        {
            self.activate_tab(idx);
            self.bottom_tab = BottomTab::Results;
            return;
        }
        let quoted = path.quoted(self.active_identifier_quote());
        // Without a limit: only the rows the user scrolls to are read.
        let sql = format!("SELECT * FROM {quoted};");
        let id = self.open_sql(Some(path.name().to_string()), &sql);
        let statement = sql.trim_end_matches(';').to_string();
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
            tab.preview = Some((path, statement.clone()));
            tab.view.shown.clone_from(&statement);
        }
        self.start_statements(id, vec![statement], None);
    }

    pub(crate) fn count_table_rows(&mut self, path: ObjectPath) {
        let quoted = path.quoted(self.active_identifier_quote());
        let sql = format!("SELECT COUNT(*) AS total_filas FROM {quoted};");
        let id = self.open_sql(Some(format!("{} (total)", path.name())), &sql);
        self.start_statements(id, vec![sql.trim_end_matches(';').to_string()], None);
    }

    pub(crate) fn insert_text_into_editor(&mut self, snippet: &str) {
        if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
            tab.insert_at_cursor(snippet);
            place_cursor(&self.ctx, tab);
        }
    }

    pub(crate) fn cancel_active_query(&mut self) {
        if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
            tab.queue.clear();
            self.worker.send(UiCommand::CancelQuery { tab_id: tab.id });
        }
    }

    /// Runs statements, stopping to ask when they destroy data or discard the draft.
    pub(super) fn request_run(&mut self, tab_id: Uuid, statements: Vec<String>) {
        let Some(tab) = self.tabs.iter().find(|t| t.id == tab_id) else {
            return;
        };
        if tab.is_running() {
            return;
        }
        let engine = self.active_engine();
        let risky: Vec<(&String, &'static str)> = statements
            .iter()
            .filter_map(|sql| assess_risk(sql, engine).map(|risk| (sql, risk.description())))
            .collect();
        let mut reasons: Vec<String> = Vec::new();
        for (_, reason) in &risky {
            if !reasons.iter().any(|r| r == reason) {
                reasons.push(reason.to_string());
            }
        }
        reasons.extend(tab.lost_edits());
        if reasons.is_empty() {
            self.start_statements(tab_id, statements, None);
            return;
        }

        let target = self
            .active_connection
            .as_ref()
            .map(|c| c.config.name.clone())
            .unwrap_or_default();
        let sql = risky
            .iter()
            .map(|(sql, _)| format!("{sql};"))
            .collect::<Vec<_>>()
            .join("\n\n");
        self.confirmation = Some(Confirmation {
            title: format!("¿Ejecutar en «{target}»?"),
            reasons,
            sql: (!sql.is_empty()).then_some(sql),
            accept_label: "Ejecutar",
            action: ConfirmedAction::RunStatements { tab_id, statements },
        });
    }

    /// Launches statements one after the other. `step` continues a sequence already started.
    pub(super) fn start_statements(
        &mut self,
        tab_id: Uuid,
        statements: Vec<String>,
        step: Option<(usize, usize)>,
    ) {
        let keep_open = self.idle_read_limit();
        let Some(active) = &self.active_connection else {
            return;
        };
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) else {
            return;
        };
        if tab.is_running() {
            return;
        }
        tab.end_reading("Se ejecutó otra cosa en esta consola.");
        if step.is_none() {
            tab.script = Script::start(tab.tx_state);
        }
        let step = step.unwrap_or((1, statements.len()));
        let mut queue = std::collections::VecDeque::from(statements);
        let Some(sql) = queue.pop_front() else {
            return;
        };

        let source_table = tab
            .preview
            .as_ref()
            // Views have no rows of their own to edit.
            .filter(|(path, preview_sql)| path.kind == ObjectKind::Table && *preview_sql == sql)
            .map(|(path, _)| path.clone());
        let run_id = self.next_run_id;
        self.next_run_id += 1;

        tab.connection_id = Some(active.config.id);
        tab.queue = queue;
        tab.last_error = None;
        tab.changes.clear();
        tab.run = Some(Run {
            id: run_id,
            sql: sql.clone(),
            started: Instant::now(),
            connection: ConnectionRef {
                id: active.config.id,
                name: active.config.name.clone(),
                engine: active.config.engine,
            },
            source_table: source_table.clone(),
            step,
        });
        self.bottom_tab = BottomTab::Results;
        self.worker.send(UiCommand::ExecuteQuery {
            epoch: active.epoch,
            tab_id,
            run_id,
            sql,
            max_rows: self.max_rows,
            keep_open,
            source_table,
        });
    }

    pub(crate) fn run_quick_sql(&mut self, sql: &str) {
        if let Some(id) = self.active_tab().map(|t| t.id) {
            self.request_run(id, vec![sql.to_string()]);
        }
    }

    pub(crate) fn apply_row_edits(&mut self, tab_id: Uuid, statements: Vec<String>) {
        let Some(active) = &self.active_connection else {
            return;
        };
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) else {
            return;
        };
        if tab.is_running() || tab.source_table.is_none() {
            return;
        }
        tab.end_reading("Se cerró para aplicar los cambios.");
        let run_id = self.next_run_id;
        self.next_run_id += 1;
        tab.run = Some(Run {
            id: run_id,
            sql: statements.join("\n"),
            started: Instant::now(),
            connection: ConnectionRef {
                id: active.config.id,
                name: active.config.name.clone(),
                engine: active.config.engine,
            },
            source_table: tab.source_table.clone(),
            step: (1, 1),
        });
        self.worker.send(UiCommand::ApplyRowEdits {
            epoch: active.epoch,
            tab_id,
            run_id,
            statements,
        });
    }

    fn require_connection(&mut self) -> bool {
        if self.active_connection.is_none() {
            self.messages.notify(
                Level::Warning,
                "Conéctate primero a una base de datos: elige una en el explorador.",
            );
        }
        self.active_connection.is_some()
    }
}
