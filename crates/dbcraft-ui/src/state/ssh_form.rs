use std::path::PathBuf;

use dbcraft_core::{SshAuthMethod, SshConfig, SshError, DEFAULT_SSH_PORT};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SshMethod {
    Password,
    PrivateKey,
    Agent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SshField {
    Host,
    Port,
    Username,
    KeyPath,
}

/// Where the reason of a failure is most likely to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SshFix {
    Field(SshField),
    Secret,
    /// The address of the database, which is outside the section.
    Database,
    /// Nothing to write: another method, or the fingerprint of the server.
    Section,
}

/// "Túnel SSH" section of the connection form.
pub struct SshForm {
    pub enabled: bool,
    pub host: String,
    pub port: String,
    pub username: String,
    pub method: SshMethod,
    pub key_path: String,
    /// Password or passphrase just typed.
    pub secret: String,
    pub show_secret: bool,
    pub error: Option<(SshField, &'static str)>,
    /// Folds or unfolds the section on the next frame.
    pub unfold: Option<bool>,
    /// It is unfolding: it has to end up in view.
    pub unfolding: bool,
    /// What to correct after a failure: it gets the keyboard as soon as it is drawn.
    pub fix: Option<SshFix>,
    /// Method of the saved connection: its secret may already be in the vault.
    saved_method: Option<SshMethod>,
}

impl Default for SshForm {
    fn default() -> Self {
        Self {
            enabled: false,
            host: String::new(),
            port: DEFAULT_SSH_PORT.to_string(),
            username: String::new(),
            method: SshMethod::Password,
            key_path: String::new(),
            secret: String::new(),
            show_secret: false,
            error: None,
            unfold: Some(false),
            unfolding: false,
            fix: None,
            saved_method: None,
        }
    }
}

impl SshForm {
    pub fn from_config(config: Option<&SshConfig>) -> Self {
        let Some(config) = config else {
            return Self::default();
        };
        let (method, key_path) = match &config.auth {
            SshAuthMethod::Password => (SshMethod::Password, String::new()),
            SshAuthMethod::PrivateKey { path } => {
                (SshMethod::PrivateKey, path.to_string_lossy().into_owned())
            }
            SshAuthMethod::Agent => (SshMethod::Agent, String::new()),
        };
        Self {
            enabled: true,
            host: config.host.clone(),
            port: config.port.to_string(),
            username: config.username.clone(),
            method,
            key_path,
            saved_method: Some(method),
            ..Self::default()
        }
    }

    /// What was not changed since `before` becomes what is saved `now`.
    pub fn catch_up(&mut self, before: &Self, now: Self) {
        macro_rules! catch_up {
            ($($field:ident)*) => {$(
                if before.$field == self.$field {
                    self.$field = now.$field;
                }
            )*};
        }
        self.unfold = Some(now.enabled || self.enabled);
        self.saved_method = now.saved_method;
        catch_up!(enabled host port username method key_path);
    }

    pub fn to_config(&self) -> Option<SshConfig> {
        self.enabled.then(|| SshConfig {
            host: self.host.trim().to_string(),
            port: self.server_port().unwrap_or(DEFAULT_SSH_PORT),
            username: self.username.trim().to_string(),
            auth: match self.method {
                SshMethod::Password => SshAuthMethod::Password,
                SshMethod::PrivateKey => SshAuthMethod::PrivateKey {
                    path: PathBuf::from(self.key_path.trim()),
                },
                SshMethod::Agent => SshAuthMethod::Agent,
            },
        })
    }

    /// Shows what to correct so that the tunnel works.
    pub fn point_to(&mut self, error: &SshError) {
        let secret = match self.method {
            SshMethod::Agent => SshFix::Section,
            SshMethod::Password | SshMethod::PrivateKey => SshFix::Secret,
        };
        let fix = match error {
            SshError::Destination { .. } => SshFix::Database,
            SshError::Network { .. } => SshFix::Field(SshField::Host),
            SshError::PrivateKey(_) => SshFix::Field(SshField::KeyPath),
            SshError::PassphraseRequired | SshError::WrongPassphrase => SshFix::Secret,
            // The key was read and the server does not want it for that user.
            SshError::Authentication { .. } if self.method != SshMethod::Password => {
                SshFix::Field(SshField::Username)
            }
            SshError::Authentication { .. } | SshError::InvalidConfig(_) => secret,
            _ => SshFix::Section,
        };
        self.fix = Some(fix);
        if fix != SshFix::Database {
            self.unfold = Some(true);
        }
    }

    /// `None` keeps the one already saved.
    pub fn typed_secret(&self) -> Option<String> {
        let used = self.enabled && self.method != SshMethod::Agent;
        (used && !self.secret.is_empty()).then(|| self.secret.clone())
    }

    pub fn may_have_saved_secret(&self) -> bool {
        self.saved_method == Some(self.method)
    }

