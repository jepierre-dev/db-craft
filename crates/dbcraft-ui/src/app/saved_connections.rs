//! The list of connections of this window, next to the ones that other windows save.

use std::collections::HashMap;

use dbcraft_core::services::MigrationGuard;
use dbcraft_core::ConnectionConfig;
use uuid::Uuid;

use crate::app::DbCraftApp;
use crate::state::{ConnectionForm, Level};

impl DbCraftApp {
    /// Brings what other windows have saved. What could not be saved in this one stays, and so
    /// does what is still waiting for the vault.
    pub(super) fn refresh_connections(&mut self) {
        let Some(Ok(rows)) = self.store.as_ref().map(|s| s.saved_connections()) else {
            return;
        };
        let now: HashMap<_, _> = rows.iter().map(|(c, at)| (c.id, at.clone())).collect();
        for shown in self.saved_connections.clone() {
            let was_saved = self.versions.contains_key(&shown.id);
            if was_saved && !now.contains_key(&shown.id) && !self.waits_for_vault(shown.id) {
                let text = format!("Otra ventana de DB Craft ha eliminado «{}».", shown.name);
                self.messages.notify(Level::Warning, text);
                self.versions.remove(&shown.id);
                self.saved_connections.retain(|c| c.id != shown.id);
            }
        }
        for (row, at) in rows {
            if self.versions.get(&row.id) != Some(&at) && !self.waits_for_vault(row.id) {
                self.versions.insert(row.id, at);
                self.show_row(row);
            }
        }
    }

    fn show_row(&mut self, row: ConnectionConfig) {
        // It may have been marked as production in another window.
        MigrationGuard::connection_saved(&row);
        let active = self.active_connection.as_mut();
        if let Some(active) = active.filter(|a| a.config.id == row.id) {
            active.config.name.clone_from(&row.name);
            active.config.group.clone_from(&row.group);
            active.config.color_tag.clone_from(&row.color_tag);
        }
        match self.saved_connections.iter().position(|c| c.id == row.id) {
            Some(i) => {
                let before = std::mem::replace(&mut self.saved_connections[i], row.clone());
                if !self.is_active(row.id) {
                    self.forget_schema_if_moved(&before, &row);
                }
            }
            None => self.saved_connections.push(row),
        }
    }

    /// Without what could not be saved. One that was never saved stays, to try again.
    pub(super) fn show_as_saved(&mut self, id: Uuid) {
        self.refresh_connections();
        let saved = self.store.as_ref().map(|s| s.saved_connections());
        let mut rows = saved.and_then(Result::ok).into_iter().flatten();
        if let Some((row, at)) = rows.find(|(c, _)| c.id == id) {
            self.versions.insert(id, at);
            self.show_row(row);
        }
    }

    /// The connection as it is now. `None` if another window has deleted it.
    pub(super) fn latest(&mut self, shown: &ConnectionConfig) -> Option<ConnectionConfig> {
        if self.waits_for_vault(shown.id) {
            return Some(shown.clone());
        }
        let was_saved = self.versions.contains_key(&shown.id);
        self.refresh_connections();
        let mut saved = self.saved_connections.iter();
        match saved.find(|c| c.id == shown.id) {
            Some(now) => Some(now.clone()),
            None => (!was_saved).then(|| shown.clone()),
        }
    }

    pub(crate) fn edit_connection(&mut self, shown: &ConnectionConfig) {
        if self.is_being_deleted(shown.id) {
            self.warn_if_unusable(shown.id, &shown.name);
            return;
        }
        let Some(config) = self.latest(shown) else {
            return;
        };
        self.conn_form.open_edit(&config);
        self.point_form_to_failure(&config);
        let version = self.versions.get(&config.id).cloned();
        self.conn_form.read = version.map(|version| (config, version));
    }

    /// If another window has changed what is being edited, it says so and the form catches up.
    pub(crate) fn form_is_up_to_date(&mut self) -> bool {
        let Some(id) = self.conn_form.editing_id else {
            return true;
        };
        // What is waiting is of this window, and the form was filled with it.
        if self.waits_for_vault(id) {
            return true;
        }
        self.refresh_connections();
        if self.conn_form.read_version() == self.versions.get(&id) {
            return true;
        }
        self.catch_up_form(id, String::new());
        false
    }

    /// `false` if it is already known that it was not saved. The form is still there then.
    pub(crate) fn save_form(&mut self, config: &ConnectionConfig) -> bool {
        let form = Box::new(std::mem::take(&mut self.conn_form));
        let read = form.read_version().cloned();
        self.save_connection_over(config, read, Some(form))
    }

    /// After something could not be saved: what was typed comes back, next to what is saved now.
    /// If the user is already editing another connection, that goes first.
    pub(super) fn review_form(
        &mut self,
        id: Uuid,
        form: Option<Box<ConnectionForm>>,
        is_conflict: bool,
        text: String,
    ) {
        if let Some(form) = form.filter(|_| !self.conn_form.open) {
            self.conn_form = *form;
            // Now the list has it, although it was never saved.
            self.conn_form.editing_id = Some(id);
        }
        if self.conn_form.open && self.conn_form.editing_id == Some(id) {
            self.catch_up_form(id, if is_conflict { String::new() } else { text });
        }
    }

    /// Without a `text`, it says who has changed or deleted it.
    fn catch_up_form(&mut self, id: Uuid, mut text: String) {
        let config = self.saved_connections.iter().find(|c| c.id == id);
        let now = config.cloned().zip(self.versions.get(&id).cloned());
        if text.is_empty() {
            text = match now {
                Some(_) => {
                    "Otra ventana de DB Craft ha cambiado esta conexión, y no se ha guardado \
                     nada. Aquí sigue lo que has escrito; lo demás está como en la otra ventana. \
                     Revisa el servidor y las contraseñas antes de volver a intentarlo."
                }
                None if self.deleted_here.contains(&id) => {
                    "Has eliminado esta conexión. Si la guardas se creará de nuevo, y tendrás que \
                     escribir sus contraseñas."
                }
                None => {
                    "Otra ventana de DB Craft ha eliminado esta conexión. Si la guardas se creará \
                     de nuevo, y tendrás que escribir sus contraseñas."
                }
            }
            .to_string();
        }
        self.conn_form.catch_up(now);
        self.conn_form.test_status = Some(Err(text));
    }
}
