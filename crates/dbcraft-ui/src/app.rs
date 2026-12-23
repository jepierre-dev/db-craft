use std::collections::{HashMap, HashSet};

use chrono::Utc;
use dbcraft_core::{
    build_explain_sql, statement_at_offset, ConnectionConfig, DriverRegistry, ExecutionOutcome,
    MetadataNode, ObjectPath, ServerInfo, TableDetails,
};
use dbcraft_storage::{AppStore, QueryHistoryEntry};

use crate::runtime::{AppEvent, BackendWorker, UiCommand};
use crate::state::{BottomTab, ConnectionForm, QueryTab, DEFAULT_SQL};
use crate::theme::{self, Palette, ThemeMode};
use crate::views;

pub struct DbCraftApp {
    pub(crate) registry: DriverRegistry,
    pub(crate) worker: BackendWorker,
    pub(crate) store: Option<AppStore>,
    pub(crate) saved_connections: Vec<ConnectionConfig>,
    pub(crate) active_connection: Option<(ConnectionConfig, ServerInfo)>,
    pub(crate) connecting: bool,

    // Lazy explorer tree state
    pub(crate) root_nodes: Vec<MetadataNode>,
    pub(crate) children_cache: HashMap<ObjectPath, Vec<MetadataNode>>,
    pub(crate) loading_nodes: HashSet<ObjectPath>,
    pub(crate) explorer_filter: String,

    // SQL tabs & bottom panels
    pub(crate) tabs: Vec<QueryTab>,
    pub(crate) active_tab_idx: usize,
    pub(crate) next_tab_number: usize,
    pub(crate) max_rows: usize,
    pub(crate) bottom_tab: BottomTab,
    pub(crate) messages: Vec<String>,

    // Query history
    pub(crate) history: Vec<QueryHistoryEntry>,
    pub(crate) history_filter: String,

    // Table structure inspector
    pub(crate) inspected_table: Option<TableDetails>,
    pub(crate) loading_structure: bool,
    pub(crate) structure_error: Option<String>,

    // New connection modal
    pub(crate) conn_form: ConnectionForm,

    // Active visual theme
    pub(crate) theme_mode: ThemeMode,
}

impl DbCraftApp {
    pub fn new(cc: &eframe::CreationContext<'_>, registry: DriverRegistry) -> Self {
        let theme_mode = ThemeMode::Dark;
        theme::apply_theme(&cc.egui_ctx, theme_mode);

        let worker = BackendWorker::start(cc.egui_ctx.clone(), registry.clone());
        let mut messages = Vec::new();

        let (store, saved_connections, history) = match AppStore::open_default() {
            Ok(store) => {
                let mut conns = store.list_connections().unwrap_or_default();
                if conns.is_empty() {
                    let demo = ConnectionConfig::sqlite_memory("SQLite Demo (:memory:)");
                    let _ = store.save_connection(&demo);
                    conns.push(demo);
                }
                let hist = store.list_history(None, 200).unwrap_or_default();
                if let Some(path) = store.db_path() {
                    messages.push(format!("Almacenamiento local listo: {}", path.display()));
                }
                (Some(store), conns, hist)
            }
            Err(err) => {
                messages.push(format!(
                    "Aviso: no se pudo abrir almacenamiento local ({err}); usando modo temporal."
                ));
                (
                    None,
                    vec![ConnectionConfig::sqlite_memory("SQLite Demo (:memory:)")],
                    Vec::new(),
                )
            }
        };

        messages.push(
            "DB Craft listo. Selecciona una conexión o crea una nueva con '+ Nueva conexión'."
                .to_string(),
        );

        Self {
            registry,
            worker,
            store,
            saved_connections,
            active_connection: None,
            connecting: false,
            root_nodes: Vec::new(),
            children_cache: HashMap::new(),
            loading_nodes: HashSet::new(),
            explorer_filter: String::new(),
            tabs: vec![QueryTab::new(1, DEFAULT_SQL)],
            active_tab_idx: 0,
            next_tab_number: 2,
            max_rows: 1_000,
            bottom_tab: BottomTab::Results,
            messages,
            history,
            history_filter: String::new(),
            inspected_table: None,
            loading_structure: false,
            structure_error: None,
            conn_form: ConnectionForm::default(),
            theme_mode,
        }
    }

    pub(crate) fn palette(&self) -> Palette {
        Palette::for_mode(self.theme_mode)
    }

    pub(crate) fn toggle_theme(&mut self, ctx: &egui::Context) {
        self.theme_mode.toggle();
        theme::apply_theme(ctx, self.theme_mode);
    }

    pub(crate) fn reload_history(&mut self) {
        if let Some(store) = &self.store {
            if let Ok(entries) = store.list_history(Some(&self.history_filter), 200) {
                self.history = entries;
            }
        }
    }

