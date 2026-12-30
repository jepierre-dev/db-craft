//! Approved changes whose connection is cut at the `COMMIT`: nobody knows, and nothing is
//! repeated. Ignored by default:
//! `DBCRAFT_TEST_PG_URL=postgres://user:pass@host:5432/db cargo test -p dbcraft-postgres --test approved_write_cut_live -- --ignored`
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use dbcraft_core::{ConnectionConfig, DatabaseDriver, WriteError};
use dbcraft_postgres::PostgresDriver;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use turn::Turn;
use writer::{approve, config, undone, Asked, Other, Outcome, LIMITS};

mod turn;
mod writer;

const START: &str = "1x 2y 3z";
const INSERT: &str = "INSERT INTO dbc_test_write.p VALUES (4, 'new')";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Cut {
    /// The server saves it and the answer is lost.
    Answer,
    /// As a pooler that lost its server after it saved it.
    FatalAnswer,
    /// The server never gets to know.
    Request,
}

/// Passes everything on until the client sends `text`.
struct Proxy {
    config: ConnectionConfig,
    connections: Arc<AtomicUsize>,
    /// Times that `text` was sent.
    sent: Arc<AtomicUsize>,
}

impl Proxy {
    async fn cutting(text: &'static str, cut: Cut) -> Self {
        let mut config = config();
        let url = config.url.take().unwrap();
        let address = url.split('@').nth(1).unwrap().split('/').next().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let near = listener.local_addr().unwrap().to_string();
        config.url = Some(url.replacen(address, &near, 1));
        let address = address.to_string();
        let connections = Arc::new(AtomicUsize::new(0));
        let sent = Arc::new(AtomicUsize::new(0));
        let (opened, seen) = (Arc::clone(&connections), Arc::clone(&sent));
        tokio::spawn(async move {
            while let Ok((near, _)) = listener.accept().await {
                opened.fetch_add(1, Ordering::SeqCst);
                let far = TcpStream::connect(&address).await.unwrap();
                tokio::spawn(relay(near, far, text, cut, Arc::clone(&seen)));
            }
        });
        Self {
            config,
            connections,
            sent,
        }
    }

    async fn write(&self, sql: &str) -> Outcome {
        let driver = PostgresDriver::new();
        let writer = driver.open_writer(&self.config).await.unwrap();
        let yes = Arc::new(Asked(|| Ok(())));
        let writing = writer.write(approve(sql, LIMITS), yes);
        let outcome = tokio::time::timeout(Duration::from_secs(10), writing).await;
        outcome.expect("it never ended")
    }
}

async fn relay(
    mut near: TcpStream,
    mut far: TcpStream,
    text: &str,
    cut: Cut,
    sent: Arc<AtomicUsize>,
) -> Option<()> {
    let (mut asked, mut answered) = (vec![0u8; 65536], vec![0u8; 65536]);
    loop {
        tokio::select! {
            n = near.read(&mut asked) => {
                let asked = &asked[..n.ok().filter(|n| *n > 0)?];
                if !asked.windows(text.len()).any(|w| w == text.as_bytes()) {
                    far.write_all(asked).await.ok()?;
                    continue;
                }
                sent.fetch_add(1, Ordering::SeqCst);
                if cut == Cut::Request {
                    return None;
                }
                far.write_all(asked).await.ok()?;
                // Once it answers, it has done it.
                far.read(&mut answered).await.ok().filter(|n| *n > 0)?;
                if cut == Cut::FatalAnswer {
                    let fields = b"SFATAL\0VFATAL\0C08P01\0Mserver closed the connection\0\0";
                    let mut message = vec![b'E'];
                    message.extend(u32::try_from(fields.len() + 4).unwrap().to_be_bytes());
                    message.extend(fields);
                    near.write_all(&message).await.ok()?;
                }
                return None;
            }
            n = far.read(&mut answered) => {
                near.write_all(&answered[..n.ok().filter(|n| *n > 0)?]).await.ok()?;
            }
        }
    }
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn a_cut_at_the_commit_is_unknown_and_runs_once() {
    let _turn = Turn::take();
    let mut other = Other::with_tables().await;
    for (cut, rows) in [
        (Cut::Request, START),
        (Cut::Answer, "1x 2y 3z 4new"),
        (Cut::FatalAnswer, "1x 2y 3z 4new 4new"),
    ] {
        // Whole, because the transaction begins with `READ COMMITTED`.
        let proxy = Proxy::cutting("COMMIT\0", cut).await;
        let outcome = proxy.write(INSERT).await;
        assert!(
            matches!(outcome, Err(WriteError::Unknown(_))),
            "{cut:?}: {outcome:?}"
        );
        // Long enough for somebody to try again.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(proxy.sent.load(Ordering::SeqCst), 1, "{cut:?}");
        assert_eq!(proxy.connections.load(Ordering::SeqCst), 1, "{cut:?}");
        // The table has no key: each execution would leave one more row.
        assert_eq!(other.rows().await, rows, "{cut:?}");
    }
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn a_cut_before_the_commit_saves_nothing_for_sure() {
    let _turn = Turn::take();
    let mut other = Other::with_tables().await;
    for text in ["INSERT INTO", "SET CONSTRAINTS"] {
        for cut in [Cut::Request, Cut::Answer, Cut::FatalAnswer] {
            let proxy = Proxy::cutting(text, cut).await;
            // Nobody is left to confirm it.
            match proxy.write(INSERT).await {
                Err(WriteError::Unconfirmed(error)) => undone(Err(*error)),
                outcome => panic!("{text} {cut:?}: {outcome:?}"),
            };
            assert_eq!(proxy.sent.load(Ordering::SeqCst), 1, "{text} {cut:?}");
            assert_eq!(other.rows().await, START, "{text} {cut:?}");
        }
    }
}
