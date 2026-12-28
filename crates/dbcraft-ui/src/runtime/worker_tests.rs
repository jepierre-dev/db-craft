//! With the real engines. Only PostgreSQL's requests to cancel travel on their own, and it needs
//! `DBCRAFT_TEST_PG_URL=postgres://user:pass@host:5432/db cargo test -p dbcraft-ui -- --ignored postgres_saving`
use std::collections::HashMap;
use std::time::Duration;

use dbcraft_core::{DatabaseDriver, DatabaseSession, DbValue};
use dbcraft_postgres::PostgresDriver;
use dbcraft_sqlite::SqliteDriver;
use tokio::io::{copy_bidirectional, AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::sleep;

use super::*;
use crate::app::postgres_turn;

const CANCEL_REQUEST: [u8; 4] = 80_877_102_u32.to_be_bytes();

fn config() -> ConnectionConfig {
    let url = std::env::var("DBCRAFT_TEST_PG_URL").expect("DBCRAFT_TEST_PG_URL is not set");
    let mut config = ConnectionConfig::postgres("x", "", 0, "", "", None);
    config.url = Some(url);
    config
}

/// The same server, but the requests to cancel take `delay` to get there.
async fn slowly(delay: Duration) -> ConnectionConfig {
    async fn relay(mut near: TcpStream, to: String, delay: Duration) -> std::io::Result<()> {
        let mut far = TcpStream::connect(to).await?;
        let mut start = [0; 8];
        near.read_exact(&mut start).await?;
        if start[4..] == CANCEL_REQUEST {
            sleep(delay).await;
        }
        far.write_all(&start).await?;
        copy_bidirectional(&mut near, &mut far).await.map(|_| ())
    }
    let mut config = config();
    let url = config.url.take().unwrap();
    let server = url.split('@').nth(1).unwrap().split('/').next().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let near = listener.local_addr().unwrap().to_string();
    config.url = Some(url.replacen(server, &near, 1));
    let server = server.to_string();
    tokio::spawn(async move {
        while let Ok((near, _)) = listener.accept().await {
            tokio::spawn(relay(near, server.clone(), delay));
        }
    });
    config
}

struct Console {
    sessions: Arc<Sessions>,
    epoch: Epoch,
    tab_id: Uuid,
    /// Sees only what is saved.
    other: Box<dyn DatabaseSession>,
    table: &'static str,
}

impl Console {
    async fn open(config: ConnectionConfig) -> Self {
        let mut other = PostgresDriver::new()
            .open_session(&self::config())
            .await
            .unwrap();
        for sql in [
            "CREATE SCHEMA IF NOT EXISTS dbc_test_edits",
            "CREATE TABLE IF NOT EXISTS dbc_test_edits.t (a int)",
            "TRUNCATE dbc_test_edits.t",
        ] {
            other.execute(sql, QueryOptions::default()).await.unwrap();
        }
        Self::with(config, other, "dbc_test_edits.t").await
    }

    async fn with(
        config: ConnectionConfig,
        other: Box<dyn DatabaseSession>,
        table: &'static str,
    ) -> Self {
        let mut registry = DriverRegistry::new();
        registry.register(PostgresDriver::new());
        registry.register(SqliteDriver::new());
        let sessions = Arc::new(Sessions::new(registry));
        let session = sessions.registry().open_session(&config).await.unwrap();
        let epoch = sessions.activate(config, session).await;
        Self {
            sessions,
            epoch,
            tab_id: Uuid::new_v4(),
            other,
            table,
        }
    }

    async fn run(&self, sql: &str) {
        let turn = self.sessions.start(self.tab_id).await;
        let (epoch, tab, options) = (self.epoch, self.tab_id, QueryOptions::default());
        let done = execute(epoch, tab, sql, options, None, &self.sessions, &turn).await;
        self.sessions.finish(self.tab_id, &turn).await;
        done.result.unwrap_or_else(|e| panic!("{sql}: {e}"));
    }

    /// Like the user, who asks to cancel `after` a while.
    async fn save(
        &self,
        edits: &[String],
        after: Duration,
    ) -> (Result<usize, DbError>, Option<TxState>) {
        self.save_with(edits, sleep(after)).await
    }

    async fn save_with(
        &self,
        edits: &[String],
        after: impl std::future::Future<Output = ()>,
    ) -> (Result<usize, DbError>, Option<TxState>) {
        let turn = self.sessions.start(self.tab_id).await;
        let sessions = &self.sessions;
        let saving = async {
            let saved = save_edits(self.epoch, self.tab_id, edits, sessions, &turn).await;
            sessions.finish(self.tab_id, &turn).await;
            saved
        };
        let asking = async {
            after.await;
            if let Some(asked) = sessions.cancel_tab(self.tab_id).await {
                asked.unwrap();
            }
        };
        tokio::join!(saving, asking).0
    }

    /// Without anybody who cancels it.
    async fn save_whole(&self, edits: &[String]) -> Result<usize, DbError> {
        let turn = self.sessions.start(self.tab_id).await;
        let (epoch, tab_id) = (self.epoch, self.tab_id);
        let (saved, _) = save_edits(epoch, tab_id, edits, &self.sessions, &turn).await;
        self.sessions.finish(tab_id, &turn).await;
        saved
    }

    async fn saved(&mut self) -> usize {
        let sql = format!("SELECT count(*) FROM {}", self.table);
        let rows = self.other.execute(&sql, QueryOptions::default()).await;
        let ExecutionOutcome::Rows(found) = rows.unwrap() else {
            panic!("expected rows");
        };
        match found.rows.value(0, 0) {
            Some(DbValue::Int(count)) => count as usize,
            other => panic!("{other:?}"),
        }
    }
}

fn inserts(seconds: [f32; 3]) -> Vec<String> {
    let insert = |s| format!("INSERT INTO dbc_test_edits.t SELECT 1 FROM pg_sleep({s})");
    seconds.map(insert).to_vec()
}

/// It gets there when the edit it was for has ended and the next one has not started.
#[tokio::test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn postgres_saving_edits_stops_although_the_request_finds_nothing_running() {
    let _turn = postgres_turn::Turn::take();
    let mut console = Console::open(slowly(Duration::from_millis(700)).await).await;
    // With the session already open, so that it is the first edit what is running.
    console.run("SELECT 1").await;
    let after = Duration::from_millis(100);
    for edits in [
        &inserts([0.3, 0.0, 0.0])[..],
        &inserts([0.3, 0.0, 0.0])[..1],
    ] {
        let (result, tx_state) = console.save(edits, after).await;
        let told = result.expect_err("it was cancelled").to_string();
        assert!(told.contains("No se aplicó ningún cambio"), "{told}");
        assert_eq!(tx_state, Some(TxState::Idle));
        assert_eq!(console.saved().await, 0);
    }
    // In a transaction of the user only the edits are undone.
    console.run("BEGIN").await;
    console.run("INSERT INTO dbc_test_edits.t VALUES (9)").await;
    let (result, tx_state) = console.save(&inserts([0.3, 0.0, 0.0]), after).await;
    result.expect_err("it was cancelled");
    assert_eq!(tx_state, Some(TxState::InTransaction));
    console.run("COMMIT").await;
    assert_eq!(console.saved().await, 1);
}

