use std::sync::Mutex as StdMutex;

use dbcraft_core::domain::schema::{MigrationOptions, SchemaModel};
use dbcraft_core::EngineKind;

use super::super::schema_read::tests::{connect, refresh, run, sessions, Engine};
use super::*;

type Answers = Arc<StdMutex<Vec<(ObjectId, Option<i64>)>>>;

fn count(sessions: &Arc<Sessions>, epoch: Epoch, sql: &[&str]) -> (Answers, Task<()>) {
    let answers = Answers::default();
    let questions = sql
        .iter()
        .map(|sql| (ObjectId::from_name(sql), Some(sql.to_string())));
    let questions: Vec<_> = questions.collect();
    let (sessions, given) = (Arc::clone(sessions), Arc::clone(&answers));
    let task = tokio::spawn(async move {
        let answer = |object, count| given.lock().unwrap().push((object, count));
        let limits = Limits {
            one: Duration::from_millis(80),
            total: Duration::from_secs(20),
        };
        let _ = sessions.count(epoch, 1, questions, limits, &answer).await;
    });
    (answers, task)
}

/// Time goes by only when everybody is waiting, so a slow machine does not use up the limit of a
/// count.
fn stop_the_clock() {
    tokio::time::pause();
}

type Task<T> = tokio::task::JoinHandle<T>;

fn counts(answers: &Answers) -> Vec<Option<i64>> {
    answers.lock().unwrap().iter().map(|(_, n)| *n).collect()
}

fn apply(sessions: &Arc<Sessions>, epoch: Epoch) -> Task<Result<MigrationResult, MigrationError>> {
    let sessions = Arc::clone(sessions);
    tokio::spawn(async move {
        let model = SchemaModel::empty(EngineKind::Sqlite);
        let migration = Migration::new(model.clone(), model, MigrationOptions::default());
        sessions.apply_design(epoch, 1, &migration, &[]).await.0
    })
}

#[test]
fn a_count_that_takes_too_long_is_unknown_and_leaves_the_session_free() {
    run(async {
        stop_the_clock();
        let engine = Engine::new();
        let sessions = sessions(&engine);
        let epoch = connect(&sessions).await;
        let (answers, task) = count(&sessions, epoch, &["uno", "cuatro"]);
        engine.wait_until_busy().await;
        // The first one is never let go: it is stopped, and the second one gets its turn.
        engine.wait_until_busy().await;
        assert!(engine.cancels() >= 1);
        engine.let_go();
        task.await.unwrap();
        assert_eq!(counts(&answers), [None, Some(6)]);
        assert!(sessions.list_children(epoch, None).await.is_ok());
    });
}

#[test]
fn every_question_is_answered_even_without_a_connection() {
    run(async {
        let engine = Engine::new();
        let sessions = sessions(&engine);
        let old = connect(&sessions).await;
        sessions.disconnect().await;
        let (answers, task) = count(&sessions, old, &["uno", "dos"]);
        task.await.unwrap();
        assert_eq!(counts(&answers), [None, None]);
    });
}

#[test]
fn an_interrupted_change_tells_how_it_ended() {
    run(async {
        let engine = Engine::new();
        let sessions = sessions(&engine);
        let epoch = connect(&sessions).await;
        let applying = apply(&sessions, epoch);
        // Reading the schema again goes first.
        engine.wait_until_busy().await;
        engine.let_go();
        engine.wait_until_busy().await;
        sessions.interrupt_design(1).await;
        let error = applying.await.unwrap().unwrap_err();
        assert!(matches!(error, MigrationError::Failed { .. }), "{error}");
        assert_eq!(engine.cancels(), 1);
        assert!(sessions.state.lock().await.schema_reads.active.is_empty());
    });
}

#[test]
fn a_change_for_a_previous_connection_never_runs_on_the_next_one() {
    run(async {
        let engine = Engine::new();
        let sessions = sessions(&engine);
        let old = connect(&sessions).await;
        connect(&sessions).await;
        engine.let_go();
        let error = apply(&sessions, old).await.unwrap().unwrap_err();
        assert!(matches!(error, MigrationError::Rejected(_)), "{error}");
    });
}

