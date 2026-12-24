use std::sync::Mutex;

use async_trait::async_trait;
use dbcraft_core::{ByteStream, SshError};
use tokio::io::DuplexStream;
use tokio::net::TcpStream;
use tokio_postgres::config::SslMode;
use tokio_postgres::error::SqlState;

use super::*;

#[path = "fake_server.rs"]
mod fake_server;

fn parse(url: &str) -> Result<Vec<(String, u16, String)>, DbError> {
    let found = targets(&url.parse().unwrap())?;
    Ok(found
        .into_iter()
        .map(|t| (t.address, t.port, t.tls_name))
        .collect())
}

fn target(address: &str, port: u16, name: &str) -> (String, u16, String) {
    (address.to_string(), port, name.to_string())
}

#[test]
fn the_certificate_is_checked_against_the_name_and_not_the_address() {
    assert_eq!(
        parse("postgres://u@db.interna/app").unwrap(),
        [target("db.interna", 5432, "db.interna")]
    );
    assert_eq!(
        parse("postgres://u@db.interna:6000/app?hostaddr=10.0.0.5").unwrap(),
        [target("10.0.0.5", 6000, "db.interna")]
    );
    assert_eq!(
        parse("hostaddr=10.0.0.5 user=u").unwrap(),
        [target("10.0.0.5", 5432, "10.0.0.5")]
    );
}

#[test]
fn several_servers_keep_their_order_and_ports() {
    assert_eq!(
        parse("postgres://u@uno:1,dos:2/app").unwrap(),
        [target("uno", 1, "uno"), target("dos", 2, "dos")]
    );
    assert_eq!(
        parse("host=uno,dos port=7 user=u").unwrap(),
        [target("uno", 7, "uno"), target("dos", 7, "dos")]
    );
}

#[test]
fn what_a_tunnel_cannot_honour_is_rejected() {
    for url in [
        "postgres://u@db/app?target_session_attrs=read-write",
        "host=uno,dos hostaddr=10.0.0.1 user=u",
        "host=uno,dos,tres port=1,2 user=u",
    ] {
        assert!(parse(url).is_err(), "{url}");
    }
}

/// Reaches the same server whatever the name, except for `caido`, and remembers what was asked.
struct FakeTunnel {
    server: String,
    opened: Mutex<Vec<String>>,
}

impl FakeTunnel {
    async fn start() -> Arc<Self> {
        Arc::new(Self {
            server: fake_server::start().await,
            opened: Mutex::default(),
        })
    }

    fn opened(&self) -> Vec<String> {
        self.opened.lock().unwrap().clone()
    }
}

#[async_trait]
impl StreamConnector for FakeTunnel {
    async fn open(&self, host: &str, port: u16) -> Result<Box<dyn ByteStream>, SshError> {
        self.opened.lock().unwrap().push(format!("{host}:{port}"));
        if host == "caido" {
            return Err(SshError::Destination {
                host: host.to_string(),
                port,
                reason: "no hay respuesta".to_string(),
            });
        }
        Ok(Box::new(TcpStream::connect(&self.server).await.unwrap()))
    }
}

async fn connect(tunnel: &Arc<FakeTunnel>, url: &str) -> Result<(Client, Route), DbError> {
    let mut config: Config = url.parse().unwrap();
    config.ssl_mode(SslMode::Require);
    let tunnel: Arc<dyn StreamConnector> = tunnel.clone();
    let (client, connection, route) =
        Route::through(&config, tunnel, fake_server::client_tls()).await?;
    tokio::spawn(connection);
    Ok((client, route))
}

#[tokio::test]
async fn cancelling_takes_the_same_tunnel_with_the_same_verified_tls() {
    let tunnel = FakeTunnel::start().await;
    let url = "postgres://ana@db.interna.test:6000/app?hostaddr=10.0.0.5";
    let (client, route) = connect(&tunnel, url).await.unwrap();

    let token = client.cancel_token();
    let cancelling = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        route.cancel(&token, &Arc::default()).await.unwrap();
    };
    let both = async { tokio::join!(client.simple_query("SELECT 1"), cancelling) };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(5), both)
        .await
        .unwrap();
    let code = result.unwrap_err().code().cloned();
    assert_eq!(code, Some(SqlState::QUERY_CANCELED));
    assert_eq!(tunnel.opened(), ["10.0.0.5:6000", "10.0.0.5:6000"]);
}

