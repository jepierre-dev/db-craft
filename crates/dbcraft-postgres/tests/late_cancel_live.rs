//! A request to cancel travels on a connection of its own, so it can reach the server when what
//! it was for has already ended. It must never stop what comes next. Ignored by default:
//! `DBCRAFT_TEST_PG_URL=postgres://user:pass@host:5432/db cargo test -p dbcraft-postgres --test late_cancel_live -- --ignored`
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use dbcraft_core::{
    ByteStream, CancelHandle, ConnectionConfig, DatabaseDriver, DatabaseSession, DbError, DbValue,
    ExecutionOutcome, QueryOptions, SshError, StreamConnector, TxState,
};
use dbcraft_postgres::PostgresDriver;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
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
    /// For each `COMMIT`, whether there was a request on its way when it was sent.
    commits: Arc<Mutex<Vec<bool>>>,
    /// Makes the server refuse every `COMMIT`.
    spoils_commits: Arc<AtomicBool>,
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
        let road = Self {
            address,
            config,
            waiting,
            allowed,
            commits: Arc::default(),
            spoils_commits: Arc::default(),
        };
        let watcher = Watcher {
            seen: Arc::clone(&road.waiting),
            permits: Arc::clone(&road.allowed),
            arrived: Arc::default(),
            commits: Arc::clone(&road.commits),
            spoils_commits: Arc::clone(&road.spoils_commits),
        };
        tokio::spawn(async move {
            while let Ok((near, _)) = listener.accept().await {
                let far = TcpStream::connect(&server).await.unwrap();
                tokio::spawn(watcher.clone().relay(near, far));
            }
        });
        road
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

#[derive(Clone)]
struct Watcher {
    seen: Arc<AtomicUsize>,
    permits: Arc<Semaphore>,
    arrived: Arc<AtomicUsize>,
    commits: Arc<Mutex<Vec<bool>>>,
    spoils_commits: Arc<AtomicBool>,
}

impl Watcher {
    async fn relay(self, mut near: TcpStream, mut far: TcpStream) -> std::io::Result<()> {
        let mut start = [0; 8];
        near.read_exact(&mut start).await?;
        if start[4..] == CANCEL_REQUEST {
            self.seen.fetch_add(1, Ordering::SeqCst);
            self.permits.acquire().await.unwrap().forget();
            far.write_all(&start).await?;
            let mut rest = [0; 8];
            near.read_exact(&mut rest).await?;
            far.write_all(&rest).await?;
            // The server closes once it has dealt with it, and only then does the app know.
            while far.read(&mut rest).await.is_ok_and(|n| n > 0) {}
            self.arrived.fetch_add(1, Ordering::SeqCst);
            return Ok(());
        }
        far.write_all(&start).await?;
        let (mut asked, mut to_app) = near.split();
        let (mut answered, mut to_server) = far.split();
        let answers = tokio::io::copy(&mut answered, &mut to_app);
        let questions = async {
            let mut buffer = vec![0; 65_536];
            loop {
                let n = asked.read(&mut buffer).await?;
                if n == 0 {
                    return to_server.shutdown().await;
                }
                self.look(&mut buffer[..n]);
                to_server.write_all(&buffer[..n]).await?;
            }
        };
        tokio::try_join!(answers, questions).map(|_| ())
    }

    fn look(&self, asked: &mut [u8]) {
        const COMMIT: &[u8] = b"COMMIT\0";
        let Some(at) = asked.windows(COMMIT.len()).position(|w| w == COMMIT) else {
            return;
        };
        let is_any = self.seen.load(Ordering::SeqCst) > self.arrived.load(Ordering::SeqCst);
        self.commits.lock().unwrap().push(is_any);
        if self.spoils_commits.load(Ordering::SeqCst) {
            asked[at] = b'X';
        }
    }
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

/// Whoever stops waiting for a statement asks from the same task, without looking after it.
#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn asking_and_running_do_not_wait_for_each_other() {
    let _turn = Turn::take();
    let road = SlowRoad::open().await;
    let mut session = road.session(false).await;
    cancel_too_late(&road, &mut session, 1).await;
    road.let_through_after(Duration::from_millis(900));
    road.let_through_after(Duration::from_millis(1000));
    let cancel = session.cancel_handle();
    let work = async {
        let running = run(&mut session, "SELECT 1");
        tokio::pin!(running);
        loop {
            tokio::select! {
                result = &mut running => break result,
                () = tokio::time::sleep(Duration::from_millis(300)) => {
                    let _ = cancel.cancel().await;
                }
            }
        }
    };
    let result = tokio::time::timeout(Duration::from_secs(5), work).await;
    let result = result.expect("they wait for each other");
    assert!(matches!(result, Err(DbError::Cancelled)), "{result:?}");
    run(&mut session, "SELECT 1").await.unwrap();
}

