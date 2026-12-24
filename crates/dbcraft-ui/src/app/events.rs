use chrono::Utc;
use dbcraft_core::services::MigrationGuard;
use dbcraft_core::{leading_keywords, ExecutionOutcome, TxState};
use dbcraft_storage::QueryHistoryEntry;

use crate::app::{ActiveConnection, DbCraftApp};
use crate::runtime::{AppEvent, Epoch};
use crate::state::{Confirmation, ConfirmedAction, Level, Run, SshRetry};
use crate::views::count;

impl DbCraftApp {
    pub(super) fn process_events(&mut self, ctx: &egui::Context) {
        for event in self.worker.drain_events() {
            self.process_event(event, ctx);
        }
        self.process_vault_events();
    }

    fn process_event(&mut self, event: AppEvent, ctx: &egui::Context) {
        match event {
            AppEvent::TestConnectionResult { test_id, result } => {
                self.finish_test(test_id, result);
            }
            AppEvent::Connected {
                epoch,
                config,
                info,
            } => {
                self.connecting = None;
                self.failed_connection = None;
                if let Some(attempt) = self.ssh_attempt.take() {
                    self.remember_passphrase(attempt);
                }
                self.messages.log(
                    Level::Success,
                    format!("Conectado a «{}»: {}", config.name, info.version),
                );
                self.reset_explorer();
                self.loading_roots = true;
                self.tabs
                    .iter_mut()
                    .for_each(|t| t.detach_from_connection());
                self.watch_schema(config.id, config.engine);
                self.active_connection = Some(ActiveConnection {
                    guard: MigrationGuard::open(&config),
                    epoch,
                    config,
                    info,
                    lost: false,
                });
            }
            AppEvent::ConnectFailed { config, error } => {
                self.connecting = None;
                let error = match self.ssh_attempt.take() {
                    Some(attempt) => self.ask_about_ssh(attempt.config, SshRetry::Connect, error),
                    None => Some(error),
                };
                if let Some(error) = error {
                    self.show_failed_connection(config, error);
                }
            }
            AppEvent::HostTrusted { result } => self.finish_trust(result),
            AppEvent::Reached { epoch, reached } => {
                let active = self.active_connection.as_mut();
                if let Some(active) = active.filter(|c| c.epoch == epoch) {
                    let was_lost = std::mem::replace(&mut active.lost, !reached);
                    if was_lost && reached {
                        // Reading in the background could not do it by itself.
                        self.refresh_completion_schema();
                    }
                }
            }
            AppEvent::Disconnected => {
                if let Some(closed) = self.active_connection.take() {
                    let mut saved = self.saved_connections.iter();
                    if let Some(now) = saved.find(|c| c.id == closed.config.id).cloned() {
                        self.forget_schema_if_moved(&closed.config, &now);
                    }
                }
                if let Some(watch) = &mut self.schema_watch {
                    watch.disconnected();
                }
                self.reset_explorer();
                self.tabs
                    .iter_mut()
                    .for_each(|t| t.detach_from_connection());
                self.messages.log(Level::Info, "Desconectado.");
            }
            AppEvent::ChildrenLoaded {
                epoch,
                parent,
                result,
            } => {
                if !self.is_current(epoch) {
                    return;
                }
                match &parent {
                    Some(path) => {
                        self.loading_nodes.remove(path);
                    }
                    None => self.loading_roots = false,
                }
                match (parent, result) {
                    (None, Ok(nodes)) => {
                        self.root_nodes = nodes;
                        self.load_missing_roots();
                        // After the explorer, which uses the same session.
                        self.check_completion_schema();
                    }
                    (Some(path), Ok(nodes)) => {
                        self.children_cache.insert(path, nodes);
                        self.load_for_filter();
                    }
                    (parent, Err(err)) => {
                        // Cached as empty: asking again on every frame would flood the server.
                        if let Some(path) = parent {
                            self.children_cache.entry(path).or_default();
                        }
                        self.messages
                            .notify(Level::Error, format!("No se pudo leer el esquema: {err}"));
                    }
                }
            }
            AppEvent::TableDetailsLoaded {
                epoch,
                path,
                result,
            } => {
                if !self.is_current(epoch) {
                    return;
                }
                self.loading_structure = false;
                match result {
                    Ok(details) => {
                        self.structure_error = None;
                        self.inspected_table = Some(details);
                    }
                    Err(err) => {
                        let text =
                            format!("No se pudo leer la estructura de {}: {err}", path.name());
                        self.messages.log(Level::Error, text.clone());
                        self.structure_error = Some(text);
                    }
                }
            }
            AppEvent::DiagramRead {
                epoch,
                read_id,
                result,
            } => self.finish_diagram_read(epoch, read_id, result),
            AppEvent::SchemaRefreshed {
                epoch,
                read_id,
                news,
                search_path,
            } => {
                if self.is_current(epoch) {
                    self.finish_schema_refresh(read_id, news, search_path);
                }
            }
            AppEvent::SearchPathChanged {
                epoch,
                tab_id,
                search_path,
            } => {
                let is_current = self.is_current(epoch);
                if let Some(watch) = self.schema_watch.as_mut().filter(|_| is_current) {
                    watch.set_tab_path(tab_id, search_path);
                }
            }
            AppEvent::CompletionReady { id, found } => self.receive_completion(id, found),
            AppEvent::Design(event) => self.finish_design_work(event),
            AppEvent::QueryFinished {
                run_id,
                result,
                tx_state,
            } => self.finish_query(run_id, result, tx_state),
            AppEvent::RowEditsApplied {
                run_id,
                result,
                tx_state,
            } => self.finish_row_edits(run_id, result, tx_state),
            AppEvent::SqlFile(event) => self.handle_file_event(event),
            AppEvent::PageRead {
                tab_id,
                request,
                result,
                tx_state,
            } => self.finish_page(tab_id, request, result, tx_state),
            AppEvent::SummaryReady {
                tab_id,
                key,
                result,
            } => self.finish_summary(tab_id, key, result),
            AppEvent::TextReady { text, rows } => self.text_ready(text, rows, ctx),
            AppEvent::Notice { level, text } => self.messages.notify(level, text),
        }
    }

