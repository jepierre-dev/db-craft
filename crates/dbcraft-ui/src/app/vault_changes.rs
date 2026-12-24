//! Saving, moving to a group and deleting connections, which may have to wait for the vault.

use dbcraft_core::ConnectionConfig;
use dbcraft_storage::{AppStore, SavedAt};
use uuid::Uuid;

use crate::app::DbCraftApp;
use crate::runtime::vault::VaultFailure;
use crate::runtime::vault_chain::{Chain, Done};
use crate::state::{ConnectionForm, Level};

/// A connection to save, and what to do if it fails.
pub(super) struct Saving {
    pub config: Box<ConnectionConfig>,
    /// Where it comes from, with everything that was typed: it opens again if it fails.
    pub form: Option<Box<ConnectionForm>>,
    /// What to say before the reason.
    pub failure: String,
    pub level: Level,
}

/// Change waiting for the vault.
pub(super) enum VaultChange {
    Save(Saving),
    Group(Uuid, Option<String>),
    Delete(Uuid),
}

impl VaultChange {
    pub(super) fn connection(&self) -> Uuid {
        match self {
            Self::Save(saving) => saving.config.id,
            Self::Group(id, _) | Self::Delete(id) => *id,
        }
    }
}

impl DbCraftApp {
    /// Saves it over what was `read`. `false` if it could not be, as far as it is known yet.
    pub(super) fn store_connection(&mut self, saving: Saving, read: Option<SavedAt>) -> bool {
        let id = saving.config.id;
        let chain = self.chain(id, read.clone());
        // Behind another change of the same connection, or it would be undone by it.
        let waits = self.waits_for_vault(id);
        let Some(store) = &self.store else {
            self.update_active(&saving.config);
            return true;
        };
        let Some(source) = store.source() else {
            let saved = chain.save(store, &saving.config);
            return self.finish_saving(saving, saved.map_err(Into::into));
        };
        if !waits {
            match store.save_without_vault(&saving.config, read.as_ref()) {
                Ok(None) => {}
                Ok(Some(saved)) => return self.finish_saving(saving, Ok(Done::Saved(saved))),
                Err(err) => return self.finish_saving(saving, Err(err.into())),
            }
        }
        let (config, over) = (saving.config.clone(), chain.clone());
        let save = move |store: &AppStore| over.save(store, &config);
        let request = self.vault.change(id, source, save);
        self.vault_changes
            .insert(request, (VaultChange::Save(saving), chain));
        true
    }

    pub(super) fn finish_saving(
        &mut self,
        saving: Saving,
        saved: Result<Done, VaultFailure>,
    ) -> bool {
        let (id, name) = (saving.config.id, saving.config.name.clone());
        let saved = match saved {
            Ok(Done::Saved(saved)) => saved,
            Ok(_) => return true,
            Err(err) => {
                let text = format!("{}: {}.", saving.failure, err.text);
                self.messages.notify(saving.level, text.as_str());
                // Another change on its way says what comes next.
                if !self.waits_for_vault(id) {
                    self.show_as_saved(id);
                }
                let form = saving.form.and_then(|form| self.hand_over(id, form));
                self.review_form(id, form, err.is_conflict, text);
                return false;
            }
        };
        self.update_active(&saving.config);
        self.deleted_here.remove(&id);
        let read = self.versions.insert(id, saved.at.clone());
        // Opened while this was waiting, with these same details.
        let form = &mut self.conn_form;
        if form.editing_id == Some(id) && form.read_version() == read.as_ref() {
            let mut shown = *saving.config;
            shown.forget_secrets();
            form.read = Some((shown, saved.at));
        }
        if saved.forgot_secrets {
            let text = format!(
                "«{name}» se guardó sin contraseñas. La vez anterior no terminó de guardarse y no \
                 se sabía de qué servidor eran las del llavero, así que se han borrado. Si las \
                 necesita, escríbelas de nuevo."
            );
            self.messages.notify(Level::Warning, text);
        }
        if saved.has_leftovers {
            let text = format!(
                "«{name}» se guardó, pero una contraseña que ya no usa sigue en el llavero. Se \
                 borrará la próxima vez que abras DB Craft."
            );
            self.messages.notify(Level::Warning, text);
        }
        true
    }

    /// What was typed in a form that could not be saved goes on to the last one of the same
    /// connection. Returns it if there is no other.
    fn hand_over(&mut self, id: Uuid, form: Box<ConnectionForm>) -> Option<Box<ConnectionForm>> {
        let open = Some(&mut self.conn_form).filter(|f| f.open && f.editing_id == Some(id));
        let waiting = self
            .vault_changes
            .values_mut()
            .filter_map(|(c, _)| match c {
                VaultChange::Save(saving) if saving.config.id == id => saving.form.as_deref_mut(),
                _ => None,
            });
        match open.or(waiting.last()) {
            Some(next) => {
                next.inherit(*form);
                None
            }
            None => Some(form),
        }
    }

