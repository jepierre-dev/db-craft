use std::path::{Path, PathBuf};

use dbcraft_core::SshError;
use russh::client::Handle;
use russh::keys::agent::client::{AgentClient, AgentStream};
use russh::keys::agent::AgentIdentity;
use russh::AgentAuthError;

use crate::auth::{signature_hash, Outcome};
use crate::tunnel::Client;

type Agent = AgentClient<Box<dyn AgentStream + Send + Unpin>>;

/// Offers the agent's keys one by one. The server says which ones it would accept before the
/// agent is asked to sign, so the user is not bothered with the others.
pub(crate) async fn authenticate(
    session: &mut Handle<Client>,
    username: &str,
    socket: Option<&Path>,
) -> Result<Outcome, SshError> {
    let socket = socket.map_or_else(system_socket, |path| Ok(path.to_path_buf()))?;
    let mut agent = connect(&socket).await.map_err(|e| {
        SshError::Agent(format!(
            "no responde en {}. Comprueba que esté en marcha ({e})",
            socket.display()
        ))
    })?;
    if let Some(binding) = session.agent_session_binding() {
        // Only needed by keys restricted to certain servers; older agents don't know it.
        let _ = agent.bind_session(binding, false).await;
    }
    let identities = agent
        .request_identities()
        .await
        .map_err(|e| SshError::Agent(e.to_string()))?;

    let mut last = Outcome::Rejected("el agente SSH no tiene ninguna clave cargada".into());
    for identity in identities {
        last = offer(session, username, &mut agent, identity).await?;
        if matches!(last, Outcome::Accepted) || session.is_closed() {
            break;
        }
    }
    Ok(last)
}

async fn offer(
    session: &mut Handle<Client>,
    username: &str,
    agent: &mut Agent,
    identity: AgentIdentity,
) -> Result<Outcome, SshError> {
    let algorithm = match &identity {
        AgentIdentity::PublicKey { key, .. } => key.algorithm(),
        AgentIdentity::Certificate { certificate, .. } => certificate.algorithm(),
    };
    let hash = match signature_hash(session, &algorithm).await? {
        Ok(hash) => hash,
        Err(reason) => return Ok(Outcome::Rejected(reason)),
    };
    let result = match identity {
        AgentIdentity::PublicKey { key, .. } => {
            session
                .authenticate_publickey_with(username, key, hash, agent)
                .await
        }
        AgentIdentity::Certificate { certificate, .. } => {
            session
                .authenticate_certificate_with(username, certificate, hash, agent)
                .await
        }
    };
    match result {
        Ok(result) => Ok(Outcome::new(
            result,
            "no acepta ninguna de las claves del agente SSH",
        )),
        Err(AgentAuthError::Send(_)) => Err(SshError::ConnectionLost),
        // The user may have declined this key: the next one can still work.
        Err(AgentAuthError::Key(_)) => Ok(Outcome::Rejected(
            "el agente SSH no quiso firmar con la clave que acepta el servidor".into(),
        )),
    }
}

#[cfg(windows)]
fn system_socket() -> Result<PathBuf, SshError> {
    Ok(PathBuf::from(r"\\.\pipe\openssh-ssh-agent"))
}

#[cfg(unix)]
fn system_socket() -> Result<PathBuf, SshError> {
    std::env::var_os("SSH_AUTH_SOCK")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| SshError::Agent("no hay ninguno en marcha (falta SSH_AUTH_SOCK)".into()))
}

#[cfg(windows)]
async fn connect(socket: &Path) -> Result<Agent, russh::keys::Error> {
    Ok(AgentClient::connect_named_pipe(socket).await?.dynamic())
}

#[cfg(unix)]
async fn connect(socket: &Path) -> Result<Agent, russh::keys::Error> {
    Ok(AgentClient::connect_uds(socket).await?.dynamic())
}
