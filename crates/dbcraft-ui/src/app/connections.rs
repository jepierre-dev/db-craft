use dbcraft_core::{ConnectionConfig, ObjectKind, ObjectPath};
use dbcraft_storage::{ConnectionVersion, StorageError};
use uuid::Uuid;

use crate::app::DbCraftApp;
use crate::runtime::UiCommand;
use crate::state::{BottomTab, Confirmation, ConfirmedAction, Level, QueryTab};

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
        self.save_connection_over(cfg, read.as_ref());
    }

    /// Nothing changes, and it returns `false`, if another window has saved the connection after
    /// `read`, which is what `cfg` was made from.
    pub(super) fn save_connection_over(
        &mut self,
        cfg: &ConnectionConfig,
        read: Option<&ConnectionVersion>,
    ) -> bool {
        let store = self.store.as_ref();
        match store.map(|s| s.save_connection_over(cfg, read)) {
            Some(Err(StorageError::ConnectionChanged)) => {
                self.refresh_connections();
                return false;
            }
            Some(Err(err)) => self.messages.notify(
                Level::Error,
                format!("No se pudo guardar «{}»: {err}", cfg.name),
            ),
            _ => {}
        }
        let mut public = cfg.clone();
        public.password = None;

        if let Some(active) = self.active_connection.as_mut() {
            if active.config.id == public.id {
                active.config.name = public.name.clone();
                active.config.group = public.group.clone();
                active.config.color_tag = public.color_tag.clone();
                // The rest describes the session already open. Showing "solo lectura" over a
                // session that can still write would be worse than waiting for a reconnection.
                let needs_reconnect = cfg.password.is_some()
                    || active.config.read_only != public.read_only
                    || active.config.host != public.host
                    || active.config.port != public.port
                    || active.config.database != public.database
                    || active.config.username != public.username
                    || active.config.url != public.url;
                if needs_reconnect {
                    self.messages.notify(
                        Level::Warning,
                        format!("Vuelve a conectar «{}» para usar los cambios.", public.name),
                    );
                }
            }
        }

        match self
            .saved_connections
            .iter_mut()
            .find(|c| c.id == public.id)
        {
            Some(existing) => *existing = public,
            None => self.saved_connections.push(public),
        }
        // To know the version that has just been saved.
        self.refresh_connections();
        true
    }

    pub(crate) fn duplicate_connection(&mut self, cfg: &ConnectionConfig) {
        let Some(cfg) = self.latest(cfg) else {
            return;
        };
        let mut copy = cfg.clone();
        copy.id = Uuid::new_v4();
        copy.name = format!("{} (copia)", cfg.name);
        copy.password = None;
        self.save_connection_entry(&copy);
        self.edit_connection(&copy);
    }

    /// The rest of the connection may have changed in another window, so it is left alone.
    pub(crate) fn move_connection_to_group(&mut self, id: Uuid, group: Option<String>) {
        let is_saved = self.versions.contains_key(&id);
        if let (Some(store), true) = (&self.store, is_saved) {
            if let Err(err) = store.move_connection_to_group(id, group.as_deref()) {
                let text = format!("No se pudo mover la conexión de grupo: {err}");
                self.messages.notify(Level::Error, text);
                return;
            }
            self.refresh_connections();
        }
        if let Some(cfg) = self.saved_connections.iter_mut().find(|c| c.id == id) {
            cfg.group.clone_from(&group);
        }
        let active = self.active_connection.as_mut();
        if let Some(active) = active.filter(|a| a.config.id == id) {
            active.config.group = group;
        }
    }

    pub(crate) fn request_delete_connection(&mut self, id: Uuid) {
        self.refresh_connections();
        let Some(cfg) = self.saved_connections.iter().find(|c| c.id == id) else {
            return;
        };
        let mut reasons = vec![
            "Se borrará su configuración y la contraseña guardada en el llavero.".to_string(),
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

    pub(super) fn delete_connection_now(&mut self, id: Uuid) {
        let read = self.versions.get(&id);
        let store = self.store.as_ref();
        match store.map(|s| s.delete_connection_over(id, read)) {
            Some(Err(StorageError::ConnectionChanged)) => {
                self.refresh_connections();
                self.messages.notify(
                    Level::Warning,
                    "Otra ventana de DB Craft ha cambiado la conexión, y no se ha eliminado. \
                     Revísala y vuelve a intentarlo.",
                );
                return;
            }
            Some(Err(err)) => {
                self.messages.notify(
                    Level::Error,
                    format!("No se pudo eliminar la conexión: {err}"),
                );
                return;
            }
            _ => {}
        }
        self.versions.remove(&id);
        if self.is_active(id) {
            self.disconnect_now();
        }
        self.saved_connections.retain(|c| c.id != id);
        self.failed_connection.take_if(|(c, _)| c.id == id);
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
        self.failed_connection = None;
        let Some(mut latest) = self.latest(&cfg) else {
            return;
        };
        if latest.connects_like(&cfg) {
            latest.password = cfg.password;
        } else {
            let text = format!(
                "Otra ventana de DB Craft ha cambiado «{}»: se conecta con los datos de ahora.",
                latest.name
            );
            self.messages.notify(Level::Warning, text);
        }
        let read = self.versions.get(&latest.id).cloned();
        if let Some(config) = self.with_stored_password(latest, read.as_ref()) {
            self.connecting = Some(config.name.clone());
            self.worker.send(UiCommand::Connect { config });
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

    /// Adds the password kept in the OS vault, unless a new one was typed. `None` if it may belong
    /// to another server, because another window has just changed the connection.
    pub(crate) fn with_stored_password(
        &mut self,
        cfg: ConnectionConfig,
        read: Option<&ConnectionVersion>,
    ) -> Option<ConnectionConfig> {
        let store = self.store.as_ref();
        match store.map(|s| s.resolve_version(&cfg, read)) {
            Some(Ok(resolved)) => Some(resolved),
            Some(Err(err @ StorageError::Secret(_))) => {
                self.messages.notify(
                    Level::Warning,
                    format!("No se pudo leer la contraseña del llavero: {err}"),
                );
                Some(cfg)
            }
            Some(Err(err)) => {
                let text = format!(
                    "No se conectó a «{}»: {err}. Vuelve a intentarlo.",
                    cfg.name
                );
                self.messages.notify(Level::Error, text);
                None
            }
            None => Some(cfg),
        }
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
        self.loading_roots = true;
        self.worker.send(UiCommand::LoadChildren {
            epoch: active.epoch,
            parent: None,
        });
        // What is already visible stays on screen until its replacement arrives.
        for parent in self.children_cache.keys() {
            self.worker.send(UiCommand::LoadChildren {
                epoch: active.epoch,
                parent: Some(parent.clone()),
            });
        }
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
        self.tabs.iter().flat_map(QueryTab::unsaved_work).collect()
    }
}
