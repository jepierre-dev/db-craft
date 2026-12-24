use std::sync::Arc;

use dbcraft_core::{SshAuthMethod, SshError, StreamConnector, TunnelProvider};
use dbcraft_ssh::{SshTunnels, TunnelOptions};

use crate::support::server::{Setup, TestServer};
use crate::support::{config, soon, PASSWORD};

fn logins(server: &TestServer) -> usize {
    server.log().iter().filter(|e| *e == "password").count()
}

fn tunnels(server: &TestServer) -> SshTunnels {
    SshTunnels::new(server.trust(), TunnelOptions::default())
}

fn failure(result: Result<Arc<dyn StreamConnector>, SshError>) -> SshError {
    result.err().expect("it should have failed")
}

#[tokio::test]
async fn sessions_share_one_tunnel_until_the_last_one_ends() {
    let server = TestServer::start(Setup::default()).await;
    let (tunnels, config) = (tunnels(&server), config(&server, SshAuthMethod::Password));

    // Tabs opened at once: only one of them logs in.
    let shared = || tunnels.shared(&config, Some(PASSWORD));
    let (first, second) = tokio::join!(shared(), shared());
    let (first, second) = (first.unwrap(), second.unwrap());
    assert!(Arc::ptr_eq(&first, &second));
    assert_eq!(logins(&server), 1);

    drop(first);
    assert!(Arc::ptr_eq(&second, &shared().await.unwrap()));
    drop(second);
    server.wait_until_idle().await;
    shared().await.unwrap();
    assert_eq!(logins(&server), 2);
}

#[tokio::test]
async fn a_lost_tunnel_is_replaced() {
    let server = TestServer::start(Setup::default()).await;
    let (tunnels, config) = (tunnels(&server), config(&server, SshAuthMethod::Password));
    let lost = tunnels.shared(&config, Some(PASSWORD)).await.unwrap();
    server.crash();
    server.wait_until_idle().await;
    soon(async {
        while lost.open("127.0.0.1", 1).await.err() != Some(SshError::ConnectionLost) {
            tokio::task::yield_now().await;
        }
    })
    .await;
    let new = tunnels.shared(&config, Some(PASSWORD)).await.unwrap();
    assert!(!Arc::ptr_eq(&lost, &new));
}

#[tokio::test]
async fn testing_always_checks_the_secret() {
    let server = TestServer::start(Setup::default()).await;
    let (tunnels, config) = (tunnels(&server), config(&server, SshAuthMethod::Password));
    let _open = tunnels.shared(&config, Some(PASSWORD)).await.unwrap();
    let wrong = failure(tunnels.connect(&config, Some("otra")).await);
    assert!(matches!(wrong, SshError::Authentication { .. }));

    // A failure is not remembered either.
    let mut other = config.clone();
    other.username = "eva".into();
    failure(tunnels.shared(&other, Some(PASSWORD)).await);
    tunnels.shared(&config, None).await.unwrap();
}
