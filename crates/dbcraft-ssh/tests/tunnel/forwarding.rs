use std::collections::HashMap;

use dbcraft_core::SshError;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use crate::support::server::{Setup, TestServer};
use crate::support::{connect, error, soon};

/// Returns whatever it receives, and hangs up when the client finishes sending.
pub async fn echo_server() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let (mut read, mut write) = socket.split();
                let _ = tokio::io::copy(&mut read, &mut write).await;
            });
        }
    });
    port
}

#[tokio::test(flavor = "multi_thread")]
async fn streams_are_independent_and_keep_large_data_intact() {
    let server = TestServer::start(Setup::default()).await;
    let (tunnel, port) = (connect(&server).await, echo_server().await);

    // Enough both ways to fill every buffer: this hangs if the client stops reading to write.
    let data: Vec<u8> = (0..20_000_000_u32).map(|n| (n % 251) as u8).collect();
    let big = tunnel.open("127.0.0.1", port).await.unwrap();
    let mut small = tunnel.open("127.0.0.1", port).await.unwrap();

    let (mut read, mut write) = tokio::io::split(big);
    let sent = data.clone();
    let sending = tokio::spawn(async move {
        write.write_all(&sent).await.unwrap();
        write.shutdown().await.unwrap();
        write
    });
    let mut answer = [0; 4];
    small.write_all(b"hola").await.unwrap();
    soon(small.read_exact(&mut answer)).await.unwrap();
    assert_eq!(&answer, b"hola");

    let mut received = Vec::new();
    tokio::time::timeout(
        std::time::Duration::from_secs(60),
        read.read_to_end(&mut received),
    )
    .await
    .expect("it took too long")
    .unwrap();
    assert!(received == data, "{} bytes arrived", received.len());
    sending.await.unwrap();
}

#[tokio::test]
async fn names_are_resolved_by_the_ssh_server() {
    let address = format!("127.0.0.1:{}", echo_server().await);
    let server = TestServer::start(Setup {
        names: HashMap::from([("db.interna.test".to_string(), address)]),
        ..Setup::default()
    })
    .await;
    let tunnel = connect(&server).await;
    tunnel.open("db.interna.test", 5432).await.unwrap();
    assert_eq!(server.log(), ["password", "open db.interna.test:5432"]);
}

#[tokio::test]
async fn destination_down_leaves_the_tunnel_usable() {
    let server = TestServer::start(Setup::default()).await;
    let tunnel = connect(&server).await;
    // A port that was free a moment ago.
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = closed.local_addr().unwrap().port();
    drop(closed);

    let failure = error(tunnel.open("127.0.0.1", port).await);
    assert!(matches!(failure, SshError::Destination { .. }));
    let text = failure.to_string();
    assert!(text.contains("no hay respuesta"), "{text}");
    tunnel.open("127.0.0.1", echo_server().await).await.unwrap();
}

#[tokio::test]
async fn forbidden_destination_is_explained() {
    let server = TestServer::start(Setup {
        forbids_forwarding: true,
        ..Setup::default()
    })
    .await;
    let failure = error(connect(&server).await.open("127.0.0.1", 5432).await);
    let text = failure.to_string();
    assert!(text.contains("no permite el reenvío"), "{text}");
}
