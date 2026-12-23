use std::io::ErrorKind;
use std::time::Duration;

use dbcraft_core::{SshAuthMethod, SshConfig, SshError};
use dbcraft_ssh::{HostTrust, SshStream, SshTunnel, TunnelOptions};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

use crate::forwarding::echo_server;
use crate::support::server::{Setup, TestServer};
use crate::support::{connect, error, keys, soon, MemoryStore, PASSWORD, USER};

fn local(port: u16) -> SshConfig {
    SshConfig {
        host: "127.0.0.1".into(),
        port,
        username: USER.into(),
        auth: SshAuthMethod::Password,
    }
}

async fn open_echo(tunnel: &SshTunnel) -> SshStream {
    let mut stream = tunnel.open("127.0.0.1", echo_server().await).await.unwrap();
    stream.write_all(b"hola").await.unwrap();
    soon(stream.read_exact(&mut [0; 4])).await.unwrap();
    stream
}

async fn assert_cut(stream: &mut SshStream) {
    let failure = soon(stream.read_u8()).await.unwrap_err();
    assert_eq!(failure.kind(), ErrorKind::ConnectionReset, "{failure}");
    assert!(failure.to_string().contains("Se perdió la conexión"));
    assert!(stream.write_all(b"x").await.is_err());
}

#[tokio::test]
async fn cut_half_way_is_an_error_and_not_the_end_of_the_data() {
    let server = TestServer::start(Setup::default()).await;
    let tunnel = connect(&server).await;
    let mut stream = open_echo(&tunnel).await;

    server.crash();
    assert_cut(&mut stream).await;
    assert!(tunnel.is_closed());
    let failure = error(tunnel.open("127.0.0.1", 5432).await);
    assert_eq!(failure, SshError::ConnectionLost);
}

#[tokio::test]
async fn silent_server_is_detected_by_keepalive() {
    let server = TestServer::start(Setup::default()).await;
    let (port, freeze) = freezable_proxy(server.port).await;
    let trust = MemoryStore::trusting("127.0.0.1", port, keys::fingerprint(&server.host_key));
    let options = TunnelOptions {
        keepalive: Duration::from_millis(100),
        ..TunnelOptions::default()
    };
    let tunnel = SshTunnel::connect(&local(port), Some(PASSWORD), &trust, &options)
        .await
        .unwrap();
    let mut stream = open_echo(&tunnel).await;

    // Idle but alive: much longer than it takes to give up on a silent server.
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!tunnel.is_closed());

    freeze.send_replace(true);
    assert_cut(&mut stream).await;
}

/// Passes data on until told to freeze, keeping the connections open.
async fn freezable_proxy(target: u16) -> (u16, watch::Sender<bool>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (freeze, frozen) = watch::channel(false);
    tokio::spawn(async move {
        while let Ok((mut client, _)) = listener.accept().await {
            let mut frozen = frozen.clone();
            tokio::spawn(async move {
                let mut server = TcpStream::connect(("127.0.0.1", target)).await.unwrap();
                tokio::select! {
                    _ = tokio::io::copy_bidirectional(&mut client, &mut server) => {}
                    () = async { drop(frozen.wait_for(|frozen| *frozen).await) } => {
                        std::future::pending().await
                    }
                }
            });
        }
    });
    (port, freeze)
}

#[tokio::test]
async fn clean_close_ends_the_session_on_both_sides() {
    let server = TestServer::start(Setup::default()).await;
    let tunnel = connect(&server).await;
    let mut stream = open_echo(&tunnel).await;
    soon(tunnel.close()).await;
    assert!(tunnel.is_closed());
    server.wait_until_idle().await;
    assert_cut(&mut stream).await;
    soon(tunnel.close()).await;
}

#[tokio::test]
async fn dropping_the_tunnel_cuts_its_streams() {
    let server = TestServer::start(Setup::default()).await;
    let tunnel = connect(&server).await;
    let mut stream = open_echo(&tunnel).await;
    drop(tunnel);
    server.wait_until_idle().await;
    assert_cut(&mut stream).await;
}

#[test]
fn streams_can_be_dropped_outside_the_runtime() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let (tunnel, stream, server) = runtime.block_on(async {
        let server = TestServer::start(Setup::default()).await;
        let tunnel = connect(&server).await;
        let stream = open_echo(&tunnel).await;
        (tunnel, stream, server)
    });
    drop(stream);
    drop(tunnel);
    runtime.block_on(server.wait_until_idle());
}

/// Accepts connections and says nothing.
async fn mute_server() -> (u16, TcpListener) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    (listener.local_addr().unwrap().port(), listener)
}

#[tokio::test]
async fn network_problems_are_told_apart() {
    let options = TunnelOptions {
        timeout: Duration::from_millis(300),
        ..TunnelOptions::default()
    };
    let attempt = async |port| {
        let trust = HostTrust::default();
        let result = SshTunnel::connect(&local(port), Some(PASSWORD), &trust, &options).await;
        let failure = error(result);
        assert!(matches!(failure, SshError::Network { .. }), "{failure:?}");
        failure.to_string()
    };

    let (port, listener) = mute_server().await;
    let text = attempt(port).await;
    assert!(text.contains("no respondió en 0.3 s"), "{text}");
    drop(listener);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let _ = socket.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n").await;
    });
    let text = attempt(port).await;
    assert!(
        text.contains("negociación") || text.contains("no es SSH"),
        "{text}"
    );
}

#[tokio::test]
async fn abandoned_connection_attempts_leave_nothing_behind() {
    let (port, listener) = mute_server().await;
    let attempt = tokio::spawn(async move {
        let (config, trust) = (local(port), HostTrust::default());
        SshTunnel::connect(&config, Some(PASSWORD), &trust, &TunnelOptions::default()).await
    });
    let (mut socket, _) = listener.accept().await.unwrap();
    // Enough of a greeting for the session to start its own task.
    socket.write_all(b"SSH-2.0-mudo\r\n").await.unwrap();
    let mut greeting = [0; 256];
    soon(socket.read(&mut greeting)).await.unwrap();
    attempt.abort();
    let mut rest = Vec::new();
    // Either way the socket is gone; Windows reports some closes as resets.
    let _ = soon(socket.read_to_end(&mut rest)).await;
}
