//! What the app asks of the vault of the system, and what it does with the answers.

use std::time::{Duration, Instant};

use dbcraft_core::ConnectionConfig;
use dbcraft_storage::{AppStore, SecretReader};
use uuid::Uuid;

use crate::app::DbCraftApp;
use crate::runtime::vault::{Details, PendingRead, VaultEvent, VaultFailure};
use crate::state::{ConnectingStep, Level};

/// How long closing the app may wait for what is still being saved.
const EXIT_WAIT: Duration = Duration::from_secs(3);

/// Change waiting for the vault.
pub(super) enum VaultChange {
    Save {
        config: Box<ConnectionConfig>,
        /// What to say if it fails, before the reason.
        failure: String,
        level: Level,
    },
    Delete(Uuid),
}

impl VaultChange {
    fn connection(&self) -> Uuid {
        match self {
            Self::Save { config, .. } => config.id,
            Self::Delete(id) => *id,
        }
    }
}

impl DbCraftApp {
    /// Whether the vault still has to save or delete something of this connection.
    pub(crate) fn waits_for_vault(&self, id: Uuid) -> bool {
        self.is_being_protected(id) || self.vault_changes.values().any(|c| c.connection() == id)
    }

    pub(crate) fn is_being_deleted(&self, id: Uuid) -> bool {
        let mut changes = self.vault_changes.values();
        changes.any(|c| matches!(c, VaultChange::Delete(other) if *other == id))
    }

    /// Asks for the secrets that `config` lacks. `None` if it can be used as it is.
    pub(super) fn read_secrets(
        &mut self,
        config: &mut ConnectionConfig,
        details: Details,
    ) -> Option<PendingRead> {
        config.move_url_password_to_secret();
        let store = self.store.as_ref()?;
        if !SecretReader::are_missing(config) {
            return None;
        }
        let Some(source) = store.source() else {
            if let Ok(ready) = details.resolve(store, config) {
                *config = ready;
            }
            return None;
        };
        Some(self.vault.resolve(source, config.clone(), details))
    }

    pub(super) fn store_connection(
        &mut self,
        config: &ConnectionConfig,
        failure: String,
        level: Level,
    ) {
        let waits = self.waits_for_vault(config.id);
        let Some(store) = &self.store else {
            return;
        };
        let Some(source) = store.source() else {
            let saved = store.save_connection_quietly(config);
            return self.finish_saving(config.id, saved.map_err(Into::into), &failure, level);
        };
        if !waits {
            // Behind another change of the same connection, or it would be undone by it.
            match store.save_without_vault(config) {
                Ok(false) => {}
                saved => {
                    let saved = saved.map(|_| ()).map_err(Into::into);
                    return self.finish_saving(config.id, saved, &failure, level);
                }
            }
        }
        let saving = config.clone();
        let save = move |store: &AppStore| store.save_connection_quietly(&saving);
        let request = self.vault.change(config.id, source, save);
        let change = VaultChange::Save {
            config: Box::new(config.clone()),
            failure,
            level,
        };
        self.vault_changes.insert(request, change);
    }

    /// If it could not be saved, the list goes back to what is saved: that is what will be used.
    fn finish_saving(
        &mut self,
        id: Uuid,
        saved: Result<(), VaultFailure>,
        failure: &str,
        level: Level,
    ) {
        let Err(err) = saved else {
            return;
        };
        let text = format!("{failure}: {}", err.text);
        self.messages.notify(level, text);
        // Another change on its way says what comes next.
        if !self.waits_for_vault(id) {
            self.show_as_saved(id);
        }
    }