#[tokio::test]
async fn a_valid_certificate_of_another_server_is_rejected() {
    let tunnel = FakeTunnel::start().await;
    let result = connect(&tunnel, "postgres://ana@otra.interna.test/app").await;
    let error = result.err().unwrap();
    // The user needs the names to find the mistake, but they stay out of the reason, which is
    // what everybody else gets.
    let message = error.to_string();
    assert!(message.contains("otra.interna.test"), "{message}");
    let DbError::Certificate { reason, .. } = error else {
        panic!("{message}");
    };
    assert!(reason.contains("otro servidor"), "{reason}");
    assert!(!reason.contains("interna.test"), "{reason}");
}

#[tokio::test]
async fn the_next_server_is_tried_and_the_last_failure_explained() {
    let tunnel = FakeTunnel::start().await;
    let url = "postgres://ana@caido:1,db.interna.test:2/app";
    connect(&tunnel, url).await.unwrap();
    assert_eq!(tunnel.opened(), ["caido:1", "db.interna.test:2"]);

    let failure = connect(&tunnel, "postgres://ana@caido/app").await.err();
    assert!(
        matches!(failure, Some(DbError::Ssh(SshError::Destination { .. }))),
        "{failure:?}"
    );
}

/// The tunnel works but nobody answers at the other end.
#[derive(Default)]
struct MuteTunnel(Mutex<Vec<DuplexStream>>);

#[async_trait]
impl StreamConnector for MuteTunnel {
    async fn open(&self, _host: &str, _port: u16) -> Result<Box<dyn ByteStream>, SshError> {
        let (ours, theirs) = tokio::io::duplex(1024);
        self.0.lock().unwrap().push(theirs);
        Ok(Box::new(ours))
    }
}

#[tokio::test]
async fn a_server_that_does_not_answer_is_given_up_on() {
    let mut config: Config = "postgres://ana@db.interna.test/app".parse().unwrap();
    config.connect_timeout(Duration::from_millis(200));
    let tunnel = Arc::new(MuteTunnel::default());
    let connecting = Route::through(&config, tunnel, fake_server::client_tls());
    let result = tokio::time::timeout(Duration::from_secs(5), connecting).await;
    let message = result.unwrap().err().unwrap().to_string();
    assert!(message.contains("no respondió en 0.2 s"), "{message}");
}

/// Asks to cancel through `second`, and says whether the request may still get to the server.
async fn may_arrive<F>(second: impl FnOnce(TcpStream, TcpStream) -> F) -> bool
where
    F: Future<Output = std::io::Result<()>> + Send + 'static,
{
    let server = fake_server::start().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let url = format!(
        "postgres://ana@db.interna.test:{port}/app?hostaddr=127.0.0.1&sslmode=require\
         &connect_timeout=1"
    );
    let config = url.parse().unwrap();
    let accept = async {
        let near = listener.accept().await.unwrap().0;
        (near, TcpStream::connect(&server).await.unwrap())
    };
    let connecting = Route::direct(&config, fake_server::client_tls());
    let (route, ()) = tokio::join!(connecting, async {
        let (mut near, mut far) = accept.await;
        tokio::spawn(async move { tokio::io::copy_bidirectional(&mut near, &mut far).await });
    });
    let (client, connection, route) = route.unwrap();
    tokio::spawn(connection);
    let (token, may_arrive) = (client.cancel_token(), Arc::default());
    let (result, ()) = tokio::join!(route.cancel(&token, &may_arrive), async {
        let near = listener.accept().await.unwrap().0;
        let far = TcpStream::connect(&server).await.unwrap();
        tokio::spawn(second(near, far));
    });
    assert!(result.is_err());
    may_arrive.load(Ordering::SeqCst)
}

#[tokio::test]
async fn a_request_counts_only_from_when_it_is_written() {
    use tokio::io::{copy, split, AsyncReadExt, AsyncWriteExt};
    // There is no agreement on the encryption, so nothing is asked.
    let refused = may_arrive(|mut near, _| async move {
        near.read_u64().await?;
        near.write_all(b"N").await
    });
    assert!(!refused.await);
    let broken = may_arrive(|mut near, _| async move {
        near.read_u64().await?;
        near.write_all(b"Sand something else").await?;
        near.read_u8().await.map(|_| ())
    });
    assert!(!broken.await);
    // It is asked, but nobody says that it arrived.
    let unanswered = may_arrive(|near, far| async move {
        let ((mut near, mut answers), (mut from, mut to)) = (split(near), split(far));
        let _ = tokio::join!(copy(&mut near, &mut to), copy(&mut from, &mut answers));
        std::future::pending().await
    });
    assert!(unanswered.await);
}
