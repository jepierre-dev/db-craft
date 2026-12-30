//! Cancelling an approved change when it is almost over. A request travels on a connection of its
//! own and stops whatever it finds, so while one is on its way nothing else may be sent, least of
//! all the `COMMIT`. Ignored by default:
//! `DBCRAFT_TEST_PG_URL=postgres://user:pass@host:5432/db cargo test -p dbcraft-postgres --test approved_write_late_live -- --ignored`
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dbcraft_core::{ConnectionConfig, DatabaseDriver, DbError, WriteError, WriteSession};
use dbcraft_postgres::PostgresDriver;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, Semaphore};
use turn::Turn;
use writer::{approve, config, undone, Asked, Other, Outcome, LIMITS};

mod turn;
mod writer;

const START: &str = "1x 2y 3z";
const DELETE: &str = "DELETE FROM dbc_test_write.p";
/// How long the app waits for each request: the `connect_timeout` of `Road`.
const REQUEST_LIMIT: Duration = Duration::from_secs(1);
const CANCEL_REQUEST: [u8; 4] = 80_877_102u32.to_be_bytes();

#[derive(Clone, Copy, Debug, PartialEq)]
enum Seen {
    Statement,
    Commit,
    Rollback,
    /// A request to cancel has left.
    Request,
    /// The server has dealt with it.
    Arrived,
}

/// Passes everything on, but the requests to cancel and the `COMMIT` wait until they may.
#[derive(Clone)]
struct Road {
    config: ConnectionConfig,
    seen: Arc<Mutex<Vec<Seen>>>,
    requests: Arc<Semaphore>,
    commits: Arc<Semaphore>,
    /// Until it is notified, new connections are accepted.
    closed: Arc<Notify>,
}

impl Road {
    async fn open() -> Self {
        let mut config = config();
        let url = config.url.take().unwrap();
        let server = url.split('@').nth(1).unwrap().split('/').next().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let near = listener.local_addr().unwrap().to_string();
        let mark = if url.contains('?') { '&' } else { '?' };
        let url = url.replacen(server, &near, 1);
        config.url = Some(format!(
            "{url}{mark}connect_timeout={}",
            REQUEST_LIMIT.as_secs()
        ));
        let road = Self {
            config,
            seen: Arc::default(),
            requests: Arc::new(Semaphore::new(0)),
            commits: Arc::new(Semaphore::new(0)),
            closed: Arc::default(),
        };
        let (server, relay) = (server.to_string(), road.clone());
        tokio::spawn(async move {
            loop {
                let near = tokio::select! {
                    accepted = listener.accept() => accepted.unwrap().0,
                    () = relay.closed.notified() => return,
                };
                let far = TcpStream::connect(&server).await.unwrap();
                let relay = relay.clone();
                tokio::spawn(async move { relay.pass(near, far).await });
            }
        });
        road
    }

    async fn pass(self, mut near: TcpStream, mut far: TcpStream) -> std::io::Result<()> {
        let (mut asked, mut answered) = (vec![0u8; 65536], vec![0u8; 65536]);
        loop {
            tokio::select! {
                n = near.read(&mut asked) => {
                    let asked = &asked[..n?];
                    let has = |text: &[u8]| asked.windows(text.len()).any(|w| w == text);
                    if asked.is_empty() {
                        return Ok(());
                    } else if asked.get(4..8) == Some(&CANCEL_REQUEST) {
                        self.see(Seen::Request);
                        self.requests.acquire().await.unwrap().forget();
                        far.write_all(asked).await?;
                        while far.read(&mut answered).await.is_ok_and(|n| n > 0) {}
                        self.see(Seen::Arrived);
                        return Ok(());
                    } else if has(b"COMMIT\0") {
                        self.see(Seen::Commit);
                        self.commits.acquire().await.unwrap().forget();
                    } else {
                        let rollback = has(b"ROLLBACK\0");
                        self.see(if rollback { Seen::Rollback } else { Seen::Statement });
                    }
                    far.write_all(asked).await?;
                }
                n = far.read(&mut answered) => {
                    let n = n?;
                    if n == 0 {
                        return Ok(());
                    }
                    near.write_all(&answered[..n]).await?;
                }
            }
        }
    }

    fn see(&self, what: Seen) {
        self.seen.lock().unwrap().push(what);
    }

    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }

    async fn wait_for(&self, what: Seen) {
        let begin = Instant::now();
        while !self.seen().contains(&what) {
            assert!(begin.elapsed() < Duration::from_secs(5), "never: {what:?}");
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    }

    async fn writer(&self) -> Box<dyn WriteSession> {
        let driver = PostgresDriver::new();
        driver.open_writer(&self.config).await.unwrap()
    }

    /// From the first request until the last one has arrived.
    #[track_caller]
    fn assert_nothing_was_sent_meanwhile(&self) {
        let mut on_their_way = 0;
        for what in self.seen() {
            match what {
                Seen::Request => on_their_way += 1,
                Seen::Arrived => on_their_way -= 1,
                _ => assert_eq!(on_their_way, 0, "{:?}", self.seen()),
            }
        }
    }
}

