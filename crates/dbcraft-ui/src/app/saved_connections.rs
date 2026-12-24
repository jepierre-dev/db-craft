//! The list of connections of this window, next to the ones that other windows save.

use std::collections::HashMap;

use dbcraft_core::services::MigrationGuard;
use dbcraft_core::ConnectionConfig;

use crate::app::DbCraftApp;
use crate::state::Level;

impl DbCraftApp {
    /// Brings what other windows have saved. What could not be saved in this one stays.
    pub(super) fn refresh_connections(&mut self) {
        let Some(Ok(rows)) = self.store.as_ref().map(|s| s.saved_connections()) else {
            return;
        };
        let now: HashMap<_, _> = rows.iter().map(|(c, v)| (c.id, v.clone())).collect();
        let before = std::mem::replace(&mut self.versions, now);
        let now = &self.versions;
        self.saved_connections.retain(|c| {
            let is_deleted = before.contains_key(&c.id) && !now.contains_key(&c.id);
            if is_deleted {
                let text = format!("Otra ventana de DB Craft ha eliminado «{}».", c.name);
                self.messages.notify(Level::Warning, text);
            }
            !is_deleted
        });
        for (row, version) in rows {
            if before.get(&row.id) == Some(&version) {
                continue;
            }
            // It may have been marked as production there.
            MigrationGuard::connection_saved(&row);
            match self.saved_connections.iter_mut().find(|c| c.id == row.id) {
                Some(shown) => *shown = row,
                None => self.saved_connections.push(row),
            }
        }
    }

    /// The connection as it is now. `None` if another window has deleted it.
    pub(super) fn latest(&mut self, shown: &ConnectionConfig) -> Option<ConnectionConfig> {
        let was_saved = self.versions.contains_key(&shown.id);
        self.refresh_connections();
        let mut saved = self.saved_connections.iter();
        match saved.find(|c| c.id == shown.id) {
            Some(now) => Some(now.clone()),
            None => (!was_saved).then(|| shown.clone()),
        }
    }

    pub(crate) fn edit_connection(&mut self, shown: &ConnectionConfig) {
        let Some(config) = self.latest(shown) else {
            return;
        };
        self.conn_form.open_edit(&config);
        let version = self.versions.get(&config.id).cloned();
        self.conn_form.read = version.map(|version| (config, version));
    }

    /// If another window has changed what is being edited, it says so and the form catches up.
    pub(crate) fn form_is_up_to_date(&mut self) -> bool {
        let Some(id) = self.conn_form.editing_id else {
            return true;
        };
        self.refresh_connections();
        let version = self.versions.get(&id);
        if self.conn_form.read_version() == version {
            return true;
        }
        let config = self.saved_connections.iter().find(|c| c.id == id);
        let now = config.cloned().zip(version.cloned());
        let text = match now {
            Some(_) => {
                "Otra ventana de DB Craft ha cambiado esta conexión, y no se ha guardado nada. \
                 Aquí sigue lo que has escrito; lo demás está como en la otra ventana. Revisa el \
                 servidor y la contraseña antes de volver a intentarlo."
            }
            None => {
                "Otra ventana de DB Craft ha eliminado esta conexión. Si la guardas se creará de \
                 nuevo, y tendrás que escribir su contraseña."
            }
        };
        self.conn_form.catch_up(now);
        self.conn_form.test_status = Some(Err(text.to_string()));
        false
    }

    /// `false` if there is something to review in the form first.
    pub(crate) fn save_form(&mut self, config: &ConnectionConfig) -> bool {
        let read = self.conn_form.read_version().cloned();
        let is_saved = self.save_connection_over(config, read.as_ref());
        if !is_saved {
            self.form_is_up_to_date();
        }
        is_saved
    }
}