    /// A password is never tried as a passphrase, nor the other way round.
    pub fn set_method(&mut self, method: SshMethod) {
        if method != self.method {
            self.method = method;
            self.secret.clear();
            self.error = None;
            self.fix = None;
        }
    }

    pub fn server_port(&self) -> Option<u16> {
        self.port.trim().parse().ok().filter(|port| *port > 0)
    }

    /// Checks the fields in use. A problem unfolds the section, or nobody would see it.
    pub fn validate(&mut self) -> bool {
        self.error = self.first_error();
        if self.error.is_some() {
            self.unfold = Some(true);
        }
        self.error.is_none()
    }

    fn first_error(&self) -> Option<(SshField, &'static str)> {
        if !self.enabled {
            return None;
        }
        if self.host.trim().is_empty() {
            return Some((SshField::Host, "Indica el servidor SSH"));
        }
        if self.server_port().is_none() {
            return Some((SshField::Port, "Debe ser un número entre 1 y 65535"));
        }
        if self.username.trim().is_empty() {
            return Some((SshField::Username, "Indica el usuario del servidor SSH"));
        }
        if self.method == SshMethod::PrivateKey && self.key_path.trim().is_empty() {
            return Some((SshField::KeyPath, "Elige el archivo de la clave privada"));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filled() -> SshForm {
        SshForm {
            enabled: true,
            host: " bastion ".to_string(),
            username: "ana".to_string(),
            unfold: None,
            ..SshForm::default()
        }
    }

    #[test]
    fn settings_survive_a_round_trip() {
        let key = SshAuthMethod::PrivateKey {
            path: "claves/id_ed25519".into(),
        };
        for auth in [SshAuthMethod::Password, key, SshAuthMethod::Agent] {
            let config = SshConfig {
                host: "bastion".to_string(),
                port: 2222,
                username: "ana".to_string(),
                auth,
            };
            let mut form = SshForm::from_config(Some(&config));
            assert!(form.validate() && form.may_have_saved_secret());
            assert_eq!(form.to_config(), Some(config));
        }
        assert_eq!(SshForm::from_config(None).to_config(), None);
    }

    #[test]
    fn problems_are_shown_next_to_their_field_and_unfold_the_section() {
        let check = |change: fn(&mut SshForm), expected| {
            let mut form = filled();
            change(&mut form);
            assert!(!form.validate());
            assert_eq!(form.error.unwrap().0, expected);
            assert_eq!(form.unfold, Some(true));
            form.enabled = false;
            assert!(form.validate(), "a tunnel that is off needs nothing");
        };
        check(|f| f.host.clear(), SshField::Host);
        check(|f| f.port = "0".to_string(), SshField::Port);
        check(|f| f.username.clear(), SshField::Username);
        check(|f| f.method = SshMethod::PrivateKey, SshField::KeyPath);
        assert!(filled().validate());
    }

    #[test]
    fn each_failure_points_to_what_solves_it() {
        let network = SshError::Network {
            host: "bastion".to_string(),
            port: 22,
            reason: "sin respuesta".to_string(),
        };
        let destination = SshError::Destination {
            host: "db".to_string(),
            port: 5432,
            reason: "rechazada".to_string(),
        };
        let refused = || SshError::Authentication {
            username: "ana".to_string(),
            reason: "no".to_string(),
        };
        let username = SshFix::Field(SshField::Username);
        for (method, error, fix) in [
            (SshMethod::Password, network, SshFix::Field(SshField::Host)),
            (SshMethod::Password, refused(), SshFix::Secret),
            (SshMethod::PrivateKey, refused(), username),
            (SshMethod::Agent, refused(), username),
            (
                SshMethod::PrivateKey,
                SshError::WrongPassphrase,
                SshFix::Secret,
            ),
            (
                SshMethod::PrivateKey,
                SshError::PrivateKey("no existe".to_string()),
                SshFix::Field(SshField::KeyPath),
            ),
            (
                SshMethod::Agent,
                SshError::Agent("cerrado".to_string()),
                SshFix::Section,
            ),
            (SshMethod::Password, destination, SshFix::Database),
        ] {
            let mut form = filled();
            form.method = method;
            form.point_to(&error);
            assert_eq!(form.fix, Some(fix), "{error}");
            assert_eq!(form.unfold.is_some(), fix != SshFix::Database, "{error}");
        }
    }

    #[test]
    fn a_secret_belongs_to_one_method() {
        let mut form = filled();
        form.secret = "hunter2".to_string();
        assert_eq!(form.typed_secret().as_deref(), Some("hunter2"));
        form.set_method(SshMethod::PrivateKey);
        assert_eq!(form.typed_secret(), None);
        form.secret = "frase".to_string();
        form.method = SshMethod::Agent;
        assert_eq!(form.typed_secret(), None);
    }
}