/// Until the server has closed every transaction that wrote in `p`: whoever closes a session is not
/// told when that happens.
async fn wait_until_nobody_writes(other: &mut Other) {
    let begin = Instant::now();
    let sql = "SELECT count(*)::text FROM pg_locks WHERE mode = 'RowExclusiveLock' \
               AND relation = 'dbc_test_write.p'::regclass";
    while other.text(sql).await != "0" {
        assert!(begin.elapsed() < Duration::from_secs(15), "still open");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Why nothing was saved, and whether the server confirmed that it was undone.
fn not_saved(outcome: Outcome) -> (DbError, bool) {
    match outcome {
        Err(WriteError::Unconfirmed(error)) => (undone(Err(*error)).1, false),
        outcome => (undone(outcome).1, true),
    }
}

fn slow() -> String {
    let insert = "INSERT INTO dbc_test_write.p SELECT 9, pg_sleep(30)::text";
    format!("{DELETE}; {insert}")
}

/// Like the application, which insists until it ends. The `ROLLBACK` can only be missing if the
/// request took longer than its limit, as on a busy computer. Then it is not known whether it will
/// still arrive, and the session is closed instead.
#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn nothing_is_sent_while_a_request_is_on_its_way() {
    let _turn = Turn::take();
    let mut other = Other::with_tables().await;
    for wait in [0, 30, 300, 800] {
        let road = Road::open().await;
        let session = road.writer().await;
        let cancel = session.cancel_handle();
        let yes = Arc::new(Asked(|| Ok(())));
        let writing = tokio::spawn(session.write(approve(&slow(), LIMITS), yes));
        tokio::time::sleep(Duration::from_millis(200)).await;
        let asked = Instant::now();
        let insisting = tokio::spawn(async move {
            loop {
                let again = Arc::clone(&cancel);
                tokio::spawn(async move { again.cancel().await });
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        });
        road.wait_for(Seen::Request).await;
        tokio::time::sleep(Duration::from_millis(wait)).await;
        let requests = Arc::clone(&road.requests);
        let letting = tokio::spawn(async move {
            loop {
                requests.add_permits(1);
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        });
        let (error, is_confirmed) = not_saved(writing.await.unwrap());
        let took = asked.elapsed();
        assert!(matches!(error, DbError::Cancelled), "{error:?}");
        insisting.abort();
        // Nothing is open either, once the last request has arrived.
        wait_until_nobody_writes(&mut other).await;
        letting.abort();
        road.assert_nothing_was_sent_meanwhile();
        if took < REQUEST_LIMIT || road.seen().contains(&Seen::Rollback) {
            assert_eq!(road.seen().last(), Some(&Seen::Rollback), "{wait}");
        }
        assert!(road.seen().contains(&Seen::Rollback) || !is_confirmed);
        assert!(!road.seen().contains(&Seen::Commit));
        assert_eq!(other.rows().await, START, "{wait}");
    }
}

/// There is nothing left to stop in the server, only the `COMMIT` not to send.
#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn cancelled_after_the_last_statement_it_is_not_saved() {
    let _turn = Turn::take();
    let mut other = Other::with_tables().await;
    for allowed in [true, false] {
        let road = Road::open().await;
        road.requests.add_permits(10);
        road.commits.add_permits(1);
        let session = road.writer().await;
        let cancel = session.cancel_handle();
        let runtime = tokio::runtime::Handle::current();
        let permit = Arc::new(Asked(move || {
            let cancel = Arc::clone(&cancel);
            runtime.spawn(async move { cancel.cancel().await });
            match allowed {
                true => {
                    std::thread::sleep(Duration::from_millis(100));
                    Ok(())
                }
                false => Err("no".to_string()),
            }
        }));
        let outcome = session.write(approve(DELETE, LIMITS), permit).await;
        assert!(outcome.is_err(), "{outcome:?}");
        road.assert_nothing_was_sent_meanwhile();
        assert!(!road.seen().contains(&Seen::Commit), "{:?}", road.seen());
        assert_eq!(other.rows().await, START);
    }
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn once_the_commit_has_left_nothing_can_stop_it() {
    let _turn = Turn::take();
    let mut other = Other::with_tables().await;
    let road = Road::open().await;
    road.requests.add_permits(10);
    let session = road.writer().await;
    let cancel = session.cancel_handle();
    let yes = Arc::new(Asked(|| Ok(())));
    let sql = format!("{DELETE} WHERE id = 1");
    let writing = tokio::spawn(session.write(approve(&sql, LIMITS), yes));
    road.wait_for(Seen::Commit).await;
    let _ = tokio::time::timeout(Duration::from_millis(300), cancel.cancel()).await;
    road.commits.add_permits(1);
    let report = writing.await.unwrap().unwrap();
    assert_eq!(report.affected, [Some(1)]);
    assert!(!road.seen().contains(&Seen::Request), "{:?}", road.seen());
    assert_eq!(other.rows().await, "2y 3z");
}

/// It is not known whether it will still arrive, so that session is not used for anything else.
/// Without a `COMMIT`, closing it is enough to know that nothing was saved.
#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn a_request_that_gets_lost_sends_nothing_after_it() {
    let _turn = Turn::take();
    let mut other = Other::with_tables().await;
    let road = Road::open().await;
    let session = road.writer().await;
    let cancel = session.cancel_handle();
    let yes = Arc::new(Asked(|| Ok(())));
    let writing = tokio::spawn(session.write(approve(&slow(), LIMITS), yes));
    tokio::time::sleep(Duration::from_millis(200)).await;
    let asking = tokio::spawn(async move { cancel.cancel().await });
    let (error, is_confirmed) = not_saved(writing.await.unwrap());
    assert!(matches!(error, DbError::Cancelled), "{error:?}");
    assert!(!is_confirmed);
    let _ = asking.await;
    assert!(road.seen().contains(&Seen::Request));
    road.assert_nothing_was_sent_meanwhile();
    // Late, but it gets there.
    road.requests.add_permits(100);
    road.wait_for(Seen::Arrived).await;
    assert!(!road.seen().contains(&Seen::Rollback), "{:?}", road.seen());
    wait_until_nobody_writes(&mut other).await;
    assert_eq!(other.rows().await, START);
}

/// Not even that keeps the change, nor whoever waits for it.
#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn if_the_server_cannot_be_asked_it_is_undone_all_the_same() {
    let _turn = Turn::take();
    let mut other = Other::with_tables().await;
    let road = Road::open().await;
    let session = road.writer().await;
    let cancel = session.cancel_handle();
    let yes = Arc::new(Asked(|| Ok(())));
    let writing = tokio::spawn(session.write(approve(&slow(), LIMITS), yes));
    tokio::time::sleep(Duration::from_millis(200)).await;
    road.closed.notify_one();
    let begin = Instant::now();
    cancel.cancel().await.unwrap();
    let (error, is_confirmed) = not_saved(writing.await.unwrap());
    assert!(matches!(error, DbError::Cancelled), "{error:?}");
    assert!(!is_confirmed);
    assert!(begin.elapsed() < Duration::from_secs(4));
    assert!(!road.seen().contains(&Seen::Request));
    assert!(!road.seen().contains(&Seen::Commit));
    assert_eq!(other.rows().await, START);
}

/// Without a proxy: whatever the moment, what is said is what happened.
#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn cancelling_at_the_very_end_never_lies() {
    let _turn = Turn::take();
    let mut other = Other::with_tables().await;
    let (mut saved, mut cancelled) = (0, 0);
    let mut whole = Duration::ZERO;
    let sql = "INSERT INTO dbc_test_write.p SELECT 4, pg_sleep(0.01)::text";
    for i in 0..150u32 {
        let session = PostgresDriver::new().open_writer(&config()).await.unwrap();
        let cancel = session.cancel_handle();
        // From the start to a while after the end, as long as it takes now in this computer: the
        // first of each round is let alone to measure it.
        let step = i % 30;
        let after = match step {
            0 => Duration::from_secs(60),
            _ => whole * step / 20,
        };
        let begin = Instant::now();
        let request = tokio::spawn(async move {
            tokio::time::sleep(after).await;
            cancel.cancel().await
        });
        let yes = Arc::new(Asked(|| Ok(())));
        match session.write(approve(sql, LIMITS), yes).await {
            Ok(_) => saved += 1,
            outcome => {
                assert!(matches!(not_saved(outcome).0, DbError::Cancelled), "{i}");
                cancelled += 1;
            }
        }
        if step == 0 {
            whole = begin.elapsed();
            request.abort();
        }
        let _ = request.await;
        let count = "SELECT (count(*) - 3)::text FROM dbc_test_write.p";
        assert_eq!(other.text(count).await, saved.to_string(), "{i}");
    }
    assert!(saved > 5 && cancelled > 0, "{saved} {cancelled}");
    println!("{saved} saved, {cancelled} cancelled");
}