    pub(crate) fn active_identifier_quote(&self) -> char {
        self.active_connection
            .as_ref()
            .and_then(|(c, _)| self.registry.capabilities(c.engine))
            .map(|cap| cap.identifier_quote)
            .unwrap_or('"')
    }

    pub(crate) fn inspect_table(&mut self, path: ObjectPath) {
        self.loading_structure = true;
        self.structure_error = None;
        self.bottom_tab = BottomTab::Structure;
        self.worker.send(UiCommand::LoadTableDetails { path });
    }

    pub(crate) fn explain_active_tab(&mut self) {
        let Some((cfg, _)) = &self.active_connection else {
            self.messages
                .push("Conéctate a una base de datos antes de ejecutar EXPLAIN.".to_string());
            self.bottom_tab = BottomTab::Messages;
            return;
        };
        let engine = cfg.engine;
        let Some(tab) = self.tabs.get(self.active_tab_idx) else {
            return;
        };
        let base_sql = statement_at_offset(&tab.sql, tab.sql.len())
            .map(|s| s.sql.to_string())
            .unwrap_or_else(|| tab.sql.trim().to_string());
        if base_sql.trim().is_empty() {
            return;
        }
        let explain_sql = build_explain_sql(engine, &base_sql);
        self.execute_active_tab(Some(explain_sql));
    }

    pub(crate) fn execute_active_tab(&mut self, custom_sql: Option<String>) {
        if self.active_connection.is_none() {
            self.messages
                .push("Conéctate a una base de datos antes de ejecutar consultas.".to_string());
            self.bottom_tab = BottomTab::Messages;
            return;
        }
        let Some(tab) = self.tabs.get_mut(self.active_tab_idx) else {
            return;
        };
        if tab.is_running {
            return;
        }

        let is_manual_query = custom_sql.is_none();
        let sql_to_run = custom_sql.unwrap_or_else(|| {
            statement_at_offset(&tab.sql, tab.sql.len())
                .map(|s| s.sql.to_string())
                .unwrap_or_else(|| tab.sql.trim().to_string())
        });

        if sql_to_run.trim().is_empty() {
            return;
        }

        tab.is_running = true;
        tab.last_error = None;
        if is_manual_query {
            tab.source_table = None;
            tab.changes.clear();
        }
        tab.last_executed_sql = Some(sql_to_run.clone());
        self.worker.send(UiCommand::ExecuteQuery {
            tab_id: tab.id,
            sql: sql_to_run,
            max_rows: self.max_rows,
        });
    }

    fn record_query_history(
        &mut self,
        sql: String,
        elapsed_ms: u64,
        row_count: Option<u64>,
        success: bool,
        error_message: Option<String>,
    ) {
        let Some((cfg, _)) = &self.active_connection else {
            return;
        };
        let entry = QueryHistoryEntry {
            id: 0,
            connection_id: Some(cfg.id),
            connection_name: cfg.name.clone(),
            engine: cfg.engine,
            sql,
            executed_at: Utc::now(),
            elapsed_ms,
            row_count,
            success,
            error_message,
        };
        if let Some(store) = &self.store {
            if let Err(err) = store.record_history(&entry) {
                self.messages
                    .push(format!("No se pudo guardar en historial: {err}"));
            } else {
                self.reload_history();
            }
        } else {
            self.history.insert(0, entry);
        }
    }