#[test]
fn the_background_gives_way_to_counting_and_never_stops_it() {
    run(async {
        stop_the_clock();
        let engine = Engine::new();
        let sessions = sessions(&engine);
        let epoch = connect(&sessions).await;
        let refreshing = refresh(&sessions, epoch, 7);
        engine.wait_until_busy().await;
        let (answers, counting) = count(&sessions, epoch, &["cuatro"]);
        engine.wait_until_busy().await;
        assert_eq!(engine.cancels(), 1, "only the read");
        // Asking again while it counts does not get in the way either.
        let another = refresh(&sessions, epoch, 8);
        tokio::time::sleep(Duration::from_millis(10)).await;
        assert_eq!(engine.cancels(), 1);
        engine.let_go();
        counting.await.unwrap();
        assert_eq!(counts(&answers), [Some(6)]);
        // Both reads get finished after that.
        engine.let_go();
        engine.let_go();
        assert!(refreshing.await.unwrap().is_ok());
        assert!(another.await.unwrap().is_ok());
        assert_eq!(engine.cancels(), 1);
    });
}

#[test]
fn the_background_gives_way_to_applying_and_reads_what_it_left() {
    run(async {
        let engine = Engine::new();
        let sessions = sessions(&engine);
        let epoch = connect(&sessions).await;
        engine.let_go();
        refresh(&sessions, epoch, 6).await.unwrap().unwrap();
        engine.wait_until_busy().await;
        let before = sessions.kept_schema(epoch).await.unwrap().model;

        let refreshing = refresh(&sessions, epoch, 7);
        engine.wait_until_busy().await;
        let applying = apply(&sessions, epoch);
        // It reads, changes and reads again, without anybody in between.
        for _ in 0..3 {
            engine.wait_until_busy().await;
            assert_eq!(engine.cancels(), 1, "only the read");
            assert!(!refreshing.is_finished());
            engine.let_go();
        }
        assert!(applying.await.unwrap().is_ok());
        engine.let_go();
        assert!(refreshing.await.unwrap().is_ok());
        let after = sessions.kept_schema(epoch).await.unwrap().model;
        assert!(!Arc::ptr_eq(&before, &after));
        assert_eq!(engine.cancels(), 1);
    });
}

/// With the real engine, and a first request to cancel that takes its time to get there.
/// `DBCRAFT_TEST_PG_URL=postgres://user:pass@host:5432/db cargo test -p dbcraft-ui -- --ignored late_request`
#[test]
#[ignore = "requires DBCRAFT_TEST_PG_URL"]
fn postgres_counting_goes_on_after_a_late_request_to_cancel() {
    use tokio::io::{copy_bidirectional, AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    const CANCEL_REQUEST: [u8; 4] = 80_877_102_u32.to_be_bytes();

    async fn relay(mut near: TcpStream, server: String) -> std::io::Result<()> {
        let mut far = TcpStream::connect(server).await?;
        let mut start = [0; 8];
        near.read_exact(&mut start).await?;
        if start[4..] == CANCEL_REQUEST {
            sleep(Duration::from_millis(1_500)).await;
        }
        far.write_all(&start).await?;
        copy_bidirectional(&mut near, &mut far).await.map(|_| ())
    }

    run(async {
        let url = std::env::var("DBCRAFT_TEST_PG_URL").expect("DBCRAFT_TEST_PG_URL is not set");
        let server = url.split('@').nth(1).unwrap().split('/').next().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let near = listener.local_addr().unwrap().to_string();
        let mut config = dbcraft_core::ConnectionConfig::postgres("x", "", 0, "", "", None);
        config.url = Some(url.replacen(server, &near, 1));
        let server = server.to_string();
        tokio::spawn(async move {
            while let Ok((near, _)) = listener.accept().await {
                tokio::spawn(relay(near, server.clone()));
            }
        });

        let mut registry = dbcraft_core::DriverRegistry::new();
        registry.register(dbcraft_postgres::PostgresDriver::new());
        let sessions = Arc::new(Sessions::new(registry));
        let session = sessions.registry().open_session(&config).await.unwrap();
        let epoch = sessions.activate(config, session).await;
        let slow = "SELECT count(*) FROM (SELECT pg_sleep(0.4)) x".to_string();
        let questions = (0..3).map(|i| (ObjectId::from_name(&i.to_string()), Some(slow.clone())));
        let (questions, answers) = (questions.collect(), Answers::default());
        let (counting, given) = (Arc::clone(&sessions), Arc::clone(&answers));
        let task = tokio::spawn(async move {
            let answer = |object, count| given.lock().unwrap().push((object, count));
            let limits = Limits {
                one: Duration::from_millis(600),
                total: Duration::from_secs(3),
            };
            let _ = counting.count(epoch, 1, questions, limits, &answer).await;
        });
        sleep(Duration::from_millis(250)).await;
        // It cancels what is running, and nobody waits for the request.
        sessions.disconnect().await;
        let ended = tokio::time::timeout(Duration::from_secs(20), task).await;
        ended.expect("they wait for each other").unwrap();
        assert_eq!(counts(&answers).len(), 3);
    });
}