    pub(crate) fn move_connection_to_group(&mut self, id: Uuid, group: Option<String>) {
        let name = self.name_of(id).to_string();
        if let Some(why) = self.why_unusable(id, &name) {
            let text = format!("{why} No se guardó el cambio.");
            self.messages.notify(Level::Warning, text);
            return;
        }
        let read = self.versions.get(&id).cloned();
        let (waits, chain) = (self.waits_for_vault(id), self.chain(id, read));
        if let Some(store) = self.store.as_ref() {
            let to = group.clone();
            let act = move |store: &AppStore, chain: &Chain| {
                chain.move_to_group(store, id, to.as_deref())
            };
            match store.source().filter(|_| waits) {
                Some(source) => {
                    let over = chain.clone();
                    let request = self
                        .vault
                        .change(id, source, move |store| act(store, &over));
                    let change = VaultChange::Group(id, group.clone());
                    self.vault_changes.insert(request, (change, chain));
                }
                None => {
                    let moved = act(store, &chain).map_err(Into::into);
                    return self.finish_moving(id, group, moved);
                }
            }
        }
        self.show_group(id, group);
    }

    pub(super) fn finish_moving(
        &mut self,
        id: Uuid,
        group: Option<String>,
        moved: Result<Done, VaultFailure>,
    ) {
        match moved {
            Ok(Done::Moved(Some((before, after)))) => {
                if self.versions.get(&id) == Some(&before) {
                    self.versions.insert(id, after.clone());
                }
                let form = &mut self.conn_form;
                if form.editing_id == Some(id) && form.read_version() == Some(&before) {
                    let mut now = form.read.clone();
                    if let Some((config, at)) = &mut now {
                        config.group.clone_from(&group);
                        *at = after;
                    }
                    form.catch_up(now);
                }
                // Unless there is a later change on its way, already on screen.
                if !self.waits_for_vault(id) {
                    self.show_group(id, group);
                }
                // If it was not that one, another window had changed something else too.
                self.refresh_connections();
            }
            // Never saved, or deleted by another window.
            Ok(_) => {
                if !self.waits_for_vault(id) {
                    self.show_group(id, group);
                }
                self.refresh_connections();
            }
            Err(err) => {
                let name = self.name_of(id);
                let text = format!("No se movió «{name}» de grupo: {}.", err.text);
                self.messages.notify(Level::Error, text);
                if !self.waits_for_vault(id) {
                    self.show_as_saved(id);
                }
            }
        }
    }

    fn show_group(&mut self, id: Uuid, group: Option<String>) {
        let active = self.active_connection.as_mut();
        if let Some(active) = active.filter(|a| a.config.id == id) {
            active.config.group.clone_from(&group);
        }
        if let Some(shown) = self.saved_connections.iter_mut().find(|c| c.id == id) {
            shown.group = group;
        }
    }

    pub(super) fn delete_connection_now(&mut self, id: Uuid) {
        let name = self.name_of(id).to_string();
        if self.warn_if_unusable(id, &name) {
            return;
        }
        if self.connecting.as_ref().is_some_and(|c| c.id == id) {
            self.cancel_connecting();
        }
        // Not at the end: work started while the vault waits would be lost without a warning.
        if self.is_active(id) {
            self.disconnect_now();
        }
        let chain = self.chain(id, self.versions.get(&id).cloned());
        let Some(store) = &self.store else {
            self.forget_connection(id);
            return;
        };
        let Some(source) = store.source() else {
            let deleted = chain.delete(store, id);
            return self.finish_deleting(id, deleted.map_err(Into::into));
        };
        let over = chain.clone();
        let delete = move |store: &AppStore| over.delete(store, id);
        let request = self.vault.change(id, source, delete);
        self.vault_changes
            .insert(request, (VaultChange::Delete(id), chain));
    }

    pub(super) fn finish_deleting(&mut self, id: Uuid, deleted: Result<Done, VaultFailure>) {
        let Err(err) = deleted else {
            return self.forget_connection(id);
        };
        let name = self.name_of(id);
        let what_now = match err.is_conflict {
            true => " Mira cómo está ahora y vuelve a intentarlo.",
            false => "",
        };
        let text = format!("No se pudo eliminar «{name}»: {}.{what_now}", err.text);
        self.messages.notify(Level::Error, text);
        self.refresh_connections();
    }

    pub(super) fn name_of(&self, id: Uuid) -> &str {
        let mut saved = self.saved_connections.iter();
        saved.find(|c| c.id == id).map_or("", |c| c.name.as_str())
    }

    fn forget_connection(&mut self, id: Uuid) {
        if self.is_active(id) {
            self.disconnect_now();
        }
        self.forget_schema_of(id);
        self.saved_connections.retain(|c| c.id != id);
        self.versions.remove(&id);
        self.deleted_here.insert(id);
        self.failed_connection.take_if(|(c, _)| c.id == id);
    }
}
