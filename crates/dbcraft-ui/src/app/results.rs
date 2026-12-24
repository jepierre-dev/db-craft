//! Actions over the visible result: reading more rows, sorting, filtering, copying and adding.
use std::collections::HashMap;
use std::time::Duration;

use dbcraft_core::{
    assess_risk, build_table_query, parameter_names, substitute_parameters, DbError,
    ExecutionOutcome, ParameterValue, ResultSet, RowPage, Selection, SelectionSummary, TableQuery,
    TxState,
};
use uuid::Uuid;

use crate::app::DbCraftApp;
use crate::runtime::{CopyFormat, UiCommand};
use crate::state::{
    selected_range, Confirmation, ConfirmedAction, Level, ParameterPrompt, ParameterUse, QueryTab,
    RunScope, SummaryKey, TableListing,
};
use crate::views::count;

/// Page size when the user asks for everything: fewer trips to the server.
const FULL_READ_PAGE: usize = 10_000;

/// How long a read may stay open without being used. It holds locks in the server, so in
/// production it is let go much earlier.
const IDLE_READ: Duration = Duration::from_secs(60);
const IDLE_READ_PRODUCTION: Duration = Duration::from_secs(15);

impl DbCraftApp {
    pub(super) fn idle_read_limit(&self) -> Duration {
        let tag = self
            .active_connection
            .as_ref()
            .and_then(|c| c.config.color_tag.as_deref());
        match tag {
            Some("prod") => IDLE_READ_PRODUCTION,
            _ => IDLE_READ,
        }
    }

    /// Asks for the next page of the active tab, or for all of them one after the other.
    pub(crate) fn read_more(&mut self, all: bool) {
        let Some(active) = &self.active_connection else {
            return;
        };
        let Some(tab) = self.tabs.get_mut(self.active_tab_idx) else {
            return;
        };
        tab.view.paging.all |= all;
        let request = self.next_run_id;
        if let Some(command) = next_page(tab, active.epoch, request, self.max_rows) {
            self.next_run_id += 1;
            self.worker.send(command);
        }
    }

    pub(crate) fn stop_reading(&mut self) {
        let Some(tab) = self.tabs.get_mut(self.active_tab_idx) else {
            return;
        };
        // Reading everything stops at the end of the current page, and can go on later. Only
        // insisting cancels that page too, which ends the read.
        let was_reading_all = std::mem::take(&mut tab.view.paging.all);
        if !was_reading_all && tab.view.paging.request.is_some() {
            self.worker.send(UiCommand::CancelQuery { tab_id: tab.id });
        }
    }

