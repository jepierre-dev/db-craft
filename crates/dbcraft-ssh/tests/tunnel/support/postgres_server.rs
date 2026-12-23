use std::sync::Arc;

use rustls::crypto::aws_lc_rs;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{ClientConfig, RootCertStore, ServerConfig};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use tokio_postgres_rustls::MakeRustlsConnect;
use tokio_rustls::TlsAcceptor;

/// Name in the certificate. Self-signed for a hundred years with `openssl req -x509`.
pub const NAME: &str = "db.interna.test";
const CERTIFICATE: &[u8] = include_bytes!("../../fixtures/db_interna_cert.der");
const KEY: &[u8] = include_bytes!("../../fixtures/db_interna_key.der");

const SSL_REQUEST: u32 = 80_877_103;
const CANCEL_REQUEST: u32 = 80_877_102;
const BACKEND: [u8; 8] = [0, 0, 0, 7, 1, 2, 3, 4];

/// TLS client that only trusts the certificate of this server.
pub fn tls() -> MakeRustlsConnect {
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from(CERTIFICATE)).unwrap();
    let config = ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    MakeRustlsConnect::new(config)
}

/// Just enough PostgreSQL to log in over TLS and to run one query, which only ends when it is
/// cancelled. Returns its address.
pub async fn start() -> String {
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(KEY));
    let config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![CertificateDer::from(CERTIFICATE)], key)
        .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let cancelled = Arc::new(Notify::new());
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let (acceptor, cancelled) = (acceptor.clone(), Arc::clone(&cancelled));
            tokio::spawn(async move { serve(socket, acceptor, cancelled).await });
        }
    });
    address
}

async fn serve(
    mut socket: TcpStream,
    acceptor: TlsAcceptor,
    cancelled: Arc<Notify>,
) -> std::io::Result<()> {
    socket.read_u32().await?;
    assert_eq!(
        socket.read_u32().await?,
        SSL_REQUEST,
        "it must be encrypted"
    );
    socket.write_all(b"S").await?;
    let mut stream = acceptor.accept(socket).await?;

    let length = stream.read_u32().await? as usize;
    let mut startup = vec![0; length - 4];
    stream.read_exact(&mut startup).await?;
    if startup[..4] == CANCEL_REQUEST.to_be_bytes() {
        assert_eq!(startup[4..], BACKEND);
        cancelled.notify_one();
        return stream.shutdown().await;
    }
    let mut welcome = b"R\0\0\0\x08\0\0\0\0K\0\0\0\x0c".to_vec();
    welcome.extend(BACKEND);
    welcome.extend(b"Z\0\0\0\x05I");
    stream.write_all(&welcome).await?;
    stream.flush().await?;

    assert_eq!(stream.read_u8().await?, b'Q');
    cancelled.notified().await;
    let fields = b"SERROR\0C57014\0Mcancelada\0\0";
    let mut failure = vec![b'E'];
    failure.extend((fields.len() as u32 + 4).to_be_bytes());
    failure.extend(fields);
    failure.extend(b"Z\0\0\0\x05I");
    stream.write_all(&failure).await?;
    stream.flush().await?;
    let mut rest = Vec::new();
    stream.read_to_end(&mut rest).await.map(|_| ())
}
