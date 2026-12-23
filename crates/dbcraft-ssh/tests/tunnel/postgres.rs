use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use tokio_postgres::config::{Host, SslMode};
use tokio_postgres::error::SqlState;
use tokio_postgres::Config;

use crate::support::postgres_client::{Canceller, Route};
use crate::support::server::{Setup, TestServer};
use crate::support::{connect, postgres_server, soon};

async fn route(server: &TestServer, host: &str, port: u16) -> Route {
    Route {
        tunnel: Arc::new(connect(server).await),
        host: host.into(),
        port,
        tls: postgres_server::tls(),
    }
}

async fn assert_cancels(client: &tokio_postgres::Client, canceller: &Canceller, sql: &str) {
    let cancelling = async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        canceller.cancel().await.unwrap();
    };
    let (result, ()) = soon(async { tokio::join!(client.simple_query(sql), cancelling) }).await;
    let code = result.unwrap_err().code().cloned();
    assert_eq!(code, Some(SqlState::QUERY_CANCELED));
}

#[tokio::test]
async fn tls_is_verified_against_the_real_name_also_when_cancelling() {
    let address = postgres_server::start().await;
    let names = [postgres_server::NAME, "otra.interna.test"];
    let server = TestServer::start(Setup {
        names: names.map(|n| (n.to_string(), address.clone())).into(),
        ..Setup::default()
    })
    .await;
    let mut config = Config::new();
    config.user("ana").ssl_mode(SslMode::Require);

    let good = route(&server, postgres_server::NAME, 5432).await;
    let (client, canceller) = soon(good.connect(&config)).await.unwrap();
    assert_cancels(&client, &canceller, "SELECT 1").await;
    let opened = server
        .log()
        .iter()
        .filter(|e| e.starts_with("open"))
        .count();
    assert_eq!(opened, 2, "cancelling needs its own stream");

    // The same server under a name its certificate does not cover.
    let bad = route(&server, "otra.interna.test", 5432).await;
    let failure = soon(bad.connect(&config)).await.err().unwrap();
    let cause = failure.source().unwrap().to_string();
    assert!(cause.contains("not valid for name"), "{cause}");
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn query_and_cancel_on_a_real_server() {
    let url = std::env::var("DBCRAFT_TEST_PG_URL").expect("DBCRAFT_TEST_PG_URL is not set");
    let config: Config = url.parse().unwrap();
    let Some(Host::Tcp(host)) = config.get_hosts().first() else {
        panic!("the URL needs a host");
    };
    // Only the SSH server knows this name, so the query can't be getting there any other way.
    let port = config.get_ports()[0];
    let server = TestServer::start(Setup {
        names: HashMap::from([("pg.interna.test".to_string(), format!("{host}:{port}"))]),
        ..Setup::default()
    })
    .await;
    let route = route(&server, "pg.interna.test", port).await;
    let (client, canceller) = route.connect(&config).await.unwrap();

    let row = client
        .query_one(
            "SELECT current_database(), sum(n) FROM generate_series(1, 100000) n",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(Some(row.get::<_, &str>(0)), config.get_dbname());
    assert_eq!(row.get::<_, i64>(1), 5_000_050_000);
    assert_cancels(&client, &canceller, "SELECT pg_sleep(20)").await;

    drop((client, canceller, route));
    server.wait_until_idle().await;
}
