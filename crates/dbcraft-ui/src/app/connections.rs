use dbcraft_core::services::MigrationGuard;
use dbcraft_core::{ConnectionConfig, ObjectKind, ObjectPath};
use dbcraft_storage::SavedAt;
use uuid::Uuid;

use crate::app::vault_changes::Saving;
use crate::app::DbCraftApp;
use crate::runtime::vault::Details;
use crate::runtime::{Attempt, UiCommand};
use crate::state::{
    BottomTab, Confirmation, ConfirmedAction, Connecting, ConnectingStep, ConnectionForm, Level,
    QueryTab, SshAttempt,
};

/// Schemas loaded ahead of time so search and filter find tables without expanding anything.
const MAX_PRELOADED_ROOTS: usize = 40;
/// Each table costs a query to the server, so a huge schema is only searched by table name.
const MAX_TABLES_LOADED_BY_FILTER: usize = 80;

impl DbCraftApp {
    pub(crate) fn is_active(&self, id: Uuid) -> bool {
        self.active_connection
            .as_ref()
            .is_some_and(|c| c.config.id == id)
    }

    /// Saves a connection and updates every place that shows it.
    pub(crate) fn save_connection_entry(&mut self, cfg: &ConnectionConfig) {
        let read = self.versions.get(&cfg.id).cloned();
        self.save_connection_over(cfg, read, None);
    }

    /// `read` is what `cfg` was made from: nothing is saved over what another window did later.
    /// Returns `false` if it is already known that it could not be saved.
    pub(super) fn save_connection_over(
        &mut self,
        cfg: &ConnectionConfig,
        read: Option<SavedAt>,
        form: Option<Box<ConnectionForm>>,
    ) -> bool {
        if let Some(why) = self.why_unusable(cfg.id, &cfg.name) {
            let text = format!("{why} No se guardó el cambio.");
            self.messages.notify(Level::Warning, text.as_str());
            self.review_form(cfg.id, form, false, text);
            return false;
        }
        // Without waiting for the vault, so that sessions already open obey a new restriction.
        MigrationGuard::connection_saved(cfg);
        let mut public = cfg.clone();
        public.forget_secrets();
        let saved = self.saved_connections.iter().find(|c| c.id == public.id);
        // While connected, what is known is from the session that is open.
        if let Some(before) = saved.filter(|c| !self.is_active(c.id)).cloned() {
            self.forget_schema_if_moved(&before, &public);
        }
        let mut shown = self.saved_connections.iter_mut();
        match shown.find(|c| c.id == public.id) {
            Some(existing) => *existing = public,
            None => self.saved_connections.push(public),
        }
        // The last, because if it fails right now the list has to show what is saved.
        let saving = Saving {
            config: Box::new(cfg.clone()),
            form,
            failure: format!("No se pudo guardar «{}»", cfg.name),
            level: Level::Error,
        };
        self.store_connection(saving, read)
    }

    /// Once it is saved. A session already open goes on as it was opened.
    pub(super) fn update_active(&mut self, cfg: &ConnectionConfig) {
        let active = self.active_connection.as_mut();
        let Some(active) = active.filter(|a| a.config.id == cfg.id) else {
            return;
        };
        active.config.name = cfg.name.clone();
        active.config.group = cfg.group.clone();
        active.config.color_tag = cfg.color_tag.clone();
        // The rest describes the session already open. Showing "solo lectura" over a session that
        // can still write would be worse than waiting for a reconnection.
        let needs_reconnect = cfg.password.is_some()
            || cfg.ssh_secret.is_some()
            || active.config.read_only != cfg.read_only
            || !active.config.connects_like(cfg);
        if needs_reconnect {
            let text = format!("Vuelve a conectar «{}» para usar los cambios.", cfg.name);
            self.messages.notify(Level::Warning, text);
        }
    }

