//! What the app asks of the vault of the system, and what it does with the answers.

use std::time::{Duration, Instant};

use dbcraft_core::ConnectionConfig;
use dbcraft_storage::{SavedAt, SecretReader};
use uuid::Uuid;

use crate::app::vault_changes::VaultChange;
use crate::app::DbCraftApp;
use crate::runtime::vault::{Details, PendingRead, VaultEvent, VaultFailure};
use crate::runtime::vault_chain::Chain;
use crate::state::{ConnectingStep, Level};

/// How long closing the app may wait for what is still being saved.
const EXIT_WAIT: Duration = Duration::from_secs(3);

impl DbCraftApp {
    fn has_changes_waiting(&self, id: Uuid) -> bool {
        let mut changes = self.vault_changes.values();
        changes.any(|(change, _)| change.connection() == id)
    }

    /// The changes of a connection that are waiting, or a new chain over what was `read`.
    pub(super) fn chain(&self, id: Uuid, read: Option<SavedAt>) -> Chain {
        let mut changes = self.vault_changes.values();
        let waiting = changes.find(|(change, _)| change.connection() == id);
        waiting.map_or_else(|| Chain::over(read), |(_, chain)| chain.clone())
    }

    /// Whether the vault still has to save or delete something of this connection.
    pub(crate) fn waits_for_vault(&self, id: Uuid) -> bool {
        self.is_being_protected(id) || self.has_changes_waiting(id)
    }

    pub(crate) fn is_being_deleted(&self, id: Uuid) -> bool {
        let mut changes = self.vault_changes.values();
        changes.any(|(c, _)| matches!(c, VaultChange::Delete(other) if *other == id))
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

    pub(super) fn process_vault_events(&mut self) {
        for event in self.vault.drain_events() {
            self.process_vault_event(event);
        }
    }

    fn process_vault_event(&mut self, event: VaultEvent) {
        match event {
            VaultEvent::Resolved { request, result } => self.finish_vault_read(request, result),
            VaultEvent::Changed { request, result } => {
                match self.vault_changes.remove(&request).map(|(c, _)| c) {
                    Some(VaultChange::Save(saving)) => drop(self.finish_saving(saving, result)),
                    Some(VaultChange::Group(id, group)) => self.finish_moving(id, group, result),
                    Some(VaultChange::Delete(id)) => self.finish_deleting(id, result),
                    None => self.finish_protection(request),
                }
            }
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
        let lost = self.vault_changes.values().map(|(change, _)| match change {
            VaultChange::Save(saving) => format!(
                "«{}» espera al llavero del sistema: se perderán sus cambios y tendrás que \
                 escribir de nuevo sus contraseñas.",
                saving.config.name
            ),
            VaultChange::Group(id, _) => format!(
                "«{}» espera al llavero del sistema: no se moverá de grupo.",
                self.name_of(*id)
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