/// A read-only connection ends by itself the transaction of each statement. What counts is that the
/// requests reach the server around that end, not how many there are in a time: when they are sent
/// depends on how long a statement takes now in this computer.
#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn cancelling_what_ends_its_own_transaction_leaves_nothing_open() {
    let _turn = Turn::take();
    let mut config = config();
    config.read_only = true;
    let mut session = PostgresDriver::new().open_session(&config).await.unwrap();
    let mut size = 200_000;
    let mut sql = String::new();
    let (mut cancelled, mut too_late, mut before) = (0, 0, 0);
    let mut whole = Duration::ZERO;
    for i in 0..1_500u32 {
        // The first of each round is let alone to measure it.
        let step = i % 30;
        if step == 0 {
            if i >= 300 && cancelled > 20 && too_late > 20 {
                break;
            }
            // It has to last longer than a request takes to arrive, and on a busy computer that
            // is more.
            if i > 0 && cancelled - before < 5 && size < 3_000_000 {
                size *= 2;
            }
            before = cancelled;
            sql = format!("EXPLAIN ANALYZE SELECT count(*) FROM generate_series(1, {size})");
            let begin = Instant::now();
            run(&mut session, &sql).await.unwrap();
            whole = begin.elapsed();
            continue;
        }
        let wait = whole * step / 25;
        let cancel = session.cancel_handle();
        // A timer would not be precise enough.
        let request = tokio::spawn(async move {
            let begin = Instant::now();
            while begin.elapsed() < wait {
                tokio::task::yield_now().await;
            }
            cancel.cancel().await
        });
        match run(&mut session, &sql).await {
            Err(DbError::Cancelled) => cancelled += 1,
            other => {
                other.unwrap();
                too_late += 1;
            }
        }
        request.await.unwrap().unwrap();
        let next = run(&mut session, "SELECT 1").await;
        assert!(next.is_ok(), "{i}: {next:?}");
    }
    println!("{cancelled} were in time, {too_late} were not, {size}");
    assert!(cancelled > 20 && too_late > 20, "{cancelled} {too_late}");
}

/// The same without luck: the statement has ended and the request is still on its way.
#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn its_own_transaction_is_not_ended_while_a_request_is_on_its_way() {
    let _turn = Turn::take();
    let mut road = SlowRoad::open().await;
    road.config.read_only = true;
    let mut session = road.session(false).await;
    // Not a `SELECT`: that one is read by parts, and makes sure afterwards that nothing is open.
    let sql = "EXPLAIN ANALYZE SELECT pg_sleep(0.1)";
    for i in 1..=3 {
        let cancel = session.cancel_handle();
        let asking = async {
            tokio::spawn(async move { cancel.cancel().await });
            road.wait_for(i).await;
            // The statement ends meanwhile, and there is time for a `COMMIT` that does not wait.
            tokio::time::sleep(Duration::from_millis(500)).await;
            road.let_through_after(Duration::ZERO);
        };
        let (result, ()) = tokio::join!(run(&mut session, sql), asking);
        result.expect("it had already ended");
        let commits = road.commits.lock().unwrap().clone();
        assert_eq!(commits, vec![false; i], "with a request on its way");
        assert_eq!(session.tx_state(), TxState::Idle);
    }
}

/// Somebody else may stop the `COMMIT`, as an administrator can. Here the server refuses it.
#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn if_it_cannot_be_ended_it_is_undone() {
    let _turn = Turn::take();
    let mut road = SlowRoad::open().await;
    road.config.read_only = true;
    let mut session = road.session(false).await;
    road.spoils_commits.store(true, Ordering::SeqCst);
    assert!(run(&mut session, "EXPLAIN SELECT 1").await.is_err());
    road.spoils_commits.store(false, Ordering::SeqCst);
    assert_eq!(road.commits.lock().unwrap().len(), 1);
    let next = run(&mut session, "SELECT 1").await;
    assert!(next.is_ok(), "{next:?}");
}