    fn process_events(&mut self) {
        for event in self.worker.drain_events() {
            match event {
                AppEvent::TestConnectionResult(res) => {
                    self.conn_form.testing = false;
                    self.conn_form.test_status = Some(match res {
                        Ok(info) => {
                            Ok(format!("Conexión OK: {} ({})", info.version, info.database))
                        }
                        Err(err) => Err(err),
                    });
                }
                AppEvent::Connected { config, info } => {
                    self.connecting = false;
                    self.messages.push(format!(
                        "Conectado a '{}' — {} ({})",
                        config.name, info.version, info.database
                    ));
                    self.active_connection = Some((config, info));
                    self.root_nodes.clear();
                    self.children_cache.clear();
                    self.loading_nodes.clear();
                }
                AppEvent::ConnectFailed(err) => {
                    self.connecting = false;
                    self.messages.push(format!("Error al conectar: {err}"));
                    self.bottom_tab = BottomTab::Messages;
                }
                AppEvent::Disconnected => {
                    self.connecting = false;
                    self.active_connection = None;
                    self.root_nodes.clear();
                    self.children_cache.clear();
                    self.loading_nodes.clear();
                    self.inspected_table = None;
                    self.loading_structure = false;
                    self.structure_error = None;
                    self.messages.push("Desconectado.".to_string());
                }
                AppEvent::ChildrenLoaded { parent, result } => {
                    if let Some(p) = &parent {
                        self.loading_nodes.remove(p);
                    }
                    match result {
                        Ok(nodes) => match parent {
                            None => self.root_nodes = nodes,
                            Some(p) => {
                                self.children_cache.insert(p, nodes);
                            }
                        },
                        Err(err) => {
                            self.messages.push(format!("Error cargando esquema: {err}"));
                        }
                    }
                }
                AppEvent::TableDetailsLoaded { path, result } => {
                    self.loading_structure = false;
                    match result {
                        Ok(details) => {
                            self.structure_error = None;
                            self.inspected_table = Some(details);
                        }
                        Err(err) => {
                            self.structure_error = Some(err.clone());
                            self.messages.push(format!(
                                "Error cargando estructura de '{}': {err}",
                                path.name()
                            ));
                        }
                    }
                }
                AppEvent::QueryFinished { tab_id, result } => {
                    struct HistoryPayload {
                        sql: String,
                        elapsed_ms: u64,
                        row_count: Option<u64>,
                        success: bool,
                        err_msg: Option<String>,
                    }
                    let mut history_payload: Option<HistoryPayload> = None;

                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                        tab.is_running = false;
                        let ran_sql = tab.last_executed_sql.take().unwrap_or_default();

                        match result {
                            Ok((outcome, tx_state)) => {
                                tab.tx_state = tx_state;
                                tab.last_error = None;
                                match &outcome {
                                    ExecutionOutcome::Rows(rs) => {
                                        self.messages.push(format!(
                                            "[{}] {} fila(s){} en {} ms",
                                            tab.title,
                                            rs.rows.len(),
                                            if rs.truncated { " (truncado)" } else { "" },
                                            rs.elapsed_ms
                                        ));
                                        history_payload = Some(HistoryPayload {
                                            sql: ran_sql,
                                            elapsed_ms: rs.elapsed_ms as u64,
                                            row_count: Some(rs.rows.len() as u64),
                                            success: true,
                                            err_msg: None,
                                        });
                                    }
                                    ExecutionOutcome::Affected {
                                        rows_affected,
                                        elapsed_ms,
                                    } => {
                                        self.messages.push(format!(
                                            "[{}] OK — {} fila(s) afectada(s) en {} ms",
                                            tab.title, rows_affected, elapsed_ms
                                        ));
                                        history_payload = Some(HistoryPayload {
                                            sql: ran_sql,
                                            elapsed_ms: *elapsed_ms as u64,
                                            row_count: Some(*rows_affected),
                                            success: true,
                                            err_msg: None,
                                        });
                                    }
                                }
                                tab.last_result = Some(outcome);
                                tab.selected_cell = None;
                                self.bottom_tab = BottomTab::Results;
                            }
                            Err(err) => {
                                tab.last_error = Some(err.clone());
                                self.messages.push(format!("[{}] Error: {err}", tab.title));
                                history_payload = Some(HistoryPayload {
                                    sql: ran_sql,
                                    elapsed_ms: 0,
                                    row_count: None,
                                    success: false,
                                    err_msg: Some(err),
                                });
                                self.bottom_tab = BottomTab::Messages;
                            }
                        }
                    }

                    if let Some(p) = history_payload {
                        if !p.sql.trim().is_empty() {
                            self.record_query_history(
                                p.sql,
                                p.elapsed_ms,
                                p.row_count,
                                p.success,
                                p.err_msg,
                            );
                        }
                    }
                }
                AppEvent::BatchApplied { tab_id, result } => {
                    let mut refresh_sql: Option<String> = None;
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                        tab.is_running = false;
                        match result {
                            Ok((count, tx_state)) => {
                                tab.tx_state = tx_state;
                                tab.changes.clear();
                                tab.last_error = None;
                                self.messages.push(format!(
                                    "[{}] {count} cambio(s) aplicado(s) correctamente.",
                                    tab.title
                                ));
                                if tab.source_table.is_some() && !tab.sql.trim().is_empty() {
                                    refresh_sql = Some(tab.sql.clone());
                                }
                            }
                            Err(err) => {
                                tab.last_error = Some(err.clone());
                                self.messages.push(format!(
                                    "[{}] Error aplicando cambios: {err}",
                                    tab.title
                                ));
                                self.bottom_tab = BottomTab::Messages;
                            }
                        }
                    }
                    if let Some(sql) = refresh_sql {
                        self.execute_active_tab(Some(sql));
                    }
                }
                AppEvent::InfoMessage(msg) => {
                    self.messages.push(msg);
                }
            }
        }
    }
}

impl eframe::App for DbCraftApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.process_events();
        views::toolbar::render_top_bar(self, ctx);
        views::status_bar::render_status_bar(self, ctx);
        views::explorer::render_explorer_panel(self, ctx);
        views::editor::render_workspace_panel(self, ctx);
        views::connection_modal::render_connection_modal(self, ctx);
        views::diff_modal::render_diff_modal(self, ctx);
    }
}