    pub(crate) fn duplicate_connection(&mut self, cfg: &ConnectionConfig) {
        let Some(cfg) = self.latest(cfg) else {
            return;
        };
        let mut copy = cfg.clone();
        copy.id = Uuid::new_v4();
        copy.name = format!("{} (copia)", cfg.name);
        copy.forget_secrets();
        self.save_connection_entry(&copy);
        self.edit_connection(&copy);
    }

    pub(crate) fn request_delete_connection(&mut self, id: Uuid) {
        self.refresh_connections();
        let Some(cfg) = self.saved_connections.iter().find(|c| c.id == id) else {
            return;
        };
        let mut reasons = vec![
            match cfg.ssh {
                Some(_) => {
                    "Se borrarán su configuración y sus contraseñas del llavero, incluida la \
                            del túnel SSH."
                }
                None => "Se borrará su configuración y la contraseña guardada en el llavero.",
            }
            .to_string(),
            "La base de datos no se toca.".to_string(),
        ];
        if self.is_active(id) {
            reasons.push("Se cerrará la conexión actual.".to_string());
            reasons.extend(self.unsaved_work());
        }
        self.confirmation = Some(Confirmation {
            title: format!("¿Eliminar la conexión «{}»?", cfg.name),
            reasons,
            sql: None,
            accept_label: "Eliminar conexión",
            action: ConfirmedAction::DeleteConnection(id),
        });
    }

    /// Connects, asking first when the current connection has work that would be lost.
    pub(crate) fn connect_to_saved(&mut self, cfg: ConnectionConfig) {
        if self.connecting.is_some() {
            return;
        }
        let reasons = self.unsaved_work();
        if reasons.is_empty() {
            self.connect_now(cfg);
            return;
        }
        self.confirmation = Some(Confirmation {
            title: format!("¿Cambiar a «{}»?", cfg.name),
            reasons,
            sql: None,
            accept_label: "Cambiar de conexión",
            action: ConfirmedAction::Connect(Box::new(cfg)),
        });
    }

    pub(super) fn connect_now(&mut self, cfg: ConnectionConfig) {
        self.start_connecting(cfg, false);
    }

    /// `remember` keeps the SSH passphrase of `cfg` once the connection works.
    pub(super) fn start_connecting(&mut self, mut cfg: ConnectionConfig, remember: bool) {
        if self.warn_if_unusable(cfg.id, &cfg.name) {
            return;
        }
        self.failed_connection = None;
        let Some(mut latest) = self.latest(&cfg) else {
            return;
        };
        if latest.connects_like(&cfg) {
            latest.password = cfg.password;
            latest.ssh_secret = cfg.ssh_secret;
        } else {
            let text = format!(
                "Otra ventana de DB Craft ha cambiado «{}»: se conecta con los datos de ahora.",
                latest.name
            );
            self.messages.notify(Level::Warning, text);
        }
        cfg = latest;
        let (id, name) = (cfg.id, cfg.name.clone());
        match self.read_secrets(&mut cfg, Details::Saved) {
            Some(read) => {
                let step = ConnectingStep::ReadingVault {
                    read,
                    config: Box::new(cfg),
                    remember,
                };
                self.connecting = Some(Connecting { id, name, step });
            }
            None => self.open_connection(cfg, remember),
        }
    }

    /// With the secrets already in `config`.
    pub(super) fn open_connection(&mut self, config: ConnectionConfig, remember: bool) {
        let attempt = Attempt::default();
        self.connecting = Some(Connecting {
            id: config.id,
            name: config.name.clone(),
            step: ConnectingStep::Opening(attempt.clone()),
        });
        self.ssh_attempt = config.ssh.is_some().then(|| SshAttempt {
            config: config.clone(),
            remember,
        });
        self.worker.send(UiCommand::Connect { config, attempt });
    }

