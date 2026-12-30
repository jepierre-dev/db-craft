mod about;
#[cfg(test)]
mod about_tests;
#[cfg(test)]
mod agent_process_tests;
mod agent_writes;
#[cfg(test)]
mod agent_writes_tests;
mod agents;
#[cfg(test)]
mod agents_groups_tests;
#[cfg(test)]
mod agents_tests;
pub(crate) mod completion;
#[cfg(test)]
mod completion_diagram_tests;
#[cfg(test)]
mod completion_flow_tests;
#[cfg(test)]
mod confirm_kinds_tests;
mod connections;
#[cfg(test)]
mod console_keys_tests;
#[cfg(test)]
mod console_results_tests;
mod consoles;
mod design;
mod design_exit;
#[cfg(test)]
mod design_flow_tests;
#[cfg(test)]
mod design_held_tests;
#[cfg(test)]
mod diagram_flow_tests;
mod diagrams;
mod discard;
pub(crate) mod editing;
#[cfg(test)]
mod editor_cursor_tests;
#[cfg(test)]
mod endless_read_tests;
mod events;
mod files;
mod held_input;
#[cfg(test)]
mod held_input_tests;
#[cfg(test)]
mod hidden_window_tests;
#[cfg(test)]
mod keys_tests;
#[cfg(test)]
mod parameter_keys_tests;
mod parameters;
#[cfg(test)]
#[path = "../../dbcraft-postgres/tests/turn/mod.rs"]
pub(crate) mod postgres_turn;
mod protection;
mod queries;
#[cfg(test)]
mod question_tests;
#[cfg(test)]
mod quit_tests;
// Only a Mac says it apart from closing the window.
#[cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
mod quit;
pub(crate) mod results;
mod saved_connections;
#[cfg(test)]
mod script_tests;
mod shortcuts;
pub(crate) mod ssh;
#[cfg(test)]
#[path = "app/ssh_tests/mod.rs"]
mod ssh_tests;
mod tabs;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod turning_buttons_tests;
#[cfg(test)]
mod two_windows_tests;
pub(crate) mod undo_memory;
#[cfg(feature = "update-trial")]
pub(crate) mod update_trial;
mod updates;
#[cfg(test)]
mod updates_tests;
mod vault;
mod vault_changes;
#[cfg(test)]
mod vault_changes_tests;
#[cfg(test)]
mod vault_flow_tests;
#[cfg(test)]
mod welcome_tests;
mod window;
#[cfg(test)]
mod write_accents_tests;
#[cfg(test)]
mod write_cut_tests;
#[cfg(test)]
mod write_dialog_tests;
#[cfg(test)]
mod write_reading_tests;
#[cfg(test)]
mod write_size_tests;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use dbcraft_core::services::MigrationGuard;
use dbcraft_core::{
    ConnectionConfig, DbError, DriverRegistry, EngineKind, MetadataNode, ObjectPath,
};
use dbcraft_core::{RowPool, ServerInfo, TableDetails};
use dbcraft_storage::{AppStore, QueryHistoryEntry, SavedAt, SavedConsole, StorageError};
use uuid::Uuid;

use crate::app::consoles::Autosave;
use crate::app::held_input::HeldInput;
use crate::app::protection::Protection;
#[cfg_attr(not(target_os = "macos"), allow(unused_imports))]
pub use crate::app::quit::QuitGate;
use crate::app::updates::Updates;
use crate::app::vault_changes::VaultChange;
use crate::runtime::agents::{AgentApps, AgentsWorker, FindApps};
use crate::runtime::vault::Vault;
use crate::runtime::vault_chain::Chain;
use crate::runtime::write_desk::WriteDesk;
use crate::runtime::{BackendWorker, Epoch};
use crate::state::about::{AboutState, Browser};
use crate::state::agents::AgentsState;
use crate::state::updates::UpdatesState;
use crate::state::{
    AgentWrites, BottomTab, CompletionState, Confirmation, Connecting, ConnectionForm,
    DiagramState, DiscardPrompt, FindBar, Level, MessageLog, ParameterEntry, ParameterPrompt,
    QueryTab, SchemaWatch, SshAttempt, SshPrompt, DEFAULT_SQL,
};
use crate::theme::{self, Palette, ThemeMode};
use crate::views;