    /// Releases what an open read holds in the server, keeping the rows.
    pub(crate) fn close_read(&mut self) {
        let Some(active) = &self.active_connection else {
            return;
        };
        if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
            tab.end_reading("Cerraste la lectura.");
            self.worker.send(UiCommand::EndRead {
                epoch: active.epoch,
                tab_id: tab.id,
            });
        }
    }

    pub(super) fn finish_page(
        &mut self,
        tab_id: Uuid,
        request: u64,
        result: Result<RowPage, DbError>,
        tx_state: Option<TxState>,
    ) {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) else {
            return;
        };
        if tab.view.paging.request != Some(request) {
            return;
        }
        if let Some(tx_state) = tx_state {
            tab.tx_state = tx_state;
        }
        match result {
            Ok(page) => {
                tab.view.paging.wait(page.more);
                if let Some(ExecutionOutcome::Rows(rs)) = &mut tab.last_result {
                    rs.append(page);
                }
                let Some(active) = &self.active_connection else {
                    return;
                };
                if tab.view.paging.all {
                    let request = self.next_run_id;
                    match next_page(tab, active.epoch, request, self.max_rows) {
                        Some(command) => {
                            self.next_run_id += 1;
                            self.worker.send(command);
                        }
                        None => tab.view.paging.all = false,
                    }
                }
            }
            Err(err) => {
                let reason = match &err {
                    DbError::Cancelled => "Detuviste la lectura.".to_string(),
                    err => format!("{err}."),
                };
                tab.end_reading(&reason);
                if !matches!(err, DbError::Cancelled | DbError::ReadEnded(_)) {
                    let text = format!("[{}] No se pudieron leer más filas. {err}", tab.title);
                    self.messages.notify(Level::Error, text);
                }
            }
        }
    }

    /// Lists the table of the active tab with another order or filter, asking for the values of
    /// a new filter that has `:name` parameters.
    pub(crate) fn request_table_query(&mut self, query: TableQuery) {
        let (quote, engine) = (self.active_identifier_quote(), self.active_engine());
        let Some(tab) = self.tabs.get(self.active_tab_idx) else {
            return;
        };
        let (Some((path, _)), Some(active)) = (&tab.preview, &self.active_connection) else {
            return;
        };
        if tab.is_running() {
            return;
        }
        let shown = match build_table_query(path, &query, quote, engine) {
            Ok(sql) => sql,
            Err(err) => {
                self.messages.notify(Level::Error, err.to_string());
                return;
            }
        };
        let names = parameter_names([shown.as_str()], engine);
        if names.is_empty() {
            self.list_table(tab.id, query, HashMap::new());
            return;
        }
        // Another order keeps the values. Asking for the same again is how to change them.
        let current = &tab.view.query;
        if query.filter == current.filter && query.sort != current.sort {
            self.list_table(tab.id, query, tab.view.values.clone());
            return;
        }
        let remembered = &self.parameter_memory;
        let mut prompt = ParameterPrompt::new(tab.id, active.epoch, vec![shown], names, remembered);
        prompt.purpose = ParameterUse::ListTable(query);
        self.parameter_prompt = Some(prompt);
    }

    /// Lists a table once the values of its filter are known, stopping to ask if that destroys
    /// data or discards the draft.
    pub(super) fn list_table(
        &mut self,
        tab_id: Uuid,
        query: TableQuery,
        values: HashMap<String, ParameterValue>,
    ) {
        let (quote, engine) = (self.active_identifier_quote(), self.active_engine());
        let Some(tab) = self.tabs.iter().find(|t| t.id == tab_id) else {
            return;
        };
        let Some((path, _)) = tab.preview.as_ref().filter(|_| !tab.is_running()) else {
            return;
        };
        // Its filter was checked before asking for the values.
        let Ok(shown) = build_table_query(path, &query, quote, engine) else {
            return;
        };
        let sql = substitute_parameters(&shown, &values, engine);
        let risk = assess_risk(&sql, engine).map(|risk| risk.description().to_string());
        let reasons: Vec<String> = risk.into_iter().chain(tab.lost_edits()).collect();
        let listing = TableListing {
            query,
            values,
            shown,
            sql,
        };
        if reasons.is_empty() {
            self.run_table_query(tab_id, listing);
            return;
        }
        self.confirmation = Some(Confirmation {
            title: "¿Volver a consultar la tabla?".to_string(),
            reasons,
            sql: Some(format!("{};", listing.sql)),
            accept_label: "Consultar",
            action: ConfirmedAction::RunTableQuery {
                tab_id,
                listing: Box::new(listing),
            },
        });
    }

    pub(super) fn run_table_query(&mut self, tab_id: Uuid, listing: TableListing) {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) else {
            return;
        };
        let Some((_, listed)) = &mut tab.preview else {
            return;
        };
        listed.clone_from(&listing.sql);
        // The console keeps showing the real query, unless the user wrote something else there.
        if tab.sql.trim().trim_end_matches(';') == tab.view.shown {
            tab.sql = format!("{};", listing.shown);
            tab.touch();
        }
        tab.view.filter_draft.clone_from(&listing.query.filter);
        tab.view.query = listing.query;
        tab.view.shown = listing.shown;
        tab.view.values = listing.values;
        self.start_statements(tab_id, vec![listing.sql], None);
    }

    /// Runs the query of the visible result again, to go on after its read ended.
    pub(crate) fn run_result_again(&mut self) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let sql = tab.view.sql.clone();
        if tab.view.from_table {
            let (id, query, values) = (tab.id, tab.view.query.clone(), tab.view.values.clone());
            self.list_table(id, query, values);
        } else if sql.is_empty() {
            self.run_active_tab(RunScope::Current);
        } else {
            self.run_quick_sql(&sql);
        }
    }

    pub(crate) fn copy_selection(&mut self, format: CopyFormat) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        if let (Some(ExecutionOutcome::Rows(rs)), Some(cell)) =
            (&tab.last_result, tab.selected_cell)
        {
            let range = selected_range(cell, tab.view.anchor);
            let selection = selection(tab, rs, range);
            self.worker
                .send(UiCommand::CopySelection { selection, format });
        }
    }

    /// Copies every row read so far.
    pub(crate) fn copy_all(&mut self, format: CopyFormat) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        if let Some(ExecutionOutcome::Rows(rs)) = &tab.last_result {
            let range = dbcraft_core::CellRange {
                rows: 0..rs.rows.len(),
                cols: 0..rs.columns.len(),
            };
            let selection = selection(tab, rs, range);
            self.worker
                .send(UiCommand::CopySelection { selection, format });
        }
    }

    /// Keeps the numbers of the status bar up to date with the selection.
    pub(crate) fn update_summary(&mut self) {
        let Some(tab) = self.tabs.get_mut(self.active_tab_idx) else {
            return;
        };
        let Some(wanted) = summary_key(tab) else {
            return;
        };
        if !tab.view.summary.needs(&wanted) {
            return;
        }
        let Some(ExecutionOutcome::Rows(rs)) = &tab.last_result else {
            return;
        };
        let selection = selection(tab, rs, wanted.range.clone());
        self.worker.send(UiCommand::Summarize {
            tab_id: tab.id,
            key: wanted.clone(),
            selection,
        });
        tab.view.summary.pending = Some(wanted);
    }

    pub(super) fn finish_summary(
        &mut self,
        tab_id: Uuid,
        key: SummaryKey,
        result: Result<SelectionSummary, String>,
    ) {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) else {
            return;
        };
        let summary = &mut tab.view.summary;
        if summary.pending.as_ref() == Some(&key) {
            summary.pending = None;
            summary.ready = Some((key, result));
        }
    }

    pub(super) fn text_ready(&mut self, text: String, rows: usize, ctx: &egui::Context) {
        ctx.copy_text(text);
        if rows > 1 {
            self.messages
                .notify(Level::Success, format!("Copiado: {}.", count(rows, "fila")));
        }
    }
}

