//! Shared by every test that creates something in the PostgreSQL server of `DBCRAFT_TEST_PG_URL`,
//! also from other crates. Some compare the whole database, so they take turns, even if they
//! belong to different programs. Whatever is called `dbc_test_*` is removed before and after
//! each turn: a test that fails, or that somebody stops, leaves nothing in the way. The prefix
//! is not the password of the server, which some tests look for in everything they get.
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use dbcraft_core::{
    ConnectionConfig, DatabaseDriver, DatabaseSession, DbValue, ExecutionOutcome, QueryOptions,
};
use dbcraft_postgres::PostgresDriver;
use tokio::sync::oneshot;

/// Longer than all of them together.
const PATIENCE: Duration = Duration::from_secs(20 * 60);

/// Whoever still uses what is going to be removed: a failed test has not closed its sessions.
const CLEAN: [&str; 3] = [
    "SELECT count(pg_terminate_backend(pid)) FROM (SELECT DISTINCT l.pid FROM pg_locks l \
     JOIN pg_class c ON c.oid = l.relation JOIN pg_namespace n ON n.oid = c.relnamespace \
     WHERE l.pid <> pg_backend_pid() AND l.database = (SELECT oid FROM pg_database \
     WHERE datname = current_database()) AND (starts_with(n.nspname, 'dbc_test_') \
     OR n.nspname = 'public' AND starts_with(c.relname, 'dbc_test_'))) busy",
    "SET client_min_messages = warning",
    "DO $$ DECLARE found text; BEGIN \
     FOR found IN SELECT nspname FROM pg_namespace WHERE starts_with(nspname, 'dbc_test_') \
     LOOP EXECUTE format('DROP SCHEMA %I CASCADE', found); END LOOP; \
     FOR found IN SELECT tablename FROM pg_tables \
     WHERE schemaname = 'public' AND starts_with(tablename, 'dbc_test_') \
     LOOP EXECUTE format('DROP TABLE public.%I CASCADE', found); END LOOP; END $$",
];

/// The turn lasts as long as this value. It has to be taken before opening anything.
pub struct Turn {
    end: Option<oneshot::Sender<()>>,
    holder: Option<JoinHandle<()>>,
}

impl Turn {
    /// Works in any kind of test: the session that holds the turn has a thread of its own.
    pub fn take() -> Self {
        let (end, ended) = oneshot::channel();
        let (sender, ready) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async {
                let mut session = open().await;
                wait(session.as_mut()).await;
                clean(session.as_mut()).await;
                sender.send(()).unwrap();
                let _ = ended.await;
                clean(session.as_mut()).await;
                session.close().await.unwrap();
            });
        });
        ready.recv().expect("the turn could not be taken");
        Self {
            end: Some(end),
            holder: Some(holder),
        }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        drop(self.end.take());
        let result = self.holder.take().unwrap().join();
        // A second panic would hide the first one.
        if !std::thread::panicking() {
            result.expect("what the test created could not be removed");
        }
    }
}

async fn open() -> Box<dyn DatabaseSession> {
    let url = std::env::var("DBCRAFT_TEST_PG_URL").expect("DBCRAFT_TEST_PG_URL is not set");
    let mut config = ConnectionConfig::postgres("turn", "", 0, "", "", None);
    config.url = Some(url);
    config.move_url_password_to_secret();
    PostgresDriver::new().open_session(&config).await.unwrap()
}

/// Asks again and again, because waiting in the server would look like an open transaction.
async fn wait(session: &mut dyn DatabaseSession) {
    let begin = Instant::now();
    let sql = "SELECT pg_try_advisory_lock(hashtext('dbcraft_test'))";
    loop {
        let answer = session.execute(sql, QueryOptions::default()).await;
        let ExecutionOutcome::Rows(found) = answer.unwrap() else {
            panic!("expected rows");
        };
        if found.rows.value(0, 0) == Some(DbValue::Bool(true)) {
            return;
        }
        assert!(begin.elapsed() < PATIENCE, "other tests do not end");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn clean(session: &mut dyn DatabaseSession) {
    for sql in CLEAN {
        let result = session.execute(sql, QueryOptions::default()).await;
        result.unwrap_or_else(|e| panic!("{e}\n{sql}"));
    }
}
