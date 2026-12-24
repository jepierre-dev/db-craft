use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use dbcraft_core::{SshAuthMethod, SshError};
use russh::client::{AuthResult, Handle, KeyboardInteractiveAuthResponse};
use russh::keys::{Algorithm, HashAlg, PrivateKey, PrivateKeyWithHashAlg};
use russh::{MethodKind, MethodSet};

use crate::agent;
use crate::private_key;
use crate::tunnel::Client;

/// An agent may be waiting for the user to approve the use of a key.
const AGENT_TIMEOUT: Duration = Duration::from_secs(60);

/// What will be shown to the server. No `Debug`: it holds secrets.
pub(crate) enum Credential {
    Password(String),
    Key(Arc<PrivateKey>),
    Agent,
}

impl Credential {
    pub async fn prepare(method: &SshAuthMethod, secret: Option<&str>) -> Result<Self, SshError> {
        match method {
            SshAuthMethod::Password => match secret {
                Some(password) => Ok(Self::Password(password.to_string())),
                None => Err(SshError::InvalidConfig("falta la contraseña".into())),
            },
            SshAuthMethod::PrivateKey { path } => {
                let key = private_key::load(path.clone(), secret.map(str::to_string)).await?;
                Ok(Self::Key(Arc::new(key)))
            }
            SshAuthMethod::Agent => Ok(Self::Agent),
        }
    }

    pub fn timeout(&self, regular: Duration) -> Duration {
        match self {
            Self::Agent => regular.max(AGENT_TIMEOUT),
            _ => regular,
        }
    }
}

pub(crate) async fn authenticate(
    session: &mut Handle<Client>,
    username: &str,
    credential: Credential,
    agent_socket: Option<&Path>,
) -> Result<(), SshError> {
    // Asking first avoids sending a password to a server that does not want one.
    let methods = match session.authenticate_none(username).await {
        Ok(AuthResult::Success) => return Ok(()),
        Ok(AuthResult::Failure {
            remaining_methods, ..
        }) => remaining_methods,
        Err(_) => return Err(SshError::ConnectionLost),
    };
    let accepts = |method| methods.contains(&method);
    let outcome = match credential {
        Credential::Password(password) if accepts(MethodKind::Password) => {
            with_password(session, username, password).await?
        }
        Credential::Password(password) if accepts(MethodKind::KeyboardInteractive) => {
            answer_prompt(session, username, password).await?
        }
        Credential::Key(key) if accepts(MethodKind::PublicKey) => {
            with_key(session, username, key).await?
        }
        Credential::Agent if accepts(MethodKind::PublicKey) => {
            agent::authenticate(session, username, agent_socket).await?
        }
        _ => Outcome::Rejected(format!(
            "no admite ese método de autenticación. Admite: {}",
            names(&methods)
        )),
    };
    match outcome {
        Outcome::Accepted => Ok(()),
        Outcome::Rejected(_) if session.is_closed() => Err(rejected(
            username,
            "cerró la conexión sin aceptarlo. Puede que haya demasiados intentos fallidos",
        )),
        Outcome::Rejected(reason) => Err(rejected(username, reason)),
    }
}

pub(crate) enum Outcome {
    Accepted,
    Rejected(String),
}

impl Outcome {
    /// `refused` explains a plain rejection of what was sent.
    pub fn new(result: AuthResult, refused: &str) -> Self {
        let AuthResult::Failure {
            remaining_methods,
            partial_success,
        } = result
        else {
            return Self::Accepted;
        };
        Self::Rejected(if partial_success {
            format!("{MORE_CHECKS} ({})", names(&remaining_methods))
        } else {
            refused.to_string()
        })
    }
}

fn names(methods: &MethodSet) -> String {
    let names: Vec<&str> = methods.iter().map(Into::into).collect();
    names.join(", ")
}

pub(crate) fn rejected(username: &str, reason: impl Into<String>) -> SshError {
    SshError::Authentication {
        username: username.to_string(),
        reason: reason.into(),
    }
}

const MORE_CHECKS: &str = "pide además otra comprobación que DB Craft no admite";
const WRONG_PASSWORD: &str = "la contraseña no es correcta";

async fn with_password(
    session: &mut Handle<Client>,
    username: &str,
    password: String,
) -> Result<Outcome, SshError> {
    let result = session
        .authenticate_password(username, password)
        .await
        .map_err(|_| SshError::ConnectionLost)?;
    Ok(Outcome::new(result, WRONG_PASSWORD))
}

/// Many servers only take the password as the answer to a question. It is given once, and only
/// to a single question with hidden input: anything else is another kind of check.
async fn answer_prompt(
    session: &mut Handle<Client>,
    username: &str,
    password: String,
) -> Result<Outcome, SshError> {
    let lost = |_| SshError::ConnectionLost;
    let mut password = Some(password);
    let mut reply = session
        .authenticate_keyboard_interactive_start(username, None)
        .await
        .map_err(lost)?;
    loop {
        let answers = match reply {
            KeyboardInteractiveAuthResponse::Success => return Ok(Outcome::Accepted),
            KeyboardInteractiveAuthResponse::Failure {
                remaining_methods,
                partial_success,
            } => {
                let result = AuthResult::Failure {
                    remaining_methods,
                    partial_success,
                };
                return Ok(Outcome::new(result, WRONG_PASSWORD));
            }
            KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } => match &prompts[..] {
                [] => Vec::new(),
                [prompt] if !prompt.echo && password.is_some() => {
                    password.take().into_iter().collect()
                }
                _ => return Ok(Outcome::Rejected(MORE_CHECKS.into())),
            },
        };
        reply = session
            .authenticate_keyboard_interactive_respond(answers)
            .await
            .map_err(lost)?;
    }
}

async fn with_key(
    session: &mut Handle<Client>,
    username: &str,
    key: Arc<PrivateKey>,
) -> Result<Outcome, SshError> {
    let hash = match signature_hash(session, &key.algorithm()).await? {
        Ok(hash) => hash,
        Err(reason) => return Ok(Outcome::Rejected(reason)),
    };
    let result = session
        .authenticate_publickey(username, PrivateKeyWithHashAlg::new(key, hash))
        .await
        .map_err(|_| SshError::ConnectionLost)?;
    let refused = "no acepta esa clave. Comprueba que esté en su authorized_keys";
    Ok(Outcome::new(result, refused))
}

/// Hash for the signature of an RSA key; the other types have it fixed. The inner error is the
/// reason not to use the key: SHA-1 is never accepted.
pub(crate) async fn signature_hash(
    session: &Handle<Client>,
    algorithm: &Algorithm,
) -> Result<Result<Option<HashAlg>, String>, SshError> {
    if !matches!(algorithm, Algorithm::Rsa { .. }) {
        return Ok(Ok(None));
    }
    let supported = session
        .best_supported_rsa_hash()
        .await
        .map_err(|_| SshError::ConnectionLost)?;
    Ok(match supported {
        Some(Some(hash)) => Ok(Some(hash)),
        Some(None) => Err("solo admite firmas RSA con SHA-1, que no es seguro".into()),
        // It did not say: any server from the last decade takes this one.
        None => Ok(Some(HashAlg::Sha512)),
    })
}
