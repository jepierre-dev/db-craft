use std::sync::Arc;

use dbcraft_core::{HostKeyStore, SshAuthMethod, SshError};
use dbcraft_ssh::{HostTrust, SshTunnel, TunnelOptions};
use russh::keys::PublicKey;

use crate::support::server::{Setup, TestServer};
use crate::support::{config, error, keys, MemoryStore, TempDir, PASSWORD};

async fn connect(server: &TestServer, trust: &HostTrust) -> Result<SshTunnel, SshError> {
    let config = config(server, SshAuthMethod::Password);
    SshTunnel::connect(&config, Some(PASSWORD), trust, &TunnelOptions::default()).await
}

fn known_hosts_line(server: &TestServer, key: &PublicKey) -> String {
    let key = key.to_openssh().unwrap();
    format!("[127.0.0.1]:{} {key}\n", server.port)
}

#[tokio::test]
async fn unknown_server_reports_its_fingerprint_and_can_be_accepted() {
    let server = TestServer::start(Setup::default()).await;
    let store = Arc::new(MemoryStore::default());
    let trust = HostTrust::new(Vec::new(), Some(store.clone()));

    let failure = error(connect(&server, &trust).await);
    let SshError::UnknownHost {
        host,
        port,
        fingerprint,
    } = &failure
    else {
        panic!("{failure:?}");
    };
    assert_eq!(*fingerprint, keys::fingerprint(&server.host_key));
    assert!(fingerprint.sha256.starts_with("SHA256:"));
    assert!(failure.to_string().contains(&fingerprint.sha256));
    assert!(server.log().is_empty(), "the password must not be sent");

    store.trust(host, *port, fingerprint).unwrap();
    connect(&server, &trust).await.unwrap();
}

#[tokio::test]
async fn known_hosts_is_enough_and_is_not_modified() {
    let server = TestServer::start(Setup::default()).await;
    let dir = TempDir::new();
    let contents = known_hosts_line(&server, &server.host_key);
    let file = dir.write("known_hosts", &contents);

    let trust = HostTrust::new(vec![dir.path().join("no-existe"), file.clone()], None);
    connect(&server, &trust).await.unwrap();
    assert_eq!(std::fs::read_to_string(file).unwrap(), contents);
    assert!(!dir.path().join("no-existe").exists());
}

#[tokio::test]
async fn changed_key_is_rejected_wherever_the_old_one_was_saved() {
    let server = TestServer::start(Setup::default()).await;
    let old = keys::ed25519().public_key().clone();
    let dir = TempDir::new();
    let file = dir.write("known_hosts", &known_hosts_line(&server, &old));

    for trust in [
        HostTrust::new(vec![file], None),
        MemoryStore::trusting("127.0.0.1", server.port, keys::fingerprint(&old)),
    ] {
        let failure = error(connect(&server, &trust).await);
        let SshError::HostKeyChanged {
            received, known, ..
        } = &failure
        else {
            panic!("{failure:?}");
        };
        assert_eq!(*received, keys::fingerprint(&server.host_key));
        assert_eq!(known[..], [keys::fingerprint(&old)]);
    }
    assert!(server.log().is_empty(), "the password must not be sent");
}

#[tokio::test]
async fn revoked_key_is_rejected_even_if_it_was_accepted() {
    let server = TestServer::start(Setup::default()).await;
    let line = known_hosts_line(&server, &server.host_key);
    let dir = TempDir::new();
    let file = dir.write("known_hosts", &format!("{line}@revoked {line}"));
    let failure = error(connect(&server, &HostTrust::new(vec![file], None)).await);
    assert!(matches!(failure, SshError::HostKeyRevoked { .. }));
}

#[tokio::test]
async fn servers_with_several_keys_show_the_known_one() {
    let (modern, old) = (keys::ed25519(), keys::rsa());
    let known = old.public_key().clone();
    let server = TestServer::start(Setup {
        host_keys: vec![modern, old],
        ..Setup::default()
    })
    .await;
    let trust = MemoryStore::trusting("127.0.0.1", server.port, keys::fingerprint(&known));
    connect(&server, &trust).await.unwrap();
}

#[tokio::test]
async fn unreadable_known_hosts_stops_the_connection() {
    let server = TestServer::start(Setup::default()).await;
    let dir = TempDir::new();
    // A folder in its place cannot be read as a file on any system.
    let trust = HostTrust::new(vec![dir.path().to_path_buf()], None);
    let failure = error(connect(&server, &trust).await);
    assert!(matches!(failure, SshError::TrustUnavailable(_)));
}
