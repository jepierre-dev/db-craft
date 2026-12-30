//! What the app does around SSH tunnels: questions, trust and where a connection failed.

use dbcraft_core::{ConnectionConfig, DbError, ServerInfo, SshError};
use uuid::Uuid;

use crate::app::vault_changes::Saving;
use crate::app::DbCraftApp;
use crate::runtime::vault::Details;
use crate::runtime::{HostKeyCommand, UiCommand};
use crate::state::{
    BottomTab, Confirmation, ConfirmedAction, Level, SshAttempt, SshPrompt, SshQuestion, SshRetry,
};

/// Says which half of the way failed. Without a tunnel there is only one.
pub(crate) fn failure_text(config: &ConnectionConfig, error: &DbError) -> String {
    let Some(ssh) = &config.ssh else {
        return error.to_string();
    };
    match error {
        DbError::Ssh(SshError::Destination { .. }) => {
            format!(
                "El servidor SSH funciona, pero desde él no se llega a la base de datos.\n{error}"
            )
        }
        DbError::Ssh(_) => format!(
            "La conexión se detuvo en el servidor SSH ({}), antes de llegar a la base.\n{error}",
            ssh.host
        ),
        DbError::Connection(_) | DbError::Certificate { .. } | DbError::Query(_) => {
            format!("El servidor SSH funciona. Falló la base de datos.\n{error}")
        }
        _ => error.to_string(),
    }
}

impl DbCraftApp {
    /// If the tunnel of what is being edited has just failed, the form opens where the problem is.
    pub(super) fn point_form_to_failure(&mut self, cfg: &ConnectionConfig) {
        let failed = self.failed_connection.as_ref();
        if let Some((_, DbError::Ssh(error))) = failed.filter(|(c, _)| c.id == cfg.id) {
            self.conn_form.ssh.point_to(error);
            self.conn_form.focus_first_field = false;
        }
    }

    fn show_failed_test(&mut self, config: &ConnectionConfig, error: &DbError) {
        self.conn_form.test_status = Some(Err(failure_text(config, error)));
        if let DbError::Ssh(error) = error {
            self.conn_form.to_correct = Some(error.clone());
        }
    }

    /// Tests what the connection form says.
    pub(crate) fn test_connection(&mut self) {
        self.conn_form.touched = false;
        self.test_again();
    }

    /// The same test, with the answer to a question.
    fn test_again(&mut self) {
        self.conn_form.test_status = None;
        self.conn_form.to_correct = None;
        if !self.conn_form.validate() {
            return;
        }
        // While editing, an empty password field means "the one already stored".
        let mut config = self.conn_form.to_config();
        if self.warn_if_unusable(config.id, &config.name) {
            return;
        }
        if !self.form_is_up_to_date() {
            return;
        }
        config = self.conn_form.to_config();
        let read = self.conn_form.read_version().cloned();
        let chain = self.chain(config.id, read);
        let test_id = Uuid::new_v4();
        self.conn_form.test_id = Some(test_id);
        match self.read_secrets(&mut config, Details::Typed(chain)) {
            Some(read) => self.conn_form.test_read = Some((read, Box::new(config))),
            None => self.start_test(test_id, config),
        }
    }

    pub(super) fn start_test(&mut self, test_id: Uuid, config: ConnectionConfig) {
        self.conn_form.tested = Some(config.clone());
        self.worker
            .send(UiCommand::TestConnection { test_id, config });
    }

    pub(super) fn finish_test(&mut self, test_id: Uuid, result: Result<ServerInfo, DbError>) {
        if self.conn_form.test_id != Some(test_id) {
            return;
        }
        self.conn_form.test_id = None;
        let Some(config) = self.conn_form.tested.take() else {
            return;
        };
        match result {
            Ok(info) => {
                let way = match config.ssh {
                    Some(_) => " por el túnel SSH",
                    None => "",
                };
                self.conn_form.test_status = Some(Ok(format!(
                    "Conexión correcta{way}: {} ({})",
                    info.version, info.database
                )));
            }
            Err(err) => {
                if let Some(err) = self.ask_about_ssh(config.clone(), SshRetry::Test, err) {
                    self.show_failed_test(&config, &err);
                }
            }
        }
    }

    /// Opens a question if the error calls for one. Returns the error if it has to be shown
    /// already: while an answer can still solve it, nothing has failed.
    ///
    /// The question already on screen goes first. The new problem is then only explained where
    /// it happened, with a way to try again.
    pub(super) fn ask_about_ssh(
        &mut self,
        config: ConnectionConfig,
        retry: SshRetry,
        error: DbError,
    ) -> Option<DbError> {
        if self.ssh_prompt.is_some() {
            return Some(error);
        }
        let Some(mut prompt) = SshPrompt::new(config, retry, &error) else {
            return Some(error);
        };
        let shown = if prompt.can_be_solved() {
            prompt.unsolved = Some(error);
            None
        } else {
            Some(error)
        };
        self.ssh_prompt = Some(prompt);
        shown
    }

    pub(super) fn show_failed_connection(&mut self, mut config: ConnectionConfig, error: DbError) {
        config.forget_secrets();
        self.messages.log(
            Level::Error,
            format!("No se pudo conectar a «{}»: {error}", config.name),
        );
        self.failed_connection = Some((config, error));
        self.bottom_tab = BottomTab::Results;
    }

