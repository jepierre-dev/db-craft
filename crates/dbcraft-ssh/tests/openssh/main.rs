//! Tests against a real OpenSSH, ignored by default. See `server.sh` for how to set one up.

mod real_server;

use std::time::Duration;

use dbcraft_core::{SshAuthMethod, SshError};
use dbcraft_ssh::{HostTrust, SshTunnel, TunnelOptions};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use real_server::RealServer;

const PASSWORD: &str = "clave-secreta";
const PASSPHRASE: &str = "frase-secreta";
const ECHO_PORT: u16 = 7007;

fn server() -> RealServer {
    RealServer::from_env().expect("DBCRAFT_TEST_SSH_DIR is not set")
}

async fn connect(
    username: &str,
    auth: SshAuthMethod,
    secret: Option<&str>,
) -> Result<SshTunnel, SshError> {
    let (server, options) = (server(), TunnelOptions::default());
    let config = server.config(username, auth);
    SshTunnel::connect(&config, secret, &server.trust(), &options).await
}

async fn assert_works(tunnel: &SshTunnel) {
    let mut stream = tunnel.open("127.0.0.1", ECHO_PORT).await.unwrap();
    stream.write_all(b"hola").await.unwrap();
    let mut answer = [0; 4];
    stream.read_exact(&mut answer).await.unwrap();
    assert_eq!(&answer, b"hola");
}

fn error<T>(result: Result<T, SshError>) -> SshError {
    result.err().expect("it should have failed")
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_SSH_DIR"]
async fn private_keys_made_by_ssh_keygen() {
    for name in [
        "id_ed25519",
        "id_rsa",
        "id_ecdsa_256",
        "id_ecdsa_384",
        "id_ecdsa_521",
    ] {
        let tunnel = connect("ana", server().key(name), None).await;
        assert_works(&tunnel.unwrap_or_else(|e| panic!("{name}: {e}"))).await;
    }
    let encrypted = || server().key("id_encrypted");
    let tunnel = connect("ana", encrypted(), Some(PASSPHRASE)).await;
    assert_works(&tunnel.unwrap()).await;
    let missing = connect("ana", encrypted(), None).await;
    assert_eq!(error(missing), SshError::PassphraseRequired);
    let wrong = connect("ana", encrypted(), Some("otra")).await;
    assert_eq!(error(wrong), SshError::WrongPassphrase);

    let rejected = error(connect("ana", server().key("id_unauthorized"), None).await);
    assert!(matches!(rejected, SshError::Authentication { .. }));
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_SSH_DIR"]
async fn passwords_and_questions() {
    for user in ["ana", "bea"] {
        let tunnel = connect(user, SshAuthMethod::Password, Some(PASSWORD)).await;
        assert_works(&tunnel.unwrap_or_else(|e| panic!("{user}: {e}"))).await;
        let wrong = error(connect(user, SshAuthMethod::Password, Some("otra")).await);
        assert!(wrong.to_string().contains("no es correcta"), "{wrong}");
    }
    let half_way = error(connect("carla", server().key("id_ed25519"), None).await);
    assert!(
        half_way.to_string().contains("otra comprobación"),
        "{half_way}"
    );
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_SSH_DIR"]
async fn server_identity() {
    let server = server();
    let config = server.config("ana", server.key("id_ed25519"));
    let options = TunnelOptions::default();
    let unknown = SshTunnel::connect(&config, None, &HostTrust::default(), &options).await;
    let SshError::UnknownHost { fingerprint, .. } = error(unknown) else {
        panic!("it should be unknown");
    };
    let expected = std::fs::read_to_string(server.dir.join("fingerprint")).unwrap();
    assert_eq!(fingerprint.sha256, expected.trim());

    // The key of a user stands for a server that is not the one expected.
    let other = std::fs::read_to_string(server.dir.join("id_ed25519.pub")).unwrap();
    let file = std::env::temp_dir().join(format!("dbcraft-ssh-other-{}", std::process::id()));
    std::fs::write(&file, format!("[{}]:{} {other}", config.host, config.port)).unwrap();
    let trust = HostTrust::new(vec![file.clone()], None);
    let changed = SshTunnel::connect(&config, None, &trust, &options).await;
    std::fs::remove_file(file).unwrap();
    assert!(matches!(error(changed), SshError::HostKeyChanged { .. }));
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_SSH_DIR"]
async fn destinations_that_fail_are_explained() {
    let tunnel = connect("ana", server().key("id_ed25519"), None)
        .await
        .unwrap();
    for (host, port) in [("127.0.0.1", 1), ("no-existe.interna.test", 5432)] {
        let failure = error(tunnel.open(host, port).await);
        assert!(
            matches!(failure, SshError::Destination { .. }),
            "{failure:?}"
        );
    }
    assert_works(&tunnel).await;

    let tunnel = connect("dani", server().key("id_ed25519"), None)
        .await
        .unwrap();
    let forbidden = error(tunnel.open("127.0.0.1", ECHO_PORT).await).to_string();
    assert!(forbidden.contains("no permite el reenvío"), "{forbidden}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires DBCRAFT_TEST_SSH_DIR"]
async fn large_data_both_ways_at_once() {
    let tunnel = connect("ana", server().key("id_ed25519"), None)
        .await
        .unwrap();
    let data: Vec<u8> = (0..50_000_000_u32).map(|n| (n % 251) as u8).collect();
    let stream = tunnel.open("127.0.0.1", ECHO_PORT).await.unwrap();
    let (mut read, mut write) = tokio::io::split(stream);
    let sent = data.clone();
    let sending = tokio::spawn(async move {
        write.write_all(&sent).await.unwrap();
        write.shutdown().await.unwrap();
        write
    });
    let mut received = Vec::new();
    tokio::time::timeout(Duration::from_secs(60), read.read_to_end(&mut received))
        .await
        .expect("it took too long")
        .unwrap();
    assert!(received == data, "{} bytes arrived", received.len());
    sending.await.unwrap();
}

/// Finds the agent like the app does. It must be one of the test, never the user's.
#[cfg(unix)]
#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_SSH_DIR and an ssh-agent whose socket is inside it"]
async fn agent_of_the_system() {
    let socket = std::env::var_os("SSH_AUTH_SOCK").expect("SSH_AUTH_SOCK is not set");
    assert!(std::path::Path::new(&socket).starts_with(server().dir));
    let tunnel = connect("ana", SshAuthMethod::Agent, None).await.unwrap();
    assert_works(&tunnel).await;
}
