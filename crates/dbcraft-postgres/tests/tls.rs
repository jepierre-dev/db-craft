//! Encryption tests against real servers, ignored by default. They need:
//! - `DBCRAFT_TEST_PG_TLS_URL`: a server with TLS, addressed by a name its certificate covers.
//!   A server on this computer needs a name that is not local, because local ones are not
//!   verified by default: `postgres://user:password@pg.test:15433/db?hostaddr=127.0.0.1`.
//! - `DBCRAFT_TEST_PG_TLS_CA`: PEM file of the private authority that signed that certificate.
//! - `DBCRAFT_TEST_PG_URL`: a server without TLS.
use std::time::{Duration, Instant};

use dbcraft_core::{
    ConnectionConfig, DatabaseDriver, DatabaseSession, DbError, DbValue, ExecutionOutcome,
    QueryOptions, TlsMode,
};
use dbcraft_postgres::PostgresDriver;

fn config(variable: &str, tls: Option<TlsMode>) -> ConnectionConfig {
    let url = std::env::var(variable).unwrap_or_else(|_| panic!("{variable} is not set"));
    let mut cfg = ConnectionConfig::postgres("tls", "", 0, "", "", None);
    cfg.url = Some(url);
    cfg.tls = tls;
    cfg
}

async fn connect(cfg: &ConnectionConfig) -> Result<Box<dyn DatabaseSession>, DbError> {
    PostgresDriver::new().open_session(cfg).await
}

async fn is_encrypted(session: &mut dyn DatabaseSession) -> bool {
    let sql = "SELECT ssl FROM pg_stat_ssl WHERE pid = pg_backend_pid()";
    match session.execute(sql, QueryOptions::default()).await.unwrap() {
        ExecutionOutcome::Rows(rs) => rs.rows.value(0, 0) == Some(DbValue::Bool(true)),
        _ => panic!("expected rows"),
    }
}

/// One test on purpose: the trusted authorities come from an environment variable, which the
/// tests of a binary would share while running in parallel.
#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_TLS_URL, DBCRAFT_TEST_PG_TLS_CA and DBCRAFT_TEST_PG_URL"]
async fn encryption_does_what_each_mode_promises() {
    const TLS: &str = "DBCRAFT_TEST_PG_TLS_URL";
    const PLAIN: &str = "DBCRAFT_TEST_PG_URL";
    let error = |result: Result<Box<dyn DatabaseSession>, DbError>| match result {
        Ok(_) => panic!("the connection should have been rejected"),
        Err(err) => err.to_string(),
    };

    // A certificate nobody vouches for is rejected by default, even though TLS works.
    std::env::remove_var("SSL_CERT_FILE");
    let message = error(connect(&config(TLS, None)).await);
    assert!(message.contains("autoridad conocida"), "{message}");

    // The user can still accept it, and the traffic is encrypted.
    let mut session = connect(&config(TLS, Some(TlsMode::Encrypt))).await.unwrap();
    assert!(is_encrypted(session.as_mut()).await);
    let mut session = connect(&config(TLS, Some(TlsMode::Disable))).await.unwrap();
    assert!(!is_encrypted(session.as_mut()).await);

    // Once the system trusts the authority, the default works.
    std::env::set_var(
        "SSL_CERT_FILE",
        std::env::var("DBCRAFT_TEST_PG_TLS_CA").expect("DBCRAFT_TEST_PG_TLS_CA is not set"),
    );
    let mut session = connect(&config(TLS, None)).await.unwrap();
    assert!(is_encrypted(session.as_mut()).await);

    // Cancelling opens its own connection, which must be encrypted as well.
    let cancel = session.cancel_handle();
    let started = Instant::now();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        cancel.cancel().await.unwrap();
    });
    let result = session
        .execute("SELECT pg_sleep(20)", QueryOptions::default())
        .await;
    assert!(matches!(result, Err(DbError::Cancelled)));
    assert!(started.elapsed() < Duration::from_secs(5));

    // A valid certificate of another server is not enough.
    let mut other = config(TLS, None);
    let url = other.url.take().unwrap();
    let name = url.rsplit('@').next().unwrap().split(':').next().unwrap();
    let mut renamed = url.replacen(&format!("@{name}"), "@otro.test", 1);
    if !renamed.contains("hostaddr=") {
        renamed = format!("{renamed}?hostaddr={name}");
    }
    other.url = Some(renamed);
    let message = error(connect(&other).await);
    assert!(message.contains("otro servidor"), "{message}");

    // A server without TLS is only accepted when the user says so.
    let message = error(connect(&config(PLAIN, Some(TlsMode::Verify))).await);
    assert!(
        message.contains("no admite conexiones cifradas"),
        "{message}"
    );
    connect(&config(PLAIN, Some(TlsMode::Disable)))
        .await
        .unwrap();
}