    /// Without an answer, what was being done has failed.
    pub(crate) fn close_ssh_prompt(&mut self) {
        // Once accepted, there is nothing left to cancel.
        let Some(prompt) = self.ssh_prompt.take_if(|prompt| !prompt.saving) else {
            return;
        };
        let Some(error) = prompt.unsolved else {
            return;
        };
        match prompt.retry {
            SshRetry::Connect => self.show_failed_connection(prompt.config, error),
            SshRetry::Test => self.show_failed_test(&prompt.config, &error),
        }
    }

    /// Records the fingerprint on screen. The connection is tried again when it is saved.
    pub(crate) fn trust_ssh_host(&mut self) {
        let keys = self.store.as_ref().and_then(|store| store.host_keys());
        let Some(prompt) = self.ssh_prompt.as_mut().filter(|p| !p.saving) else {
            return;
        };
        let (Some(ssh), SshQuestion::UnknownHost { fingerprint }) =
            (&prompt.config.ssh, &prompt.question)
        else {
            return;
        };
        let Some(keys) = keys else {
            let text = "sin almacenamiento local no se puede recordar el servidor";
            prompt.error = Some(text.to_string());
            return;
        };
        self.worker.send(UiCommand::HostKey(HostKeyCommand::Trust {
            keys,
            host: ssh.host.clone(),
            port: ssh.port,
            fingerprint: fingerprint.clone(),
        }));
        prompt.saving = true;
        prompt.error = None;
    }

    pub(super) fn finish_trust(&mut self, result: Result<(), String>) {
        let Some(prompt) = self.ssh_prompt.as_mut().filter(|p| p.saving) else {
            return;
        };
        prompt.saving = false;
        match result {
            Err(err) => prompt.error = Some(err),
            Ok(()) => self.retry_ssh(false),
        }
    }

    pub(crate) fn accept_passphrase(&mut self) {
        let Some(prompt) = &mut self.ssh_prompt else {
            return;
        };
        let SshQuestion::Passphrase { text, remember, .. } = &mut prompt.question else {
            return;
        };
        if text.is_empty() {
            return;
        }
        let (passphrase, remember) = (std::mem::take(text), *remember);
        if prompt.retry == SshRetry::Test {
            self.conn_form.ssh.secret = passphrase;
        } else {
            prompt.config.ssh_secret = Some(passphrase);
        }
        self.retry_ssh(remember);
    }

    fn retry_ssh(&mut self, remember: bool) {
        let Some(prompt) = self.ssh_prompt.take() else {
            return;
        };
        match prompt.retry {
            SshRetry::Test if self.conn_form.open => self.test_again(),
            SshRetry::Test => {}
            SshRetry::Connect if self.connecting.is_none() => {
                self.start_connecting(prompt.config, remember);
            }
            SshRetry::Connect => {}
        }
    }

    /// Keeps the passphrase of a connection that has just worked, if the user wanted to.
    pub(super) fn remember_passphrase(&mut self, attempt: SshAttempt) {
        let mut saved = self.saved_connections.iter();
        let same = |c: &&ConnectionConfig| {
            c.id == attempt.config.id && c.ssh == attempt.config.ssh && attempt.remember
        };
        let Some(mut config) = saved.find(same).cloned() else {
            return;
        };
        config.ssh_secret = attempt.config.ssh_secret;
        let saving = Saving {
            failure: "No se pudo guardar la frase en el llavero".to_string(),
            level: Level::Warning,
            form: None,
            config: Box::new(config),
        };
        let read = self.versions.get(&saving.config.id).cloned();
        self.store_connection(saving, read);
    }

    pub(crate) fn request_forget_ssh_host(&mut self, host: String, port: u16) {
        self.confirmation = Some(Confirmation {
            title: format!("¿Olvidar la huella de {host}:{port}?"),
            reasons: vec![
                "Hazlo solo si quien administra el servidor confirma que su clave ha cambiado."
                    .to_string(),
                "La próxima vez que conectes verás la huella nueva y podrás compararla."
                    .to_string(),
            ],
            sql: None,
            accept_label: "Olvidar huella",
            action: ConfirmedAction::ForgetSshHost { host, port },
        });
    }

    pub(super) fn forget_ssh_host_now(&mut self, host: String, port: u16) {
        match self.store.as_ref().and_then(|store| store.host_keys()) {
            Some(keys) => {
                let command = HostKeyCommand::Forget { keys, host, port };
                self.worker.send(UiCommand::HostKey(command));
            }
            None => self.messages.notify(
                Level::Warning,
                "No hay almacenamiento local: DB Craft no guarda ninguna huella.",
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use dbcraft_core::{SshAuthMethod, SshConfig};

    use super::*;

    #[test]
    fn a_failure_says_which_half_of_the_way_is_to_blame() {
        let mut config = ConnectionConfig::postgres("pg", "db", 5432, "app", "ana", None);
        let refused = DbError::Connection("rechazada".to_string());
        assert_eq!(failure_text(&config, &refused), refused.to_string());

        config.ssh = Some(SshConfig {
            host: "bastion".to_string(),
            port: 22,
            username: "ana".to_string(),
            auth: SshAuthMethod::Agent,
        });
        let first_line = |error: DbError| {
            let text = failure_text(&config, &error);
            assert!(text.ends_with(&error.to_string()));
            text.lines().next().unwrap().to_string()
        };
        let destination = SshError::Destination {
            host: "db".to_string(),
            port: 5432,
            reason: "rechazada".to_string(),
        };
        assert!(first_line(SshError::PassphraseRequired.into())
            .contains("se detuvo en el servidor SSH"));
        assert!(first_line(destination.into()).contains("no se llega a la base"));
        assert!(first_line(refused).contains("Falló la base de datos"));
    }
}