    fn is_current(&self, epoch: Epoch) -> bool {
        self.active_connection
            .as_ref()
            .is_some_and(|c| c.epoch == epoch)
    }

    /// Ends the run with that id. `None` means nobody is waiting for it any more.
    fn take_run(&mut self, run_id: u64, tx_state: Option<TxState>) -> Option<(usize, Run)> {
        let idx = self
            .tabs
            .iter()
            .position(|t| t.run.as_ref().is_some_and(|r| r.id == run_id))?;
        if let Some(tx_state) = tx_state {
            self.tabs[idx].tx_state = tx_state;
        }
        self.tabs[idx].run.take().map(|run| (idx, run))
    }

    fn finish_query(
        &mut self,
        run_id: u64,
        result: Result<ExecutionOutcome, String>,
        tx_state: Option<TxState>,
    ) {
        let Some((idx, run)) = self.take_run(run_id, tx_state) else {
            return;
        };
        let tab = &mut self.tabs[idx];
        let title = tab.title.clone();
        let (step, total) = run.step;
        tab.view.from_table = tab
            .preview
            .as_ref()
            .is_some_and(|(_, listed)| *listed == run.sql);
        tab.view.sql.clone_from(&run.sql);

        match result {
            Ok(outcome) => {
                let (row_count, summary) = match &outcome {
                    ExecutionOutcome::Rows(rs) => (
                        rs.rows.len() as u64,
                        format!(
                            "{}{}",
                            count(rs.rows.len(), "fila"),
                            if rs.truncated { ", hay más" } else { "" }
                        ),
                    ),
                    ExecutionOutcome::Affected { rows_affected, .. } => {
                        (*rows_affected, format!("filas afectadas: {rows_affected}"))
                    }
                };
                let elapsed_ms = outcome.elapsed_ms();
                self.messages.log(
                    Level::Success,
                    format!("[{title}] {summary} en {elapsed_ms} ms"),
                );
                tab.last_error = None;
                tab.result_id = run.id;
                tab.result_origin = Some(run.connection.clone());
                tab.source_table = run.source_table.clone();
                tab.selected_cell = None;
                tab.view.reset();
                if let ExecutionOutcome::Rows(rs) = &outcome {
                    tab.view.paging.wait(rs.more);
                }
                tab.last_result = Some(outcome);

                let pending: Vec<String> = tab.queue.drain(..).collect();
                let tab_id = tab.id;
                let first = leading_keywords(&run.sql).into_iter().next();
                let changes_schema = matches!(first.as_deref(), Some("CREATE" | "DROP" | "ALTER"));
                let commits = matches!(first.as_deref(), Some("COMMIT" | "END"));
                self.record_history(run, elapsed_ms as u64, Ok(row_count));
                if changes_schema {
                    self.refresh_schema();
                } else if commits {
                    // Until now nobody else could see what the transaction had changed.
                    self.refresh_completion_schema();
                }
                if !pending.is_empty() {
                    self.start_statements(tab_id, pending, Some((step + 1, total)));
                }
            }
            Err(err) => {
                let skipped = tab.queue.len();
                tab.queue.clear();
                let shown = if total > 1 {
                    let rest = match skipped {
                        0 => "Las anteriores sí se ejecutaron.".to_string(),
                        1 => "La siguiente no se ejecutó.".to_string(),
                        n => format!("Las {n} siguientes no se ejecutaron."),
                    };
                    format!("Falló la sentencia {step} de {total}. {rest}\n{err}")
                } else {
                    err.clone()
                };
                tab.last_error = Some(shown);
                self.messages.log(Level::Error, format!("[{title}] {err}"));
                let elapsed = run.started.elapsed().as_millis() as u64;
                self.record_history(run, elapsed, Err(err));
            }
        }
    }

