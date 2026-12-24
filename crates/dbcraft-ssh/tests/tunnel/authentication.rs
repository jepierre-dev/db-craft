use dbcraft_core::{SshAuthMethod, SshError};
use dbcraft_ssh::{SshTunnel, TunnelOptions};
use russh::keys::{EcdsaCurve, PrivateKey};
use russh::MethodKind;

use crate::support::agent::TestAgent;
use crate::support::server::{Setup, TestServer};
use crate::support::{config, connect_with, error, keys, TempDir, PASSWORD};

const PASSPHRASE: &str = "frase-secreta";

async fn server_accepting(key: &PrivateKey) -> TestServer {
    TestServer::start(Setup {
        authorized_key: Some(key.public_key().clone()),
        ..Setup::default()
    })
    .await
}

fn key_file(dir: &TempDir, contents: &str) -> SshAuthMethod {
    SshAuthMethod::PrivateKey {
        path: dir.write("id_test", contents),
    }
}

#[tokio::test]
async fn password() {
    let server = TestServer::start(Setup::default()).await;
    connect_with(&server, SshAuthMethod::Password, Some(PASSWORD))
        .await
        .unwrap();

    let wrong = connect_with(&server, SshAuthMethod::Password, Some("otra-secreta")).await;
    let failure = error(wrong);
    assert!(matches!(failure, SshError::Authentication { .. }));
    let text = format!("{failure} {failure:?}");
    assert!(text.contains("contraseña no es correcta"), "{text}");
    assert!(!text.contains("secreta"), "{text}");

    let missing = connect_with(&server, SshAuthMethod::Password, None).await;
    assert!(matches!(error(missing), SshError::InvalidConfig(_)));
}

#[tokio::test]
async fn password_as_the_answer_to_a_question() {
    let server = TestServer::start(Setup {
        methods: vec![MethodKind::KeyboardInteractive],
        ..Setup::default()
    })
    .await;
    connect_with(&server, SshAuthMethod::Password, Some(PASSWORD))
        .await
        .unwrap();
    assert_eq!(server.log(), ["keyboard-interactive"]);

    let wrong = connect_with(&server, SshAuthMethod::Password, Some("otra")).await;
    let text = error(wrong).to_string();
    assert!(text.contains("contraseña no es correcta"), "{text}");
}

#[tokio::test]
async fn unsupported_requirements_are_explained() {
    let server = TestServer::start(Setup {
        methods: vec![MethodKind::PublicKey],
        ..Setup::default()
    })
    .await;
    let result = connect_with(&server, SshAuthMethod::Password, Some(PASSWORD)).await;
    let text = error(result).to_string();
    assert!(text.contains("Admite: publickey"), "{text}");

    let server = TestServer::start(Setup {
        second_factor: true,
        ..Setup::default()
    })
    .await;
    let result = connect_with(&server, SshAuthMethod::Password, Some(PASSWORD)).await;
    let text = error(result).to_string();
    assert!(text.contains("otra comprobación"), "{text}");
}

#[tokio::test]
async fn private_keys_of_every_type() {
    for (key, algorithm) in [
        (keys::ed25519(), "ssh-ed25519"),
        (keys::ecdsa(EcdsaCurve::NistP256), "ecdsa-sha2-nistp256"),
        (keys::ecdsa(EcdsaCurve::NistP384), "ecdsa-sha2-nistp384"),
        (keys::ecdsa(EcdsaCurve::NistP521), "ecdsa-sha2-nistp521"),
        (keys::rsa(), "rsa-sha2-512"),
    ] {
        let server = server_accepting(&key).await;
        let dir = TempDir::new();
        let auth = key_file(&dir, &keys::openssh(&key));
        connect_with(&server, auth, None).await.unwrap();
        assert_eq!(server.log(), [format!("publickey {algorithm}")]);
    }
}

#[tokio::test]
async fn private_key_with_passphrase() {
    let key = keys::ed25519();
    let server = server_accepting(&key).await;
    let dir = TempDir::new();
    let auth = key_file(&dir, &keys::encrypted(&key, PASSPHRASE));

    connect_with(&server, auth.clone(), Some(PASSPHRASE))
        .await
        .unwrap();
    for missing in [None, Some("")] {
        let result = connect_with(&server, auth.clone(), missing).await;
        assert_eq!(error(result), SshError::PassphraseRequired);
    }
    let result = connect_with(&server, auth, Some("otra-secreta")).await;
    assert_eq!(error(result), SshError::WrongPassphrase);
}

#[tokio::test]
async fn unusable_private_keys_are_explained() {
    let key = keys::ed25519();
    let server = TestServer::start(Setup::default()).await;
    let dir = TempDir::new();

    let result = connect_with(&server, key_file(&dir, &keys::openssh(&key)), None).await;
    let failure = error(result);
    assert!(matches!(failure, SshError::Authentication { .. }));
    assert!(failure.to_string().contains("no acepta esa clave"));

    let public = key.public_key().to_openssh().unwrap();
    let missing = SshAuthMethod::PrivateKey {
        path: dir.path().join("no-existe"),
    };
    for (auth, expected) in [
        (missing, "no se pudo leer"),
        (key_file(&dir, &public), "clave pública"),
    ] {
        let text = error(connect_with(&server, auth, None).await).to_string();
        assert!(text.contains(expected), "{text}");
    }
    let text = error(connect_with(&server, key_file(&dir, "hola"), None).await).to_string();
    assert!(text.contains("formato"), "{text}");
}

#[tokio::test]
async fn agent() {
    let (right, other) = (keys::rsa(), keys::ed25519());
    let server = server_accepting(&right).await;
    let connect = |agent: &TestAgent| {
        let options = TunnelOptions {
            agent_socket: Some(agent.socket.clone()),
            ..TunnelOptions::default()
        };
        let (config, trust) = (config(&server, SshAuthMethod::Agent), server.trust());
        async move { SshTunnel::connect(&config, None, &trust, &options).await }
    };

    let agent = TestAgent::start(&[other.clone(), right]).await;
    connect(&agent).await.unwrap();
    assert_eq!(server.log(), ["publickey rsa-sha2-512"]);

    let agent = TestAgent::start(&[other]).await;
    let text = error(connect(&agent).await).to_string();
    assert!(text.contains("ninguna de las claves"), "{text}");

    let agent = TestAgent::start(&[]).await;
    let text = error(connect(&agent).await).to_string();
    assert!(text.contains("no tiene ninguna clave"), "{text}");
}

#[tokio::test]
async fn missing_agent_is_not_an_authentication_problem() {
    let server = TestServer::start(Setup::default()).await;
    let dir = TempDir::new();
    let options = TunnelOptions {
        agent_socket: Some(dir.path().join("nadie")),
        ..TunnelOptions::default()
    };
    let config = config(&server, SshAuthMethod::Agent);
    let result = SshTunnel::connect(&config, None, &server.trust(), &options).await;
    assert!(matches!(error(result), SshError::Agent(_)));
}