/// Selection of several cells, which is when adding them makes sense.
pub(crate) fn summary_key(tab: &QueryTab) -> Option<SummaryKey> {
    let range = selected_range(tab.selected_cell?, tab.view.anchor);
    (range.cells() > 1).then(|| SummaryKey {
        result_id: tab.result_id,
        range,
        revision: tab.changes.revision(),
    })
}

fn selection(tab: &QueryTab, rs: &ResultSet, range: dbcraft_core::CellRange) -> Selection {
    Selection {
        columns: rs.columns.clone(),
        rows: rs.rows.clone(),
        edits: tab.changes.updates.clone(),
        range,
    }
}

fn next_page(tab: &mut QueryTab, epoch: u64, request: u64, page: usize) -> Option<UiCommand> {
    let paging = &mut tab.view.paging;
    let Some(ExecutionOutcome::Rows(rs)) = &tab.last_result else {
        return None;
    };
    let read = rs.more.filter(|_| paging.request.is_none())?;
    if tab.run.is_some() {
        return None;
    }
    paging.request = Some(request);
    Some(UiCommand::FetchMore {
        epoch,
        tab_id: tab.id,
        request,
        read_id: read.id,
        max_rows: if paging.all {
            page.max(FULL_READ_PAGE)
        } else {
            page
        },
    })
}

#[cfg(test)]
mod tests {
    use dbcraft_core::{OpenRead, RowStore};

    use super::*;

    fn tab_with_open_read() -> QueryTab {
        let mut tab = QueryTab::new("t", "");
        tab.last_result = Some(ExecutionOutcome::Rows(ResultSet {
            columns: Vec::new(),
            rows: RowStore::default(),
            elapsed_ms: 0,
            truncated: true,
            more: Some(OpenRead::new(None)),
        }));
        tab
    }

    #[test]
    fn pages_are_requested_one_at_a_time() {
        let mut tab = tab_with_open_read();
        assert!(next_page(&mut tab, 1, 7, 100).is_some());
        assert!(next_page(&mut tab, 1, 8, 100).is_none());
        assert_eq!(tab.view.paging.request, Some(7));
    }

    #[test]
    fn a_finished_read_explains_itself_and_asks_for_nothing_else() {
        let mut tab = tab_with_open_read();
        tab.end_reading("Motivo.");
        assert!(next_page(&mut tab, 1, 7, 100).is_none());
        assert!(tab.view.paging.stopped.is_some());

        // With every row on screen there is nothing to explain.
        let mut tab = tab_with_open_read();
        if let Some(ExecutionOutcome::Rows(rs)) = &mut tab.last_result {
            rs.truncated = false;
            rs.more = None;
        }
        tab.end_reading("Motivo.");
        assert!(tab.view.paging.stopped.is_none());
    }
}

#[cfg(test)]
#[path = "results_flow_tests.rs"]
mod flow_tests;
