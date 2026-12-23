//! What is read in the background never makes the explorer wait, and still gets finished.
//! The clock is simulated: it jumps ahead whenever everybody is waiting.

use tokio::time::Instant;

use super::tests::{connect, read, refresh, run, sessions, Engine, LONGEST};
use super::*;

const REST: Duration = Duration::from_secs(5);

struct Scene {
    engine: Engine,
    sessions: Arc<Sessions>,
    epoch: Epoch,
    cache: Arc<SchemaCache>,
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
            cache: Arc::default(),
        }
    }

    fn refresh(&self) -> super::tests::Refreshing {
        refresh(&self.sessions, self.epoch, 1, &self.cache)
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
        assert!(scene.cache.get().is_some());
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
        let visit = scene.sessions.visit().await;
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
        scene.sessions.disconnect().await;
        assert!(reading.await.unwrap().is_err());
        assert!(!scene.starts_within(REST * 2).await);
    });
}
