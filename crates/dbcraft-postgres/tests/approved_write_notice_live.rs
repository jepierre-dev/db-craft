//! How long the server keeps an approved change when the application leaves without a word, and what
//! that costs to the change and to the session: nothing. Ignored by default:
//! `DBCRAFT_TEST_PG_URL=postgres://user:pass@host:5432/db cargo test -p dbcraft-postgres --test approved_write_notice_live -- --ignored`
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dbcraft_core::{ConnectionConfig, DatabaseDriver};
use dbcraft_postgres::PostgresDriver;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use turn::Turn;
use writer::{approve, config, undone, Asked, Other, Outcome, LIMITS};

mod turn;
mod writer;

const START: &str = "1x 2y 3z";
/// Leaves in the table what the server had while the change ran.
const NOTE: &str = "INSERT INTO dbc_test_write.p \
                    SELECT 9, current_setting('client_connection_check_interval')";
const SET: &str = "'1000'";

/// As it is, or changing what sets the interval by something as long.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Server {
    AsItIs,
    /// It refuses the value with an error, as where the system cannot tell that a connection was
    /// closed.
    Refuses,
    /// It has no such setting, as before version 14.
    WithoutIt,
}

impl Server {
    fn hears(self, message: &mut [u8]) {
        let change = |message: &mut [u8], old: &str, new: &str| {
            assert_eq!(old.len(), new.len());
            let at = message.windows(old.len()).position(|w| w == old.as_bytes());
            message[at.unwrap()..][..old.len()].copy_from_slice(new.as_bytes());
        };
        if !message.windows(SET.len()).any(|w| w == SET.as_bytes()) {
            return;
        }
        let name = "'client_connection_check_interval'";
        match self {
            Self::AsItIs => {}
            Self::Refuses => change(message, SET, "'-100'"),
            Self::WithoutIt => change(message, name, "'client_connection_check_intervaX'"),
        }
    }
}

/// Between the application and the server. When the application leaves, it asks in the same session
/// what it was left with, unless a statement is still running.
struct Proxy {
    config: ConnectionConfig,
    left: Arc<Mutex<Option<String>>>,
}

impl Proxy {
    async fn new(server: Server, options: &str) -> Self {
        let mut config = config();
        let url = config.url.take().unwrap();
        let address = url.split('@').nth(1).unwrap().split('/').next().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let near = listener.local_addr().unwrap().to_string();
        let mark = if url.contains('?') { '&' } else { '?' };
        let url = url.replacen(address, &near, 1);
        config.url = Some(format!("{url}{mark}options={options}"));
        let address = address.to_string();
        let left = Arc::new(Mutex::new(None));
        let found = Arc::clone(&left);
        tokio::spawn(async move {
            let (near, _) = listener.accept().await.unwrap();
            let far = TcpStream::connect(&address).await.unwrap();
            relay(near, far, server, found).await;
        });
        Self { config, left }
    }

    async fn write(&self, sql: &str) -> Outcome {
        let driver = PostgresDriver::new();
        let writer = driver.open_writer(&self.config).await.unwrap();
        let yes = Arc::new(Asked(|| Ok(())));
        writer.write(approve(sql, LIMITS), yes).await
    }