/// The same server, but the first `lost` requests to cancel of each session find nothing to stop
/// there, as when they arrive between two of the messages of a query. The others take `delay` to
/// get there.
pub(crate) async fn losing(lost: usize, delay: Duration) -> ConnectionConfig {
    let mut config = config();
    let url = config.url.take().unwrap();
    let server = url.split('@').nth(1).unwrap().split('/').next().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let near = listener.local_addr().unwrap().to_string();
    config.url = Some(url.replacen(server, &near, 1));
    let server = server.to_string();
    let requests = Arc::new(std::sync::Mutex::new(HashMap::new()));
    tokio::spawn(async move {
        while let Ok((mut near, _)) = listener.accept().await {
            let (server, requests) = (server.clone(), Arc::clone(&requests));
            tokio::spawn(async move {
                let mut start = vec![0; 8];
                near.read_exact(&mut start).await?;
                if start[4..] == CANCEL_REQUEST {
                    let mut session = [0; 8];
                    near.read_exact(&mut session).await?;
                    start.extend(session);
                    let earlier = {
                        let mut requests = requests.lock().unwrap();
                        let count: &mut usize = requests.entry(session).or_default();
                        *count += 1;
                        *count - 1
                    };
                    // Closing it is how the server says that it has been told.
                    if earlier < lost {
                        return Ok(());
                    }
                    sleep(delay).await;
                }
                let mut far = TcpStream::connect(server).await?;
                far.write_all(&start).await?;
                copy_bidirectional(&mut near, &mut far).await.map(|_| ())
            });
        }
    });
    config
}