    /// One that was never saved stays as it is, so that the user can try again.
    pub(super) fn show_as_saved(&mut self, id: Uuid) {
        let store = self.store.as_ref();
        let saved = store.and_then(|store| store.saved_connection(id).ok().flatten());
        let mut shown = self.saved_connections.iter_mut();
        if let (Some(saved), Some(shown)) = (saved, shown.find(|c| c.id == id)) {
            *shown = saved;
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
        let delete = move |store: &AppStore| store.delete_connection(id);
        let Some(store) = &self.store else {
            self.forget_connection(id);
            return;
        };
        let Some(source) = store.source() else {
            let deleted = delete(store);
            return self.finish_deleting(id, deleted.map_err(Into::into));
        };
        let request = self.vault.change(id, source, delete);
        self.vault_changes.insert(request, VaultChange::Delete(id));
    }

    fn finish_deleting(&mut self, id: Uuid, deleted: Result<(), VaultFailure>) {
        match deleted {
            Ok(()) => self.forget_connection(id),
            Err(err) => {
                let text = format!("No se pudo eliminar la conexión: {}", err.text);
                self.messages.notify(Level::Error, text);
            }
        }
    }

    fn name_of(&self, id: Uuid) -> &str {
        let mut saved = self.saved_connections.iter();
        saved.find(|c| c.id == id).map_or("", |c| c.name.as_str())
    }

    fn forget_connection(&mut self, id: Uuid) {
        if self.is_active(id) {
            self.disconnect_now();
        }
        self.forget_schema_of(id);
        self.saved_connections.retain(|c| c.id != id);
        self.failed_connection.take_if(|(c, _)| c.id == id);
    }

    pub(super) fn process_vault_events(&mut self) {
        for event in self.vault.drain_events() {
            self.process_vault_event(event);
        }
    }

    fn process_vault_event(&mut self, event: VaultEvent) {
        match event {
            VaultEvent::Resolved { request, result } => self.finish_vault_read(request, result),
            VaultEvent::Changed { request, result } => match self.vault_changes.remove(&request) {
                Some(VaultChange::Save {
                    config,
                    failure,
                    level,
                }) => self.finish_saving(config.id, result, &failure, level),
                Some(VaultChange::Delete(id)) => self.finish_deleting(id, result),
                None => self.finish_protection(request),
            },
        }
    }

    /// An answer that nobody is waiting for any more is thrown away, with its secrets.
    fn finish_vault_read(
        &mut self,
        request: Uuid,
        result: Result<Box<ConnectionConfig>, VaultFailure>,
    ) {
        let to_connect = self.connecting.take_if(|c| {
            matches!(&c.step, ConnectingStep::ReadingVault { read, .. } if read.request == request)
        });
        if let Some(connecting) = to_connect {
            if let ConnectingStep::ReadingVault {
                config, remember, ..
            } = connecting.step
            {
                match self.resolved_or(config, result) {
                    Ok(config) => self.open_connection(config, remember),
                    Err(err) => {
                        let text = format!("No se abrió «{}»: {err}.", connecting.name);
                        self.messages.notify(Level::Error, text);
                    }
                }
            }
            return;
        }
        let form = &mut self.conn_form;
        let to_test = form.test_read.take_if(|(read, _)| read.request == request);
        if let (Some((_, config)), Some(test_id)) = (to_test, form.test_id) {
            match self.resolved_or(config, result) {
                Ok(config) => self.start_test(test_id, config),
                Err(err) => {
                    self.conn_form.test_id = None;
                    self.conn_form.test_status = Some(Err(err));
                }
            }
        }
    }

    /// Without the vault it is tried anyway: the server may not ask for a password.
    fn resolved_or(
        &mut self,
        config: Box<ConnectionConfig>,
        result: Result<Box<ConnectionConfig>, VaultFailure>,
    ) -> Result<ConnectionConfig, String> {
        match result {
            Ok(ready) => Ok(*ready),
            Err(err) if err.is_only_vault => {
                let text = format!("No se pudo leer la contraseña del llavero: {}", err.text);
                self.messages.notify(Level::Warning, text);
                Ok(*config)
            }
            Err(err) => Err(err.text),
        }
    }

    pub(super) fn vault_lost_on_exit(&self) -> Vec<String> {
        let lost = self.vault_changes.values().map(|change| match change {
            VaultChange::Save { config, .. } => format!(
                "«{}» espera al llavero del sistema: se perderán sus cambios y tendrás que \
                 escribir de nuevo sus contraseñas.",
                config.name
            ),
            VaultChange::Delete(id) => format!(
                "«{}» espera al llavero del sistema: no se eliminará.",
                self.name_of(*id)
            ),
        });
        lost.collect()
    }

    pub(super) fn finish_vault_changes(&mut self) {
        let deadline = Instant::now() + EXIT_WAIT;
        while !self.vault_changes.is_empty() {
            let left = deadline.saturating_duration_since(Instant::now());
            let Some(event) = self.vault.wait_for_event(left) else {
                break;
            };
            // Nothing new starts now.
            if matches!(event, VaultEvent::Changed { .. }) {
                self.process_vault_event(event);
            }
        }
    }
}