    async fn left(&self) -> String {
        let begin = Instant::now();
        loop {
            if let Some(left) = self.left.lock().unwrap().take() {
                return left;
            }
            assert!(begin.elapsed() < Duration::from_secs(5), "it never left");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

async fn relay(
    mut near: TcpStream,
    mut far: TcpStream,
    server: Server,
    left: Arc<Mutex<Option<String>>>,
) {
    let (mut asked, mut answered) = (vec![0u8; 65536], vec![0u8; 65536]);
    loop {
        tokio::select! {
            n = near.read(&mut asked) => {
                let n = n.unwrap_or(0);
                // An `X` is the goodbye of the client, which would end the session.
                if n == 0 || asked[0] == b'X' {
                    break;
                }
                server.hears(&mut asked[..n]);
                far.write_all(&asked[..n]).await.unwrap();
            }
            n = far.read(&mut answered) => match n {
                Ok(n) if n > 0 => near.write_all(&answered[..n]).await.unwrap(),
                _ => return,
            }
        }
    }
    let sql = b"SELECT 'left=' || current_setting('client_connection_check_interval') || '.'\0";
    let mut message = vec![b'Q'];
    message.extend(u32::try_from(sql.len() + 4).unwrap().to_be_bytes());
    message.extend(sql);
    far.write_all(&message).await.unwrap();
    let mut text = String::new();
    while !text.contains("left=") {
        match far.read(&mut answered).await {
            Ok(n) if n > 0 => text.push_str(&String::from_utf8_lossy(&answered[..n])),
            _ => return,
        }
    }
    let value = text.split("left=").nth(1).and_then(|t| t.split('.').next());
    *left.lock().unwrap() = value.map(str::to_string);
}

#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn it_only_lasts_for_the_change_and_never_raises_what_there_was() {
    let _turn = Turn::take();
    for (before, meanwhile) in [
        ("0", "1s"),
        ("300", "300ms"),
        ("1000", "1s"),
        ("5000", "1s"),
    ] {
        let mut other = Other::with_tables().await;
        let options = format!("-c%20client_connection_check_interval={before}");
        let proxy = Proxy::new(Server::AsItIs, &options).await;
        proxy.write(NOTE).await.unwrap();
        assert_eq!(other.rows().await, format!("{START} 9{meanwhile}"));
        let after = match before {
            "0" => "0",
            "300" => "300ms",
            "1000" => "1s",
            _ => "5s",
        };
        assert_eq!(proxy.left().await, after, "saved");

        let proxy = Proxy::new(Server::AsItIs, &options).await;
        undone(
            proxy
                .write(&format!("{NOTE}; DELETE FROM dbc_test_write.no"))
                .await,
        );
        assert_eq!(proxy.left().await, after, "undone");
        other.run("DROP SCHEMA dbc_test_write CASCADE").await;
    }
}

/// A change never fails because of it.
#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn a_server_that_refuses_it_saves_the_change_all_the_same() {
    let _turn = Turn::take();
    for server in [Server::Refuses, Server::WithoutIt] {
        let mut other = Other::with_tables().await;
        let proxy = Proxy::new(server, "").await;
        // The limits are the same as without the error.
        let sql = "INSERT INTO dbc_test_write.p SELECT 9, concat_ws('/', \
                   current_setting('client_connection_check_interval'), \
                   current_setting('lock_timeout'), current_setting('statement_timeout'), \
                   current_setting('transaction_isolation'))";
        let report = proxy.write(sql).await.unwrap();
        assert_eq!(report.affected, [Some(1)], "{server:?}");
        let expected = format!("{START} 90/400ms/20s/read committed");
        assert_eq!(other.rows().await, expected, "{server:?}");

        // And it is still all or nothing.
        let proxy = Proxy::new(server, "").await;
        let sql = "DELETE FROM dbc_test_write.p; DELETE FROM dbc_test_write.no";
        assert_eq!(undone(proxy.write(sql).await).0, Some(1), "{server:?}");
        assert_eq!(other.rows().await, expected, "{server:?}");
        other.run("DROP SCHEMA dbc_test_write CASCADE").await;
    }
}

/// Without any request to cancel, as when the computer or the tunnel goes away.
#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn the_rows_are_free_soon_after_the_connection_is_cut() {
    let _turn = Turn::take();
    let mut other = Other::with_tables().await;
    let mut config = config();
    let url = config.url.take().unwrap();
    let address = url.split('@').nth(1).unwrap().split('/').next().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let near = listener.local_addr().unwrap().to_string();
    config.url = Some(url.replacen(address, &near, 1));
    let address = address.to_string();
    let relaying = tokio::spawn(async move {
        let (mut near, _) = listener.accept().await.unwrap();
        // Nobody else gets through: no request arrives.
        drop(listener);
        let mut far = TcpStream::connect(&address).await.unwrap();
        let _ = tokio::io::copy_bidirectional(&mut near, &mut far).await;
    });
    let writer = PostgresDriver::new().open_writer(&config).await.unwrap();
    let sql = "DELETE FROM dbc_test_write.p; \
               INSERT INTO dbc_test_write.p SELECT 9, pg_sleep(18)::text";
    let yes = Arc::new(Asked(|| Ok(())));
    let writing = tokio::spawn(writer.write(approve(sql, LIMITS), yes));
    let locks = "SELECT count(*)::text FROM pg_locks WHERE mode = 'RowExclusiveLock' \
                 AND relation = 'dbc_test_write.p'::regclass";
    // Before that, the server would notice by itself, because it would be listening.
    let asleep = "SELECT count(*)::text FROM pg_stat_activity \
                  WHERE wait_event = 'PgSleep' AND query LIKE '%dbc_test_write.p%'";
    while other.text(asleep).await == "0" {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    relaying.abort();
    let cut = Instant::now();
    let outcome = writing.await.unwrap();
    let is_so = matches!(&outcome, Err(dbcraft_core::WriteError::Unconfirmed(_)));
    assert!(is_so, "{outcome:?}");
    while other.text(locks).await != "0" {
        // The statement would go on for 18.
        assert!(cut.elapsed() < Duration::from_secs(10), "still locked");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    println!("free after {:?}", cut.elapsed());
    assert_eq!(other.rows().await, START);
}
