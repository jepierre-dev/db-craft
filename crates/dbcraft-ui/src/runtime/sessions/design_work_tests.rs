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