    fn finish_row_edits(
        &mut self,
        run_id: u64,
        result: Result<usize, String>,
        tx_state: Option<TxState>,
    ) {
        let Some((idx, run)) = self.take_run(run_id, tx_state) else {
            return;
        };
        let elapsed = run.started.elapsed().as_millis() as u64;
        let tab = &mut self.tabs[idx];
        match result {
            Ok(count) => {
                tab.changes.clear();
                tab.last_error = None;
                let tab_id = tab.id;
                let preview = tab.preview.as_ref().map(|(_, sql)| sql.clone());
                self.messages
                    .notify(Level::Success, format!("Cambios aplicados: {count}."));
                self.record_history(run, elapsed, Ok(count as u64));
                if let Some(sql) = preview {
                    self.start_statements(tab_id, vec![sql], None);
                }
            }
            Err(err) => {
                // The draft is kept, so the user can fix it or try again.
                self.messages.notify(Level::Error, err.clone());
                self.record_history(run, elapsed, Err(err));
            }
        }
    }

    fn record_history(&mut self, run: Run, elapsed_ms: u64, outcome: Result<u64, String>) {
        let entry = QueryHistoryEntry {
            id: 0,
            connection_id: Some(run.connection.id),
            connection_name: run.connection.name,
            engine: run.connection.engine,
            sql: run.sql,
            executed_at: Utc::now(),
            elapsed_ms,
            row_count: outcome.as_ref().ok().copied(),
            success: outcome.is_ok(),
            error_message: outcome.err(),
        };
        match self.store.as_ref().map(|s| s.record_history(&entry)) {
            Some(Ok(_)) => self.reload_history(),
            Some(Err(err)) => self.messages.log(
                Level::Warning,
                format!("No se pudo guardar en el historial: {err}"),
            ),
            None => self.history.insert(0, entry),
        }
    }

    pub(crate) fn reload_history(&mut self) {
        if let Some(store) = &self.store {
            if let Ok(entries) = store.list_history(Some(&self.history_filter), 200) {
                self.history = entries;
            }
        }
    }

    pub(crate) fn request_clear_history(&mut self) {
        self.confirmation = Some(Confirmation {
            title: "¿Borrar todo el historial?".to_string(),
            reasons: vec![
                "Se eliminarán las consultas de todas las conexiones, no solo las que ves aquí."
                    .to_string(),
            ],
            sql: None,
            accept_label: "Borrar historial",
            action: ConfirmedAction::ClearHistory,
        });
    }

    pub(super) fn clear_history_now(&mut self) {
        match self.store.as_ref().map(|s| s.clear_history()) {
            Some(Err(err)) => self.messages.notify(
                Level::Error,
                format!("No se pudo borrar el historial: {err}"),
            ),
            _ => self.history.clear(),
        }
    }
}