impl Console {
    /// Runs it and asks to cancel each time that `presses` says, from the start.
    async fn run_and_press(&self, sql: &str, presses: &[u64]) -> Result<(), DbError> {
        let turn = self.sessions.start(self.tab_id).await;
        let sessions = &self.sessions;
        let (epoch, tab, options) = (self.epoch, self.tab_id, QueryOptions::default());
        let working = async {
            let done = execute(epoch, tab, sql, options, None, sessions, &turn).await;
            sessions.finish(tab, &turn).await;
            done.result.map(|_| ())
        };
        let begin = tokio::time::Instant::now();
        let asking = presses.iter().map(|at| async move {
            tokio::time::sleep_until(begin + Duration::from_millis(*at)).await;
            // Nothing is there any more once it has ended.
            sessions.cancel_tab(tab).await.unwrap_or(Ok(())).unwrap();
        });
        tokio::join!(working, futures_util::future::join_all(asking)).0
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn postgres_is_asked_again_each_time_that_it_is_pressed() {
    let _turn = postgres_turn::Turn::take();
    let console = Console::open(losing(2, Duration::ZERO).await).await;
    console.run("SELECT 1").await;
    let begin = std::time::Instant::now();
    let presses = [100, 200, 300];
    let result = console.run_and_press("SELECT pg_sleep(20)", &presses).await;
    assert!(matches!(result, Err(DbError::Cancelled)), "{result:?}");
    assert!(begin.elapsed() < Duration::from_secs(10));
    console.run("SELECT 1").await;
}

/// Neither the ones that get there late, nor the ones that nobody was in time for.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn postgres_pressing_again_only_stops_what_it_was_for() {
    let _turn = postgres_turn::Turn::take();
    // It ends by itself, and then it is not told as cancelled.
    let mut console = Console::open(losing(2, Duration::from_millis(600)).await).await;
    console.run("SELECT 1").await;
    let short = "SELECT pg_sleep(0.4)";
    console.run_and_press(short, &[50, 150]).await.unwrap();
    for i in 1..=3 {
        // The last requests are on their way when it ends, and what comes next has to wait.
        console.run_and_press(short, &[50, 150, 250]).await.unwrap();
        let next = "INSERT INTO dbc_test_edits.t SELECT 1 FROM pg_sleep(0.7)";
        console.run(next).await;
        assert_eq!(console.saved().await, i);
    }

    // Without anything in between, at any moment around the end.
    let mut console = Console::open(config()).await;
    console.run("SELECT 1").await;
    let (mut ended, mut cancelled) = (0, 0);
    for i in 0..150 {
        let at = i % 30;
        let presses = [at, at + 1, at + 2, at + 4, at + 8];
        match console
            .run_and_press("SELECT pg_sleep(0.015)", &presses)
            .await
        {
            Ok(()) => ended += 1,
            Err(DbError::Cancelled) => cancelled += 1,
            Err(error) => panic!("{i}: {error}"),
        }
        console.run("INSERT INTO dbc_test_edits.t VALUES (1)").await;
        assert_eq!(console.saved().await, i as usize + 1);
    }
    println!("{ended} ended, {cancelled} cancelled");
    assert!(cancelled > 0);
}

/// Without anything in between, at any moment.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn postgres_saving_edits_tells_what_was_saved() {
    let _turn = postgres_turn::Turn::take();
    let mut console = Console::open(config()).await;
    console.run("SELECT 1").await;
    let edits = inserts([0.002, 0.0, 0.002]);
    let (mut expected, mut cancelled) = (0, 0);
    for i in 0..300 {
        let after = Duration::from_millis(i % 40);
        let (result, tx_state) = console.save(&edits, after).await;
        match result {
            Ok(count) => expected += count,
            Err(_) => cancelled += 1,
        }
        assert_eq!(tx_state, Some(TxState::Idle), "{i}");
        assert_eq!(console.saved().await, expected, "{i}");
    }
    println!("{cancelled} of 300 were cancelled");
    assert!(cancelled > 0 && expected > 0, "{cancelled} {expected}");
}