/// Giving up on a request does not bring it back.
#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn after_a_request_without_an_answer_the_session_is_given_up() {
    let _turn = Turn::take();
    let mut other = PostgresDriver::new().open_session(&config()).await.unwrap();
    for sql in [
        "CREATE SCHEMA dbc_test_late",
        "CREATE TABLE dbc_test_late.t (a text)",
    ] {
        run(&mut other, sql).await.unwrap();
    }
    for (through_a_tunnel, in_transaction) in [(false, true), (true, true), (true, false)] {
        let mut road = SlowRoad::open().await;
        let url = road.config.url.take().unwrap();
        road.config.url = Some(format!("{url}&connect_timeout=1"));
        let mut session = road.session(through_a_tunnel).await;
        if in_transaction {
            run(&mut session, "BEGIN").await.unwrap();
        }
        let insert = "INSERT INTO dbc_test_late.t VALUES ('x')";
        if in_transaction {
            run(&mut session, insert).await.unwrap();
        }
        cancel_too_late(&road, &mut session, 1).await;
        road.let_through_after(Duration::from_millis(1_500));
        // Nobody is told while nothing is asked.
        session.end_read().await.unwrap();
        for has_to_say in [in_transaction, false] {
            let error = run(&mut session, insert).await.unwrap_err();
            assert!(matches!(error, DbError::Connection(_)), "{error}");
            let text = error.to_string();
            assert!(text.contains("no se ha ejecutado"), "{text}");
            assert_eq!(text.contains("Había una transacción"), has_to_say, "{text}");
            assert_eq!(session.tx_state(), TxState::Idle);
        }
        // It has let go of everything, and nothing of it was saved.
        let locks = "SET lock_timeout = '5s'";
        run(&mut other, locks).await.unwrap();
        run(&mut other, "ALTER TABLE dbc_test_late.t ADD b int")
            .await
            .unwrap();
        run(&mut other, "ALTER TABLE dbc_test_late.t DROP b")
            .await
            .unwrap();
        let rows = run(&mut other, "SELECT count(*) FROM dbc_test_late.t").await;
        assert_eq!(rows.unwrap(), Some(DbValue::Int(0)));
    }
}

/// The application asks for the path on its own, and nobody sees its error.
#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn a_lost_transaction_is_told_although_somebody_drops_the_error() {
    let _turn = Turn::take();
    let mut road = SlowRoad::open().await;
    let url = road.config.url.take().unwrap();
    road.config.url = Some(format!("{url}&connect_timeout=1"));
    let mut session = road.session(false).await;
    run(&mut session, "BEGIN").await.unwrap();
    cancel_too_late(&road, &mut session, 1).await;
    for _ in 0..2 {
        assert!(session.search_path().await.is_err());
        session.end_read().await.unwrap();
    }
    for has_to_say in [true, false] {
        let error = run(&mut session, "SELECT 1").await.unwrap_err();
        assert!(matches!(error, DbError::Connection(_)), "{error}");
        let text = error.to_string();
        assert_eq!(text.contains("Había una transacción"), has_to_say, "{text}");
    }
}

/// The server has nothing to stop yet, so it would forget it.
#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn cancelling_what_waits_for_an_older_request_is_not_lost() {
    let _turn = Turn::take();
    let ask_twice = |road: &SlowRoad, session: &Session| {
        road.let_through_after(Duration::from_millis(600));
        road.let_through_after(Duration::from_millis(700));
        let cancel = session.cancel_handle();
        async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            cancel.cancel().await.unwrap();
        }
    };
    let road = SlowRoad::open().await;
    let mut session = road.session(false).await;
    cancel_too_late(&road, &mut session, 1).await;
    let asking = ask_twice(&road, &session);
    let (result, ()) = tokio::join!(run(&mut session, "SELECT 1"), asking);
    assert!(matches!(result, Err(DbError::Cancelled)), "{result:?}");
    run(&mut session, "SELECT 1").await.unwrap();

    // The next page of a read, in a transaction of its own and in one of the user.
    for in_transaction in [false, true] {
        let road = SlowRoad::open().await;
        let mut session = road.session(false).await;
        if in_transaction {
            run(&mut session, "BEGIN").await.unwrap();
        }
        let first = session.cancel_handle();
        let options = QueryOptions {
            max_rows: 2,
            keep_open: Some(Duration::from_secs(30)),
            ..QueryOptions::default()
        };
        let sql = "SELECT g, pg_sleep(0.1)::text FROM generate_series(1, 9) g";
        let reading = session.execute(sql, options);
        tokio::spawn(async move { first.cancel().await });
        let (page, ()) = tokio::join!(reading, road.wait_for(1));
        let ExecutionOutcome::Rows(page) = page.unwrap() else {
            panic!("expected rows");
        };
        let asking = ask_twice(&road, &session);
        let more = session.fetch_more(page.more.unwrap().id, 2);
        let (result, ()) = tokio::join!(more, asking);
        let result = result.map(|page| page.rows.len());
        assert!(matches!(result, Err(DbError::Cancelled)), "{result:?}");
        run(&mut session, "SELECT 1").await.unwrap();
        assert_eq!(session.tx_state() == TxState::InTransaction, in_transaction);
    }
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
        // With the computer busy it may get there before the query has started, between two of the
        // messages that prepare it. The server forgets it, and there is nothing to measure.
        if result.is_ok() {
            continue;
        }
        assert!(matches!(result, Err(DbError::Cancelled)), "{result:?}");
        asking.push(asked);
        run(&mut session, "SELECT 1").await.unwrap();
        whole.push(begin.elapsed());
    }
    assert!(asking.len() > 50, "only {} were cancelled", asking.len());
    println!("a query that nobody cancels: {:?}", median(plain));
    println!("asking to cancel: {:?}", median(asking));
    println!(
        "from asking until the next query has ended: {:?}",
        median(whole)
    );
}
