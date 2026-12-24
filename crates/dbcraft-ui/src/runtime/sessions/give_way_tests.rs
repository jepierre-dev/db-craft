//! What is read in the background never makes the explorer wait, and still gets finished.
//! The clock is simulated: it jumps ahead whenever everybody is waiting.

use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::tests::{connect, read, refresh, run, sessions, Engine, LONGEST};
use super::*;
use dbcraft_core::MetadataNode;

const REST: Duration = Duration::from_secs(5);

struct Scene {
    engine: Engine,
    sessions: Arc<Sessions>,
    epoch: Epoch,
}

impl Scene {
    async fn new() -> Self {
        tokio::time::pause();
        let engine = Engine::new();
        let sessions = sessions(&engine);
        let epoch = connect(&sessions).await;
        Self {
            engine,
            sessions,
            epoch,
        }
    }

    fn refresh(&self) -> super::tests::Refreshing {
        refresh(&self.sessions, self.epoch, 1)
    }

    /// Somebody unfolds something. The time it takes them to see it.
    async fn explore(&self) -> Duration {
        let start = Instant::now();
        let found = self.sessions.list_children(self.epoch, None).await;
        assert!(found.is_ok());
        start.elapsed()
    }

    async fn starts_within(&self, time: Duration) -> bool {
        let started = tokio::time::timeout(time, self.engine.wait_until_busy()).await;
        started.is_ok()
    }
}

#[test]
fn exploring_stops_the_read_and_it_starts_again_afterwards() {
    run(async {
        let scene = Scene::new().await;
        let reading = scene.refresh();
        scene.engine.wait_until_busy().await;
        assert_eq!(scene.explore().await, Duration::ZERO);
        assert_eq!(scene.engine.cancels(), 1);
        assert!(scene.starts_within(Duration::from_millis(1)).await);
        scene.engine.let_go();
        assert!(reading.await.unwrap().is_ok());
        assert!(scene.sessions.kept_schema(scene.epoch).await.is_some());
    });
}

#[test]
fn after_two_interruptions_it_waits_until_the_explorer_is_at_rest() {
    run(async {
        let scene = Scene::new().await;
        let reading = scene.refresh();
        for _ in 0..2 {
            scene.engine.wait_until_busy().await;
            scene.explore().await;
        }
        // Whoever goes on exploring is never slowed down, and nothing is read in vain.
        for _ in 0..10 {
            assert!(!scene.starts_within(REST * 4 / 5).await);
            assert_eq!(scene.explore().await, Duration::ZERO);
        }
        assert_eq!(scene.engine.cancels(), 2);
        let rest = Instant::now();
        scene.engine.wait_until_busy().await;
        assert!(rest.elapsed() >= REST && rest.elapsed() < REST * 2);
        scene.engine.let_go();
        assert!(reading.await.unwrap().is_ok());
    });
}

#[test]
fn it_does_not_start_while_somebody_is_exploring() {
    run(async {
        let scene = Scene::new().await;
        let visit = scene.sessions.visit(scene.epoch).await;
        let reading = scene.refresh();
        assert!(!scene.starts_within(LONGEST * 2).await);
        drop(visit);
        assert!(scene.starts_within(Duration::from_millis(1)).await);
        assert_eq!(scene.engine.cancels(), 0);
        scene.engine.let_go();
        assert!(reading.await.unwrap().is_ok());
    });
}

#[test]
fn a_read_that_somebody_asked_for_is_not_interrupted() {
    run(async {
        let scene = Scene::new().await;
        let diagram = read(&scene.sessions, scene.epoch, 7);
        scene.engine.wait_until_busy().await;
        let (engine, later) = (scene.engine.clone(), Duration::from_secs(2));
        tokio::spawn(async move {
            tokio::time::sleep(later).await;
            engine.let_go();
        });
        assert!(scene.explore().await >= later);
        assert!(diagram.await.unwrap().is_ok());
        assert_eq!(scene.engine.cancels(), 0);
    });
}

#[test]
fn a_read_that_takes_too_long_is_given_up() {
    run(async {
        let scene = Scene::new().await;
        let start = Instant::now();
        let result = scene.refresh().await.unwrap();
        assert!(matches!(result, Err(DbError::Cancelled)));
        assert_eq!(scene.engine.cancels(), 1);
        assert!(start.elapsed() >= LONGEST && start.elapsed() < LONGEST * 2);
        assert_eq!(scene.explore().await, Duration::ZERO);
    });
}

#[test]
fn disconnecting_while_it_waits_ends_it() {
    run(async {
        let scene = Scene::new().await;
        let reading = scene.refresh();
        for _ in 0..2 {
            scene.engine.wait_until_busy().await;
            scene.explore().await;
        }
        let start = Instant::now();
        scene.sessions.disconnect().await;
        assert!(reading.await.unwrap().is_err());
        assert_eq!(start.elapsed(), Duration::ZERO);
        assert!(!scene.starts_within(REST * 2).await);
    });
}

/// Somebody unfolds the explorer of a server that no longer answers.
async fn explore_in_vain(scene: &Scene) -> JoinHandle<Result<Vec<MetadataNode>, DbError>> {
    scene.engine.hang_once();
    let (sessions, epoch) = (Arc::clone(&scene.sessions), scene.epoch);
    let exploring = tokio::spawn(async move { sessions.list_children(epoch, None).await });
    tokio::time::sleep(LONGEST * 10).await;
    assert!(!exploring.is_finished());
    exploring
}

#[test]
fn a_connection_that_no_longer_answers_does_not_hold_back_the_next() {
    for by_disconnecting in [true, false] {
        run(async {
            let scene = Scene::new().await;
            let exploring = explore_in_vain(&scene).await;
            let waiting = scene.refresh();
            assert!(!scene.starts_within(LONGEST).await);

            let start = Instant::now();
            if by_disconnecting {
                scene.sessions.disconnect().await;
            }
            let new = connect(&scene.sessions).await;
            // Nothing of the old one goes on waiting, and that includes its session.
            assert!(exploring.await.unwrap().is_err());
            assert!(waiting.await.unwrap().is_err());

            let reading = refresh(&scene.sessions, new, 9);
            scene.engine.wait_until_busy().await;
            assert_eq!(start.elapsed(), Duration::ZERO);
            scene.engine.let_go();
            assert!(reading.await.unwrap().is_ok());
        });
    }
}

#[test]
fn what_arrives_late_for_the_old_connection_does_not_interrupt_the_new_one() {
    run(async {
        let scene = Scene::new().await;
        let new = connect(&scene.sessions).await;
        let reading = refresh(&scene.sessions, new, 9);
        scene.engine.wait_until_busy().await;
        assert!(scene
            .sessions
            .list_children(scene.epoch, None)
            .await
            .is_err());
        assert_eq!(scene.engine.cancels(), 0);
        scene.engine.let_go();
        assert!(reading.await.unwrap().is_ok());
    });
}
