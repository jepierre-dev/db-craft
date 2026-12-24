//! What the app asks of the vault of the system, and what it does with the answers.

use std::time::{Duration, Instant};

use dbcraft_core::ConnectionConfig;
use dbcraft_storage::{ConnectionSecrets, SecretChanges};
use uuid::Uuid;

use crate::app::DbCraftApp;
use crate::runtime::vault::{PendingRead, VaultEvent};
use crate::state::{ConnectingStep, Level};

/// How long closing the app may wait for what is still being saved.
const EXIT_WAIT: Duration = Duration::from_secs(3);

/// Change waiting for the vault. The rest is only written when the vault has done its part.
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
        self.vault_changes.values().any(|c| c.connection() == id)
    }

    pub(crate) fn is_being_deleted(&self, id: Uuid) -> bool {
        let mut changes = self.vault_changes.values();
        changes.any(|c| matches!(c, VaultChange::Delete(other) if *other == id))
    }

    /// Asks for the secrets that `config` lacks. `None` if it can be used as it is.
    pub(super) fn read_secrets(&mut self, config: &mut ConnectionConfig) -> Option<PendingRead> {
        config.move_url_password_to_secret();
        let store = self.store.as_ref()?;
        let missing = ConnectionSecrets::are_missing(config);
        missing.then(|| {
            let secrets = store.connection_secrets();
            self.vault.resolve(secrets, config.clone())
        })
    }

    /// `before` is the connection as it was, to delete the secrets that it no longer uses.
    pub(super) fn store_connection(
        &mut self,
        config: &ConnectionConfig,
        before: Option<&ConnectionConfig>,
        failure: String,
        level: Level,
    ) {
        let Some(store) = &self.store else {
            return;
        };
        let changes = match store.changes_to_save(config, before) {
            // Behind another change of the same connection, or it would be undone by it.
            Ok(changes) if changes.is_empty() && !self.waits_for_vault(config.id) => {
                if let Err(err) = store.save_details(config) {
                    self.messages.notify(level, format!("{failure}: {err}"));
                }
                return;
            }
            Ok(changes) => changes,
            Err(err) => {
                self.messages.notify(level, format!("{failure}: {err}"));
                return;
            }
        };
        let secrets = store.connection_secrets();
        let request = self.vault.change(config.id, secrets, changes);
        let config = Box::new(config.clone());
        let change = VaultChange::Save {
            config,
            failure,
            level,
        };
        self.vault_changes.insert(request, change);
    }

    pub(super) fn delete_connection_now(&mut self, id: Uuid) {
        if self.is_being_deleted(id) {
            return;
        }
        if self.connecting.as_ref().is_some_and(|c| c.id == id) {
            self.cancel_connecting();
        }
        // Not at the end: work started while the vault waits would be lost without a warning.
        if self.is_active(id) {
            self.disconnect_now();
        }
        let Some(store) = &self.store else {
            self.forget_connection(id);
            return;
        };
        let secrets = store.connection_secrets();
        let request = self.vault.change(id, secrets, SecretChanges::to_delete(id));
        self.vault_changes.insert(request, VaultChange::Delete(id));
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
            VaultEvent::Changed { request, result } => {
                if let Some(change) = self.vault_changes.remove(&request) {
                    self.finish_vault_change(change, result);
                }
            }
        }
    }

    fn finish_vault_change(&mut self, change: VaultChange, result: Result<(), String>) {
        let write = |write: &dyn Fn(&dbcraft_storage::AppStore) -> Result<(), String>| {
            result?;
            self.store.as_ref().map_or(Ok(()), write)
        };
        match change {
            VaultChange::Save {
                config,
                failure,
                level,
            } => {
                let saved = write(&|store| store.save_details(&config).map_err(|e| e.to_string()));
                if let Err(err) = saved {
                    self.messages.notify(level, format!("{failure}: {err}"));
                }
            }
            VaultChange::Delete(id) => {
                match write(&|store| store.delete_details(id).map_err(|e| e.to_string())) {
                    Ok(()) => self.forget_connection(id),
                    Err(err) => self.messages.notify(
                        Level::Error,
                        format!("No se pudo eliminar la conexión: {err}"),
                    ),
                }
            }
        }
    }

    /// An answer that nobody is waiting for any more is thrown away, with its secrets.
    fn finish_vault_read(&mut self, request: Uuid, result: Result<Box<ConnectionConfig>, String>) {
        let to_connect = self.connecting.take_if(|c| {
            matches!(&c.step, ConnectingStep::ReadingVault { read, .. } if read.request == request)
        });
        if let Some(connecting) = to_connect {
            if let ConnectingStep::ReadingVault {
                config, remember, ..
            } = connecting.step
            {
                let config = self.resolved_or(config, result);
                self.open_connection(config, remember);
            }
            return;
        }
        let form = &mut self.conn_form;
        let to_test = form.test_read.take_if(|(read, _)| read.request == request);
        if let (Some((_, config)), Some(test_id)) = (to_test, form.test_id) {
            let config = self.resolved_or(config, result);
            self.start_test(test_id, config);
        }
    }

    /// Without the vault it is tried anyway: the server may not ask for a password.
    fn resolved_or(
        &mut self,
        config: Box<ConnectionConfig>,
        result: Result<Box<ConnectionConfig>, String>,
    ) -> ConnectionConfig {
        *result.unwrap_or_else(|err| {
            let text = format!("No se pudo leer la contraseña del llavero: {err}");
            self.messages.notify(Level::Warning, text);
            config
        })
    }

    pub(super) fn vault_lost_on_exit(&self) -> Vec<String> {
        let name = |id: Uuid| {
            let mut saved = self.saved_connections.iter();
            saved.find(|c| c.id == id).map_or("", |c| c.name.as_str())
        };
        let lost = self.vault_changes.values().map(|change| match change {
            VaultChange::Save { config, .. } => format!(
                "«{}» espera al llavero del sistema: se perderán los cambios de la conexión.",
                config.name
            ),
            VaultChange::Delete(id) => format!(
                "«{}» espera al llavero del sistema: no se eliminará.",
                name(*id)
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