/// Connection in use. `epoch` identifies it in every command sent to the worker.
pub struct ActiveConnection {
    pub epoch: Epoch,
    pub config: ConnectionConfig,
    pub info: ServerInfo,
    /// The last attempt found it cut. The next one opens it again.
    pub lost: bool,
    /// What the engine will answer if asked to change the schema.
    pub guard: MigrationGuard,
}

pub struct DbCraftApp {
    pub(crate) ctx: egui::Context,
    pub(crate) registry: DriverRegistry,
    pub(crate) worker: BackendWorker,
    pub(crate) store: Option<AppStore>,
    pub(crate) saved_connections: Vec<ConnectionConfig>,
    /// What this window has read of each connection. Another one may have changed it since.
    versions: HashMap<Uuid, SavedAt>,
    /// Connections that this window has deleted.
    deleted_here: HashSet<Uuid>,
    pub(crate) active_connection: Option<ActiveConnection>,
    pub(crate) connecting: Option<Connecting>,
    pub(crate) failed_connection: Option<(ConnectionConfig, DbError)>,
    ssh_attempt: Option<SshAttempt>,
    vault: Vault,
    /// What waits for the vault, by request.
    vault_changes: BTreeMap<Uuid, (VaultChange, Chain)>,
    protection: Option<Protection>,

    // Lazy explorer tree state
    pub(crate) root_nodes: Vec<MetadataNode>,
    pub(crate) children_cache: HashMap<ObjectPath, Vec<MetadataNode>>,
    pub(crate) loading_nodes: HashSet<ObjectPath>,
    pub(crate) loading_roots: bool,
    pub(crate) explorer_filter: String,

    // SQL tabs & bottom panels
    pub(crate) tabs: Vec<QueryTab>,
    pub(crate) active_tab_idx: usize,
    pub(crate) reveal_active_tab: bool,
    /// Gives the keyboard to the active editor on the next frame.
    pub(crate) focus_editor: bool,
    /// Scrolls the active editor to its cursor on the next frame.
    pub(crate) reveal_cursor: bool,
    pub(crate) find: FindBar,
    pub(crate) completion: CompletionState,
    /// Schema of the last connection, for the completion.
    pub(crate) schema_watch: Option<SchemaWatch>,
    pub(crate) closed_tabs: Vec<SavedConsole>,
    autosave: Autosave,
    pub(crate) next_tab_number: usize,
    pub(crate) next_run_id: u64,
    pub(crate) max_rows: usize,
    pub(crate) bottom_tab: BottomTab,
    pub(crate) messages: MessageLog,

    // Query history
    pub(crate) history: Vec<QueryHistoryEntry>,
    pub(crate) history_filter: String,

    // Table structure inspector
    pub(crate) inspected_table: Option<TableDetails>,
    pub(crate) loading_structure: bool,
    pub(crate) structure_error: Option<String>,

    // Entity-relationship diagram, in front of the consoles while it is visible
    pub(crate) diagram: Option<DiagramState>,

    // AI agents: the panel, the thread that reads and writes for it, and where applications are
    pub(crate) agents: AgentsState,
    /// Changes that agents propose, waiting for the user.
    pub(crate) agent_writes: AgentWrites,
    /// Receives them and runs the approved ones. The dialog only decides.
    write_desk: Option<WriteDesk>,
    agents_worker: Option<AgentsWorker>,
    find_agent_apps: FindApps,

    // New versions of the app: the dialog, and what works behind it
    pub(crate) updates: UpdatesState,
    updating: Option<Updates>,
    /// The last thing that the trial of the updates wrote down.
    #[cfg(feature = "update-trial")]
    trial: Option<String>,

    // «Acerca de DB Craft», and how its links are opened
    pub(crate) about: AboutState,
    browser: Browser,

    // Dialogs
    pub(crate) conn_form: ConnectionForm,
    pub(crate) confirmation: Option<Confirmation>,
    /// Questions that are over, to tell the next one from them.
    pub(crate) answered: u64,
    pub(crate) ssh_prompt: Option<SshPrompt>,
    pub(crate) discard_prompt: Option<DiscardPrompt>,
    pub(crate) parameter_prompt: Option<ParameterPrompt>,
    /// Last value given to each parameter. Never written to disk.
    pub(crate) parameter_memory: HashMap<String, ParameterEntry>,
    pub(crate) command_palette_open: bool,
    pub(crate) command_palette_query: String,
    pub(crate) command_palette_selected: usize,
    pub(crate) close_confirmed: bool,
    quit_gate: Option<Arc<QuitGate>>,
    held_input: HeldInput,