struct Folder(std::path::PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Folder {
    /// The console has to be dropped before the folder.
    async fn new() -> (Self, Console) {
        let name = format!("dbcraft-edits-{}", Uuid::new_v4());
        let folder = Self(std::env::temp_dir().join(name));
        std::fs::create_dir(&folder.0).unwrap();
        let path = folder.0.join("edits.db");
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch("CREATE TABLE t (a INTEGER)")
            .unwrap();
        let config = ConnectionConfig::sqlite_file("edits", path.to_string_lossy());
        let other = SqliteDriver::new().open_session(&config).await.unwrap();
        (folder, Console::with(config, other, "t").await)
    }
}

/// Each one saves a single row, after counting up to so many.
fn sqlite_inserts(counts: [u32; 3]) -> Vec<String> {
    let insert = |count| {
        format!(
            "INSERT INTO t SELECT max(i) FROM (WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL \
             SELECT i + 1 FROM n WHERE i < {count}) SELECT i FROM n)"
        )
    };
    counts.map(insert).to_vec()
}

const ENDLESS: u32 = 2_000_000_000;

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_the_edits_in_sqlite_undoes_them_all() {
    let (_folder, mut console) = Folder::new().await;
    console.run("SELECT 1").await;
    let after = Duration::from_millis(100);
    // Something has been changed already, and something is left to do.
    let edits = sqlite_inserts([1, ENDLESS, 1]);
    let (result, tx_state) = console.save(&edits, after).await;
    let told = result.expect_err("it was cancelled").to_string();
    assert!(told.contains("se canceló"), "{told}");
    // They were undone, and nothing else is said.
    assert!(!told.contains('\n'), "{told}");
    assert_eq!(tx_state, Some(TxState::Idle));
    assert_eq!(console.saved().await, 0);

    console.run("BEGIN").await;
    console.run("INSERT INTO t VALUES (9)").await;
    let (result, tx_state) = console.save(&edits, after).await;
    let told = result.expect_err("it was cancelled").to_string();
    assert!(told.contains("se canceló"), "{told}");
    // SQLite undoes all of it, and that is what is said.
    assert!(told.contains("la transacción entera"), "{told}");
    assert_eq!(tx_state, Some(TxState::Idle));
    assert_eq!(console.saved().await, 0);

    // Nothing is left over for the next ones.
    let (saved, _) = console.save(&edits[..1], Duration::from_secs(1)).await;
    assert_eq!(saved.unwrap(), 1);
    assert_eq!(console.saved().await, 1);
}

async fn wait_exactly(time: Duration) {
    let begin = std::time::Instant::now();
    while begin.elapsed() < time {
        tokio::task::yield_now().await;
    }
}

/// Also between two of them, when the engine has nothing to stop, and just after the end.
#[tokio::test(flavor = "multi_thread")]
async fn cancelling_the_edits_in_sqlite_tells_what_was_saved() {
    let (_folder, mut console) = Folder::new().await;
    console.run("SELECT 1").await;
    let edits = sqlite_inserts([5_000, 1, 5_000]);
    // How long a save takes, looked for all the time: other programs can make it change. A round
    // that is cancelled was too short for it, and one that finishes was too long.
    let mut end = Duration::from_millis(1);
    let (mut expected, mut finished, mut cancelled) = (0, 0, 0);
    for i in 0..200 {
        // Half of the rounds are around the end. The others go through all that comes before.
        let is_at_the_end = i % 2 == 0;
        let after = match is_at_the_end {
            true => end,
            false => end * (i * 37 % 100) / 100,
        };
        // The timer is too coarse for what lasts a few milliseconds.
        let (result, tx_state) = console.save_with(&edits, wait_exactly(after)).await;
        let is_saved = result.is_ok();
        match result {
            Ok(count) => {
                assert_eq!(count, edits.len(), "{i}");
                expected += count;
                finished += 1;
            }
            Err(err) => {
                assert!(err.to_string().contains("ancel"), "{i}: {err}");
                cancelled += 1;
            }
        }
        assert_eq!(tx_state, Some(TxState::Idle), "{i}");
        assert_eq!(console.saved().await, expected, "{i}");
        if is_at_the_end {
            end = if is_saved { end * 4 / 5 } else { end * 5 / 4 };
            assert!(end < Duration::from_secs(20), "no save ever finishes");
        }
        if !is_saved {
            // Nothing is left over from the cancellation: the next one always finishes.
            let saved = console.save_whole(&edits).await;
            assert_eq!(saved.expect("nobody cancelled it"), edits.len(), "{i}");
            expected += edits.len();
        }
    }
    println!("{cancelled} of 200 were cancelled");
    assert!(cancelled > 0 && finished > 0, "{cancelled} {finished}");
}
