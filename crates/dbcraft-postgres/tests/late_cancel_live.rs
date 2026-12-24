//! A request to cancel travels on a connection of its own, so it can reach the server when what
//! it was for has already ended. It must never stop what comes next. Ignored by default:
//! `DBCRAFT_TEST_PG_URL=postgres://user:pass@host:5432/db cargo test -p dbcraft-postgres --test late_cancel_live -- --ignored`
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use dbcraft_core::{
    ByteStream, CancelHandle, ConnectionConfig, DatabaseDriver, DatabaseSession, DbError, DbValue,
    ExecutionOutcome, QueryOptions, SshError, StreamConnector,
};
use dbcraft_postgres::PostgresDriver;
use tokio::io::{copy_bidirectional, AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;
use turn::Turn;

mod turn;

const CANCEL_REQUEST: [u8; 4] = 80_877_102u32.to_be_bytes();

type Session = Box<dyn DatabaseSession>;

fn config() -> ConnectionConfig {
    let url = std::env::var("DBCRAFT_TEST_PG_URL").expect("DBCRAFT_TEST_PG_URL is not set");
    let mut config = ConnectionConfig::postgres("live", "", 0, "", "", None);
    config.url = Some(url);
    config.move_url_password_to_secret();
    config
}

/// Passes everything on, but the requests to cancel wait until they are let through.
struct SlowRoad {
    address: String,
    config: ConnectionConfig,
    waiting: Arc<AtomicUsize>,
    allowed: Arc<Semaphore>,
}

impl SlowRoad {
    async fn open() -> Self {
        let mut config = config();
        let url = config.url.take().unwrap();
        let server = url.split('@').nth(1).unwrap().split('/').next().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        config.url = Some(url.replacen(server, &address, 1));
        let server = server.to_string();
        let waiting = Arc::new(AtomicUsize::new(0));
        let allowed = Arc::new(Semaphore::new(0));
        let (seen, permits) = (Arc::clone(&waiting), Arc::clone(&allowed));
        tokio::spawn(async move {
            while let Ok((near, _)) = listener.accept().await {
                let far = TcpStream::connect(&server).await.unwrap();
                tokio::spawn(relay(near, far, Arc::clone(&seen), Arc::clone(&permits)));
            }
        });
        Self {
            address,
            config,
            waiting,
            allowed,
        }
    }

    async fn session(&self, through_a_tunnel: bool) -> Session {
        let driver = PostgresDriver::new();
        let session = match through_a_tunnel {
            true => {
                let tunnel = Arc::new(Tunnel(self.address.clone()));
                driver.open_session_through(&self.config, tunnel).await
            }
            false => driver.open_session(&self.config).await,
        };
        session.unwrap()
    }

    async fn wait_for(&self, requests: usize) {
        let begin = Instant::now();
        while self.waiting.load(Ordering::SeqCst) < requests {
            assert!(begin.elapsed() < Duration::from_secs(5), "it never came");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    fn let_through_after(&self, wait: Duration) {
        let allowed = Arc::clone(&self.allowed);
        tokio::spawn(async move {
            tokio::time::sleep(wait).await;
            allowed.add_permits(1);
        });
    }
}

async fn relay(
    mut near: TcpStream,
    mut far: TcpStream,
    waiting: Arc<AtomicUsize>,
    allowed: Arc<Semaphore>,
) -> std::io::Result<()> {
    let mut start = [0; 8];
    near.read_exact(&mut start).await?;
    if start[4..] == CANCEL_REQUEST {
        waiting.fetch_add(1, Ordering::SeqCst);
        allowed.acquire().await.unwrap().forget();
    }
    far.write_all(&start).await?;
    copy_bidirectional(&mut near, &mut far).await.map(|_| ())
}

struct Tunnel(String);

#[async_trait]
impl StreamConnector for Tunnel {
    async fn open(&self, _: &str, _: u16) -> Result<Box<dyn ByteStream>, SshError> {
        Ok(Box::new(TcpStream::connect(&self.0).await.unwrap()))
    }
}

async fn run(session: &mut Session, sql: &str) -> Result<Option<DbValue>, DbError> {
    let outcome = session.execute(sql, QueryOptions::default()).await?;
    Ok(match outcome {
        ExecutionOutcome::Rows(found) => found.rows.value(0, 0),
        ExecutionOutcome::Affected { .. } => None,
    })
}

/// Cancels something that ends by itself before the request gets to the server.
async fn cancel_too_late(road: &SlowRoad, session: &mut Session, requests: usize) {
    let cancel = session.cancel_handle();
    let working = run(session, "SELECT pg_sleep(0.3)");
    tokio::spawn(async move { cancel.cancel().await });
    let (result, ()) = tokio::join!(working, road.wait_for(requests));
    result.expect("nobody could tell the server");
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn a_late_request_does_not_stop_what_comes_next() {
    let _turn = Turn::take();
    let mut other = PostgresDriver::new().open_session(&config()).await.unwrap();
    run(&mut other, "CREATE SCHEMA dbc_test_late")
        .await
        .unwrap();
    run(&mut other, "CREATE TABLE dbc_test_late.t (a text)")
        .await
        .unwrap();
    for through_a_tunnel in [false, true] {
        let road = SlowRoad::open().await;
        let mut session = road.session(through_a_tunnel).await;
        for (i, next) in [
            "SELECT pg_sleep(0.8)::text",
            "INSERT INTO dbc_test_late.t SELECT pg_sleep(0.8)::text",
            "INSERT INTO dbc_test_late.t SELECT pg_sleep(0.8)::text RETURNING a",
        ]
        .into_iter()
        .enumerate()
        {
            cancel_too_late(&road, &mut session, i + 1).await;
            road.let_through_after(Duration::from_millis(300));
            let result = run(&mut session, next).await;
            assert!(result.is_ok(), "{through_a_tunnel} {next}: {result:?}");
        }
    }
    let rows = run(&mut other, "SELECT count(*) FROM dbc_test_late.t").await;
    assert_eq!(rows.unwrap(), Some(DbValue::Int(4)));
}

/// Whoever cancels may stop waiting, as when a time limit runs out.
#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn nor_when_nobody_waits_for_the_request() {
    let _turn = Turn::take();
    let road = SlowRoad::open().await;
    let mut session = road.session(false).await;
    let cancel = session.cancel_handle();
    let impatient = async {
        let cancelling = tokio::time::timeout(Duration::from_millis(100), cancel.cancel());
        let _ = cancelling.await;
    };
    let (result, ()) = tokio::join!(run(&mut session, "SELECT pg_sleep(0.3)"), impatient);
    result.unwrap();
    road.wait_for(1).await;
    road.let_through_after(Duration::from_millis(300));
    let result = run(&mut session, "SELECT pg_sleep(0.8)").await;
    assert!(result.is_ok(), "{result:?}");
}

/// The second one arrives while what the first one stopped is being undone.
#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn insisting_does_not_leave_a_transaction_open() {
    let _turn = Turn::take();
    let road = SlowRoad::open().await;
    for read_only in [false, true] {
        let mut config = road.config.clone();
        config.read_only = read_only;
        let driver = PostgresDriver::new();
        let mut session = driver.open_session(&config).await.unwrap();
        for wait in [0, 1, 2, 5, 20, 100, 300] {
            let cancel = session.cancel_handle();
            let twice = async {
                tokio::time::sleep(Duration::from_millis(50)).await;
                let again = Arc::clone(&cancel);
                let both = tokio::spawn(async move { again.cancel().await });
                road.let_through_after(Duration::ZERO);
                road.let_through_after(Duration::from_millis(wait));
                cancel.cancel().await.unwrap();
                both.await.unwrap().unwrap();
            };
            let (result, ()) = tokio::join!(run(&mut session, "SELECT pg_sleep(9)"), twice);
            assert!(matches!(result, Err(DbError::Cancelled)), "{result:?}");
            let next = "SELECT (now() = statement_timestamp())::text";
            let next = run(&mut session, next).await;
            assert!(next.is_ok(), "{read_only} {wait}: {next:?}");
        }
    }
}

/// Without a proxy: what the server really does when both things happen at once.
#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn cancelling_at_the_very_end_only_stops_what_it_was_for() {
    let _turn = Turn::take();
    let mut session = PostgresDriver::new().open_session(&config()).await.unwrap();
    let mut cancelled = 0;
    for i in 0..300 {
        let cancel = session.cancel_handle();
        let asked = Arc::new(AtomicBool::new(false));
        let asking = Arc::clone(&asked);
        let request = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(i % 30)).await;
            asking.store(true, Ordering::SeqCst);
            cancel.cancel().await
        });
        match run(&mut session, "SELECT pg_sleep(0.02)").await {
            Err(DbError::Cancelled) => cancelled += 1,
            other => drop(other.unwrap()),
        }
        // Like the app, which does not ask for what it knows that has ended.
        if !asked.load(Ordering::SeqCst) {
            request.abort();
        }
        let next = run(&mut session, "SELECT pg_sleep(0.004)").await;
        assert!(next.is_ok(), "{i}: {next:?}");
        let _ = request.await;
    }
    println!("{cancelled} of 300 were in time");
}