    // Appearance & layout, remembered between sessions
    pub(crate) theme_mode: ThemeMode,
    pub(crate) explorer_open: bool,
    pub(crate) editor_ratio: f32,
}

fn demo() -> ConnectionConfig {
    ConnectionConfig::sqlite_memory("SQLite Demo (:memory:)")
}

impl DbCraftApp {
    /// `store` is built in the composition root; if it failed the app still works, without
    /// remembering anything.
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        registry: DriverRegistry,
        store: Result<AppStore, StorageError>,
        pool: Arc<RowPool>,
    ) -> Self {
        theme::fonts::install_fonts(&cc.egui_ctx);
        let mut messages = MessageLog::default();

        let store = match store {
            Ok(store) => {
                if let Some(path) = store.db_path() {
                    messages.log(
                        Level::Info,
                        format!("Almacenamiento local listo: {}", path.display()),
                    );
                }
                Some(store)
            }
            Err(err) => {
                messages.notify(
                    Level::Warning,
                    format!(
                        "No se pudo abrir el almacenamiento local ({err}). \
                         Las conexiones, las consolas y el historial no se guardarán en \
                         esta sesión."
                    ),
                );
                None
            }
        };

        // Before reading the list: what can be put in order without the vault, already is.
        let mut vault = Vault::new(cc.egui_ctx.clone());
        let protection = store
            .as_ref()
            .and_then(|store| Protection::start(store, &mut vault));
        if let Some(store) = &store {
            if matches!(store.list_connections(), Ok(saved) if saved.is_empty()) {
                let _ = store.save_connection(&demo());
            }
        }
        let rows = store.as_ref().map(AppStore::saved_connections);
        let (mut saved_connections, versions) = match rows {
            Some(Ok(rows)) => {
                let versions = rows.iter().map(|(c, at)| (c.id, at.clone())).collect();
                (rows.into_iter().map(|(c, _)| c).collect(), versions)
            }
            Some(Err(err)) => {
                messages.notify(
                    Level::Error,
                    format!("No se pudieron leer las conexiones guardadas: {err}"),
                );
                (Vec::new(), HashMap::new())
            }
            None => (Vec::new(), HashMap::new()),
        };
        if saved_connections.is_empty() {
            saved_connections.push(demo());
        }
        let history = store
            .as_ref()
            .and_then(|s| s.list_history(None, 200).ok())
            .unwrap_or_default();

        let setting = |key: &str| {
            store
                .as_ref()
                .and_then(|s| s.get_setting(key).ok().flatten())
        };
        let theme_mode = match setting("theme").as_deref() {
            Some("light") => ThemeMode::Light,
            _ => ThemeMode::Dark,
        };
        let explorer_open = setting("explorer_open").as_deref() != Some("false");
        let editor_ratio = setting("editor_ratio")
            .and_then(|v| v.parse::<f32>().ok())
            .filter(|v| (0.15..=0.78).contains(v))
            .unwrap_or(0.40);
        let max_rows = setting("max_rows")
            .and_then(|v| v.parse().ok())
            .filter(|v| views::console_toolbar::ROW_LIMITS.contains(v))
            .unwrap_or(1_000);
        let completes_as_typed = setting(completion::AUTOMATIC).as_deref() != Some("false");
        let updates = UpdatesState {
            automatic: updates::is_automatic(setting(updates::AUTOMATIC).as_deref()),
            skipped: setting(updates::SKIPPED),
            ..UpdatesState::default()
        };
        theme::apply_theme(&cc.egui_ctx, theme_mode);
        let autosave = Autosave::start(store.as_ref(), &cc.egui_ctx, &mut messages);

        Self {
            ctx: cc.egui_ctx.clone(),
            worker: BackendWorker::start(cc.egui_ctx.clone(), registry.clone(), pool),
            registry,
            store,
            saved_connections,
            versions,
            deleted_here: HashSet::new(),
            active_connection: None,
            connecting: None,
            failed_connection: None,
            ssh_attempt: None,
            vault,
            vault_changes: BTreeMap::new(),
            protection,
            root_nodes: Vec::new(),
            children_cache: HashMap::new(),
            loading_nodes: HashSet::new(),
            loading_roots: false,
            explorer_filter: String::new(),
            tabs: vec![QueryTab::new(
                "Consola 1",
                theme::keys(&cc.egui_ctx, DEFAULT_SQL),
            )],
            active_tab_idx: 0,
            reveal_active_tab: false,
            focus_editor: false,
            reveal_cursor: false,
            find: FindBar::default(),
            completion: CompletionState::new(completes_as_typed),
            schema_watch: None,
            closed_tabs: Vec::new(),
            autosave,
            next_tab_number: 2,
            next_run_id: 1,
            max_rows,
            bottom_tab: BottomTab::Results,
            messages,
            history,
            history_filter: String::new(),
            inspected_table: None,
            loading_structure: false,
            structure_error: None,
            diagram: None,
            agents: AgentsState::default(),
            agent_writes: AgentWrites::default(),
            write_desk: None,
            agents_worker: None,
            // Nothing by default, so that no test can reach the real applications.
            find_agent_apps: Arc::new(|| AgentApps {
                paths: None,
                entry: None,
            }),
            updates,
            // Only `main` looks for new versions.
            updating: None,
            #[cfg(feature = "update-trial")]
            trial: None,
            about: AboutState::default(),
            // Only `main` opens the browser, so that no test can do it.
            browser: Arc::new(|_| Err(std::io::ErrorKind::Unsupported.into())),
            conn_form: ConnectionForm::default(),
            confirmation: None,
            answered: 0,
            ssh_prompt: None,
            discard_prompt: None,
            parameter_prompt: None,
            parameter_memory: HashMap::new(),
            command_palette_open: false,
            command_palette_query: String::new(),
            command_palette_selected: 0,
            close_confirmed: false,
            quit_gate: None,
            held_input: HeldInput::default(),
            theme_mode,
            explorer_open,
            editor_ratio,
        }
    }

    pub(crate) fn palette(&self) -> Palette {
        Palette::for_mode(self.theme_mode)
    }

    pub(crate) fn toggle_theme(&mut self, ctx: &egui::Context) {
        self.theme_mode.toggle();
        theme::apply_theme(ctx, self.theme_mode);
        let name = if self.theme_mode.is_dark() {
            "dark"
        } else {
            "light"
        };
        self.remember("theme", name);
    }

    pub(crate) fn toggle_explorer(&mut self) {
        if self.agents.open {
            // It was hidden behind the other panel.
            self.toggle_agents();
            self.explorer_open = true;
        } else {
            self.explorer_open = !self.explorer_open;
        }
        self.remember("explorer_open", &self.explorer_open.to_string());
    }

    /// Persists a preference, and says whether it could. For most of them, failing is not worth
    /// interrupting the user.
    pub(crate) fn remember(&self, key: &str, value: &str) -> bool {
        match self.store.as_ref().map(|s| s.set_setting(key, value)) {
            Some(Ok(())) => true,
            Some(Err(err)) => {
                tracing::warn!("no se pudo guardar la preferencia '{key}': {err}");
                false
            }
            None => false,
        }
    }

    pub(crate) fn open_command_palette(&mut self) {
        self.command_palette_open = true;
        self.command_palette_query.clear();
        self.command_palette_selected = 0;
        self.load_missing_roots();
    }

    /// True while a dialog owns the keyboard.
    pub(crate) fn dialog_open(&self) -> bool {
        self.question_open()
            || self.agents.detail.is_some()
            || self.about.open
            || self.parameter_prompt.is_some()
            || self.conn_form.open
            || self.command_palette_open
    }

    /// True while something waits to be accepted or refused.
    fn question_open(&self) -> bool {
        let diagram = self.diagram.as_ref();
        let tab = self.tabs.get(self.active_tab_idx);
        self.confirmation.is_some()
            || self.ssh_prompt.is_some()
            || self.agent_writes.dialog.is_some()
            || self.discard_prompt.is_some()
            || self.updates.open
            || diagram.is_some_and(|d| d.refresh_prompt.is_some())
            || tab.is_some_and(|t| t.show_diff_modal)
    }

    pub(crate) fn active_engine(&self) -> EngineKind {
        self.active_connection
            .as_ref()
            .map_or(EngineKind::Sqlite, |c| c.config.engine)
    }

    pub(crate) fn active_identifier_quote(&self) -> char {
        self.registry
            .capabilities(self.active_engine())
            .map_or('"', |cap| cap.identifier_quote)
    }

    pub(crate) fn active_env_color(&self) -> Option<egui::Color32> {
        self.active_connection
            .as_ref()
            .and_then(|c| Palette::env_tag_color(c.config.color_tag.as_deref()))
    }
}

