//! With the real engine, as only there a request to cancel travels on its own:
//! `DBCRAFT_TEST_PG_URL=postgres://user:pass@host:5432/db cargo test -p dbcraft-ui -- --ignored saving_edits`
use std::time::Duration;

use dbcraft_core::{DatabaseDriver, DatabaseSession, DbValue};
use dbcraft_postgres::PostgresDriver;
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
}

impl Console {
    async fn open(config: ConnectionConfig) -> Self {
        let mut registry = DriverRegistry::new();
        registry.register(PostgresDriver::new());
        let sessions = Arc::new(Sessions::new(registry));
        let session = sessions.registry().open_session(&config).await.unwrap();
        let epoch = sessions.activate(config, session).await;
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
        Self {
            sessions,
            epoch,
            tab_id: Uuid::new_v4(),
            other,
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
        let turn = self.sessions.start(self.tab_id).await;
        let sessions = &self.sessions;
        let saving = async {
            let saved = save_edits(self.epoch, self.tab_id, edits, sessions, &turn).await;
            sessions.finish(self.tab_id, &turn).await;
            saved
        };
        let asking = async {
            sleep(after).await;
            if let Some(asked) = sessions.cancel_tab(self.tab_id).await {
                asked.unwrap();
            }
        };
        tokio::join!(saving, asking).0
    }

    async fn saved(&mut self) -> usize {
        let sql = "SELECT count(*) FROM dbc_test_edits.t";
        let rows = self.other.execute(sql, QueryOptions::default()).await;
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
async fn saving_edits_stops_although_the_request_finds_nothing_running() {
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

/// Without anything in between, at any moment.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
async fn saving_edits_tells_what_was_saved() {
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
