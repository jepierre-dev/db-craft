//! A GitHub of our own, with TLS, for the whole flow. It listens on this computer only.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rustls::crypto::aws_lc_rs::default_provider;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{RootCertStore, ServerConfig};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio_rustls::TlsAcceptor;

/// Of the three hosts of GitHub that are used. Self-signed for a hundred years with
/// `openssl req -x509`.
const CERTIFICATE: &[u8] = include_bytes!("../fixtures/server_cert.der");
const KEY: &[u8] = include_bytes!("../fixtures/server_key.der");

#[derive(Clone, Default)]
pub struct Answer {
    pub status: u16,
    pub location: Option<String>,
    pub retry_after: Option<u64>,
    pub body: Vec<u8>,
    pub chunked: bool,
    /// Hangs up after this many bytes of the body.
    pub cut_at: Option<usize>,
    /// Stops sending after this many bytes, without hanging up.
    pub stop_at: Option<usize>,
    /// Sends a few bytes at a time, for ever as far as anybody can wait.
    pub trickles: bool,
}

impl Answer {
    pub fn ok(body: impl Into<Vec<u8>>) -> Self {
        Self {
            status: 200,
            body: body.into(),
            ..Self::default()
        }
    }

    pub fn status(status: u16) -> Self {
        Self {
            status,
            ..Self::default()
        }
    }

    pub fn redirect(to: &str) -> Self {
        Self {
            status: 302,
            location: Some(to.to_string()),
            ..Self::default()
        }
    }
}

type Respond = dyn Fn(&str) -> Answer + Send + Sync;

pub struct Server {
    pub address: SocketAddr,
    /// Everything it was asked, headers included.
    requests: Arc<Mutex<Vec<String>>>,
    _stop: oneshot::Sender<()>,
}

impl Server {
    /// `respond` gets `host/path`.
    pub fn start(respond: impl Fn(&str) -> Answer + Send + Sync + 'static) -> Self {
        let (address_tx, address_rx) = std::sync::mpsc::channel();
        let (stop, stopped) = oneshot::channel::<()>();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        let respond: Arc<Respond> = Arc::new(respond);
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async move {
                let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
                address_tx.send(listener.local_addr().unwrap()).unwrap();
                let accept = async {
                    loop {
                        let (tcp, _) = listener.accept().await.unwrap();
                        let (respond, seen) = (Arc::clone(&respond), Arc::clone(&seen));
                        tokio::spawn(async move {
                            // The client hangs up when it does not like something.
                            let _ = attend(tcp, &*respond, &seen).await;
                        });
                    }
                };
                tokio::select! {
                    () = accept => {}
                    _ = stopped => {}
                }
            });
        });
        Self {
            address: address_rx.recv().unwrap(),
            requests,
            _stop: stop,
        }
    }

    pub fn roots() -> RootCertStore {
        let mut roots = RootCertStore::empty();
        roots.add(CertificateDer::from(CERTIFICATE)).unwrap();
        roots
    }

    pub fn certificate() -> &'static [u8] {
        CERTIFICATE
    }

    pub fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

async fn attend(
    tcp: tokio::net::TcpStream,
    respond: &Respond,
    seen: &Mutex<Vec<String>>,
) -> std::io::Result<()> {
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(KEY));
    let config = ServerConfig::builder_with_provider(Arc::new(default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![CertificateDer::from(CERTIFICATE)], key)
        .unwrap();
    let mut stream = BufReader::new(TlsAcceptor::from(Arc::new(config)).accept(tcp).await?);
    let mut request = String::new();
    while !request.ends_with("\r\n\r\n") {
        if stream.read_line(&mut request).await? == 0 {
            return Ok(());
        }
    }
    let path = request.split(' ').nth(1).unwrap().to_string();
    let host = request.split("Host: ").nth(1).unwrap();
    let host = host.split("\r\n").next().unwrap().to_string();
    seen.lock().unwrap().push(request);

    let answer = respond(&format!("{host}{path}"));
    let mut head = format!("HTTP/1.1 {} Whatever\r\n", answer.status);
    if let Some(location) = &answer.location {
        head += &format!("Location: {location}\r\n");
    }
    if let Some(seconds) = answer.retry_after {
        head += &format!("Retry-After: {seconds}\r\n");
    }
    head += &match answer.chunked {
        true => "Transfer-Encoding: chunked\r\n\r\n".to_string(),
        false => format!("content-length: {}\r\n\r\n", answer.body.len()),
    };
    stream.write_all(head.as_bytes()).await?;
    let end = answer
        .cut_at
        .or(answer.stop_at)
        .unwrap_or(answer.body.len());
    let size = if answer.trickles { 10 } else { 10_000 };
    for piece in answer.body[..end].chunks(size) {
        if answer.trickles {
            stream.flush().await?;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        if answer.chunked {
            let size = format!("{:x}\r\n", piece.len());
            stream.write_all(size.as_bytes()).await?;
        }
        stream.write_all(piece).await?;
        if answer.chunked {
            stream.write_all(b"\r\n").await?;
        }
    }
    stream.flush().await?;
    if answer.stop_at.is_some() {
        tokio::time::sleep(Duration::from_secs(600)).await;
    }
    if answer.chunked && answer.cut_at.is_none() {
        stream.write_all(b"0\r\n\r\n").await?;
    }
    stream.shutdown().await
}