impl eframe::App for DbCraftApp {
    fn raw_input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        // While hidden nobody uses it: it is kept, and comes back whole once there is a frame.
        // Seen twice, a new press would pass for one that is held.
        if input.viewport().visible().unwrap_or(true) {
            self.filter_held_input(ctx, input);
        }
    }

    /// Shows for an instant where nothing is drawn yet.
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        visuals.panel_fill.to_normalized_gamma_f32()
    }

    /// What does not depend on being seen. It is also called while the window is minimized or
    /// covered, when `ui` is not.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.attend_quit();
        self.process_events(ctx);
        self.process_console_events();
        self.process_agent_events();
        self.attend_updates();
        #[cfg(feature = "update-trial")]
        self.attend_trial(ctx);
        self.process_write_events();
        self.call_for_attention(ctx);
        self.close_when_saved();
        self.guard_window_close(ctx);
        self.autosave_consoles();
        self.update_quit();
    }

    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = &root.ctx().clone();
        self.attend_quit();
        window::handle_resize_borders(ctx);
        views::diagram::handle_shortcuts(self, ctx);
        self.handle_shortcuts(ctx);

        views::toolbar::render_top_bar(self, root);
        views::status_bar::render_status_bar(self, root);
        views::tool_stripe::render_tool_stripe(self, root);
        if self.agents.open {
            views::agents::render_agents_panel(self, root);
        } else if self.explorer_open {
            views::explorer::render_explorer_panel(self, root);
        }
        views::workspace::render_workspace_panel(self, root);
        self.run_completion(ctx);
        // A question hides whatever dialog was open, which would also hear its keys.
        if self.confirmation.is_none() && self.ssh_prompt.is_none() {
            views::connection_modal::render_connection_modal(self, ctx);
            views::diff_modal::render_diff_modal(self, ctx);
            views::command_palette::render_command_palette(self, ctx);
            views::parameter_dialog::render_parameter_dialog(self, ctx);
            views::diagram::render_refresh_dialog(self, ctx);
            views::discard_dialog::render_discard_dialog(self, ctx);
            views::updates::render_updates_dialog(self, ctx);
            views::about::render_about_dialog(self, ctx);
        }
        if self.confirmation.is_none() {
            views::ssh_dialog::render_ssh_dialog(self, ctx);
        }
        if self.confirmation.is_none() && self.ssh_prompt.is_none() {
            views::write_dialog::render_write_dialog(self, ctx);
        }
        self.send_write_decisions();
        views::agents::render_call_dialog(self, ctx);
        views::confirm_dialog::render_confirm_dialog(self, ctx);
        let notice = views::write_notice::render_write_notice(self, ctx);
        views::toasts::render_toasts(self, ctx, notice);
        // What was written in this frame. There may not be another one.
        self.autosave_consoles();
        self.update_quit();
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // First of all, so that a change that is running is undone right away.
        if let Some(desk) = self.write_desk.take() {
            desk.finish();
        }
        self.finish_update();
        if let Some(worker) = self.agents_worker.take() {
            worker.finish();
        }
        self.finish_vault_changes();
        self.save_consoles_and_finish();
        // After everything that this process holds has been let go.
        if let Some(problem) = self.start_again() {
            tracing::error!("{problem}");
            #[cfg(feature = "update-trial")]
            if dbcraft_update::trial::is_on() {
                dbcraft_update::trial::tell(&format!("not opened again: {problem}"));
                return;
            }
            // There is no window left where it could be told.
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Error)
                .set_title("DB Craft")
                .set_description(problem)
                .show();
        }
    }
}