/// What it costs, for the report.
#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL; measures"]
async fn measure_the_cost() {
    let _turn = Turn::take();
    let mut session = PostgresDriver::new().open_session(&config()).await.unwrap();
    let median = |mut times: Vec<Duration>| {
        times.sort();
        times[times.len() / 2]
    };
    let mut plain = Vec::new();
    for _ in 0..2000 {
        let begin = Instant::now();
        run(&mut session, "SELECT 1").await.unwrap();
        plain.push(begin.elapsed());
    }
    let (mut asking, mut whole) = (Vec::new(), Vec::new());
    for _ in 0..100 {
        let cancel: Arc<dyn CancelHandle> = session.cancel_handle();
        let request = async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            let begin = Instant::now();
            cancel.cancel().await.unwrap();
            (begin, begin.elapsed())
        };
        let (result, (begin, asked)) =
            tokio::join!(run(&mut session, "SELECT pg_sleep(5)"), request);
        assert!(matches!(result, Err(DbError::Cancelled)));
        asking.push(asked);
        run(&mut session, "SELECT 1").await.unwrap();
        whole.push(begin.elapsed());
    }
    println!("a query that nobody cancels: {:?}", median(plain));
    println!("asking to cancel: {:?}", median(asking));
    println!(
        "from asking until the next query has ended: {:?}",
        median(whole)
    );
}