    /// The connection in use, if there is one, goes on.
    pub(crate) fn cancel_connecting(&mut self) {
        // When it is too late, the answer is about to come.
        let given_up = self.connecting.take_if(|c| match &c.step {
            ConnectingStep::ReadingVault { .. } => true,
            ConnectingStep::Opening(attempt) => attempt.give_up(),
        });
        if let Some(connecting) = given_up {
            self.ssh_attempt = None;
            let text = format!("Se canceló la conexión a «{}».", connecting.name);
            self.messages.log(Level::Info, text);
        }
    }

    pub(crate) fn request_disconnect(&mut self) {
        let reasons = self.unsaved_work();
        if reasons.is_empty() {
            self.disconnect_now();
            return;
        }
        self.confirmation = Some(Confirmation {
            title: "¿Desconectar?".to_string(),
            reasons,
            sql: None,
            accept_label: "Desconectar",
            action: ConfirmedAction::Disconnect,
        });
    }

    pub(super) fn disconnect_now(&mut self) {
        self.worker.send(UiCommand::Disconnect);
    }

    pub(super) fn reset_explorer(&mut self) {
        self.abandon_diagram_read();
        self.root_nodes.clear();
        self.children_cache.clear();
        self.loading_nodes.clear();
        self.inspected_table = None;
        self.loading_structure = false;
        self.structure_error = None;
    }

    pub(crate) fn refresh_schema(&mut self) {
        let Some(active) = &self.active_connection else {
            return;
        };
        let epoch = active.epoch;
        self.loading_roots = true;
        self.worker.send(UiCommand::LoadChildren {
            epoch,
            parent: None,
        });
        // What is already visible stays on screen until its replacement arrives.
        for parent in self.children_cache.keys() {
            self.worker.send(UiCommand::LoadChildren {
                epoch,
                parent: Some(parent.clone()),
            });
        }
        self.refresh_completion_schema();
    }

    pub(crate) fn load_children(&mut self, parent: ObjectPath) {
        let Some(active) = &self.active_connection else {
            return;
        };
        if self.loading_nodes.insert(parent.clone()) {
            self.worker.send(UiCommand::LoadChildren {
                epoch: active.epoch,
                parent: Some(parent),
            });
        }
    }

    /// Loads what the explorer filter needs to look at: the tables and, unless there are too
    /// many of them, their columns.
    pub(crate) fn load_for_filter(&mut self) {
        self.load_missing_roots();
        if self.explorer_filter.trim().chars().count() < 2 {
            return;
        }
        let tables: Vec<ObjectPath> = self
            .children_cache
            .values()
            .flatten()
            .filter(|n| n.has_children)
            .map(|n| n.path.clone())
            .collect();
        if tables.len() > MAX_TABLES_LOADED_BY_FILTER {
            return;
        }
        for path in tables {
            if !self.children_cache.contains_key(&path) {
                self.load_children(path);
            }
        }
    }

    /// Loads the schemas not visited yet, so their tables can be found by name.
    pub(crate) fn load_missing_roots(&mut self) {
        let missing: Vec<ObjectPath> = self
            .root_nodes
            .iter()
            .take(MAX_PRELOADED_ROOTS)
            .filter(|n| {
                matches!(n.path.kind, ObjectKind::Database | ObjectKind::Schema)
                    && !self.children_cache.contains_key(&n.path)
            })
            .map(|n| n.path.clone())
            .collect();
        for path in missing {
            self.load_children(path);
        }
    }

    pub(crate) fn inspect_table(&mut self, path: ObjectPath) {
        let Some(active) = &self.active_connection else {
            return;
        };
        self.loading_structure = true;
        self.structure_error = None;
        self.bottom_tab = BottomTab::Structure;
        self.worker.send(UiCommand::LoadTableDetails {
            epoch: active.epoch,
            path,
        });
        self.show_consoles();
    }

    fn unsaved_work(&self) -> Vec<String> {
        let tabs = self.tabs.iter().flat_map(QueryTab::unsaved_work);
        tabs.chain(self.design_without_connection()).collect()
    }
}
