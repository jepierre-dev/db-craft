//! The approver while DB Craft looks at what a proposal would change, in a server that never
//! answers or with a vault that waits for the user.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use super::*;
use crate::runtime::write_lookups::TIME;

/// Much less than what looking at one of them takes.
const AT_ONCE: Duration = Duration::from_millis(2_500);
const INCOMPLETE: Foresight = Foresight {
    effects: Vec::new(),
    refusal: None,
    incomplete: true,
};

/// It takes every connection and never says anything. It counts them.
fn mute_server() -> (u16, Arc<AtomicUsize>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&seen);
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for stream in listener.incoming() {
            held.push(stream);
            count.fetch_add(1, Ordering::Relaxed);
        }
    });
    (port, seen)
}

struct Far {
    scene: Scene,
    /// The connection to the server that never answers.
    id: Uuid,
    connections: Arc<AtomicUsize>,
}

impl Far {
    fn new(scene: Scene) -> Self {
        let (port, connections) = mute_server();
        let secret = Some("clave".to_string());
        let mut config = ConnectionConfig::postgres("lejos", "127.0.0.1", port, "x", "x", secret);
        config.color_tag = Some("dev".to_string());
        scene.store.save_connection(&config).unwrap();
        let write = AgentAccess::Write;
        scene.store.set_agent_access(config.id, write).unwrap();
        Self {
            scene,
            id: config.id,
            connections,
        }
    }

    fn content(&self, sql: &str) -> ProposalContent {
        ProposalContent {
            connection_id: self.id,
            sql: sql.to_string(),
            max_rows: Some(9),
            client: None,
            reason: None,
        }
    }

    /// Of another agent.
    fn propose(&self, sql: &str) -> SentProposal {
        let content = self.content(sql);
        until("a window", || {
            let store = &self.scene.store;
            store
                .deliver_proposal(Uuid::from_u128(1), &content)
                .unwrap()
        })
    }

    fn wait_until_it_looks(&self) {
        until("it to connect", || {
            (self.connections.load(Ordering::Relaxed) > 0).then_some(())
        });
    }

    fn run_forever(&self) -> (SentProposal, Uuid) {
        let sent = self.scene.propose(ENDLESS, 9);
        let proposal = self.scene.received();
        let id = proposal.id();
        self.scene.approve(proposal);
        self.scene.wait_until_it_runs(id);
        (sent, id)
    }
}

#[test]
fn the_user_is_answered_at_once_while_it_looks() {
    let far = Far::new(Scene::new());
    let scene = &far.scene;
    let (_running, running) = far.run_forever();
    let mut refused = scene.propose("DELETE FROM t WHERE a = 1", 9);
    let shown = scene.received().id();
    let _others = [1, 2, 3].map(|i| far.propose(&format!("DELETE FROM t{i}")));
    far.wait_until_it_looks();

    let begin = Instant::now();
    scene.reject(shown, false);
    assert_eq!(scene.answer(&mut refused), ProposalAnswer::Rejected);
    scene.decide(WriteDecision::Stop(running));
    let end = scene.ended(running);
    assert!(begin.elapsed() < AT_ONCE, "{:?}", begin.elapsed());
    assert!(matches!(end, WriteEnd::Ran(Err(WriteError::Withdrawn(_)))));
    assert_eq!(scene.values(), [1, 2, 3]);
    // One at a time.
    assert_eq!(far.connections.load(Ordering::Relaxed), 1);
}

#[test]
fn closing_does_not_wait_for_what_it_looks_at() {
    let mut far = Far::new(Scene::new());
    let (mut sent, running) = far.run_forever();
    let _others = [1, 2, 3].map(|i| far.propose(&format!("DELETE FROM t{i}")));
    far.wait_until_it_looks();
    let begin = Instant::now();
    far.scene.desk.take().unwrap().finish();
    assert!(begin.elapsed() < AT_ONCE, "{:?}", begin.elapsed());
    assert!(!far.scene.store.proposal_is_running(running).unwrap());
    let answer = far.scene.answer(&mut sent);
    assert!(matches!(answer, ProposalAnswer::Failed { .. }));
}

#[test]
fn nothing_is_shown_before_looking_nor_after_being_withdrawn() {
    let far = Far::new(Scene::new());
    let scene = &far.scene;
    let events = &scene.desk.as_ref().unwrap().events;
    let begin = Instant::now();
    let mut gone = far.propose("DELETE FROM uno");
    let gone_id = gone.id();
    // On a very slow computer the time to look can run out, and then it is right to show it.
    let mut was_shown = false;
    let mut check_early = |event| match event {
        DeskEvent::Received(p) if p.id() == gone_id => {
            assert!(begin.elapsed() >= TIME, "it was not looked at");
            was_shown = true;
        }
        DeskEvent::Withdrawn { id, .. } if id == gone_id && was_shown => {}
        _ => panic!("nobody has to see it"),
    };
    far.wait_until_it_looks();
    if let Ok(event) = events.recv_timeout(POLL) {
        check_early(event);
    }
    gone.withdraw(&scene.store).unwrap();
    scene.assert_recorded(&[AgentOutcome::Void]);
    events.try_iter().for_each(&mut check_early);

    // The next one does not take a result that comes late, and in the end nobody knows, which is
    // said.
    let sent = far.propose("DELETE FROM dos");
    until("the next one", || {
        (far.connections.load(Ordering::Relaxed) == 2).then_some(())
    });
    let desk = scene.desk.as_ref().unwrap();
    let late = Message::Looked(gone.id(), Foresight::default());
    desk.tx.send(late).unwrap();
    let proposal = scene.received();
    assert_eq!(proposal.id(), sent.id());
    assert_eq!(*proposal.foresight(), INCOMPLETE);
}

#[test]
fn a_proposal_that_expires_while_it_looks_is_never_shown() {
    let far = Far::new(Scene::new());
    let scene = &far.scene;
    // Less than what looking at it takes.
    let left = Duration::from_millis(2_500);
    let content = far.content("DELETE FROM uno");
    let mut sent = until("a window", || {
        let age = dbcraft_storage::PROPOSAL_LIFETIME - left;
        let created = (chrono::Utc::now() - age).timestamp_millis();
        let store = &scene.store;
        store
            .deliver_proposal_of(created, Uuid::from_u128(1), &content)
            .unwrap()
    });
    // On a very slow computer it expires before connecting.
    scene.assert_recorded(&[AgentOutcome::Expired]);
    assert_eq!(scene.answer(&mut sent), ProposalAnswer::Expired);
    // Neither it nor that it is gone: the first thing that the user sees is the next one.
    let next = scene.propose("DELETE FROM t", 9);
    assert_eq!(scene.received().id(), next.id());
}

/// Once it is told to, it waits for the user, who is not there.
#[derive(Default)]
struct AskingVault {
    inner: MemorySecretStore,
    asks: AtomicBool,
    asked: AtomicUsize,
}

impl dbcraft_storage::SecretStore for AskingVault {
    fn set_secret(&self, account: &str, secret: &str) -> Result<(), StorageError> {
        self.inner.set_secret(account, secret)
    }

    fn get_secret(&self, account: &str) -> Result<Option<String>, StorageError> {
        if self.asks.load(Ordering::Relaxed) {
            self.asked.fetch_add(1, Ordering::Relaxed);
            while self.asks.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        self.inner.get_secret(account)
    }

    fn delete_secret(&self, account: &str) -> Result<(), StorageError> {
        self.inner.delete_secret(account)
    }
}

#[test]
fn an_agent_cannot_repeat_a_question_of_the_vault() {
    let vault = Arc::new(AskingVault::default());
    let far = Far::new(Scene::with(vault.clone()));
    vault.asks.store(true, Ordering::Relaxed);
    let asked = || vault.asked.load(Ordering::Relaxed);
    let mut first = far.propose("DELETE FROM t0");
    until("the question", || (asked() > 0).then_some(()));
    first.withdraw(&far.scene.store).unwrap();
    let propose_and_withdraw = |i: usize| {
        let mut sent = far.propose(&format!("DELETE FROM t{i}"));
        let proposal = far.scene.received();
        assert_eq!(*proposal.foresight(), INCOMPLETE);
        sent.withdraw(&far.scene.store).unwrap();
        far.scene.withdrawn(proposal.id());
    };
    // While it asks, and when the user has answered.
    propose_and_withdraw(1);
    propose_and_withdraw(2);
    assert_eq!(asked(), 1);
    std::thread::sleep(Duration::from_secs(1));
    vault.asks.store(false, Ordering::Relaxed);
    std::thread::sleep(Duration::from_millis(200));
    vault.asks.store(true, Ordering::Relaxed);
    propose_and_withdraw(3);
    assert_eq!(asked(), 1);
    // The user wants this one.
    let _sent = far.propose("DELETE FROM t4");
    let proposal = far.scene.received();
    let id = proposal.id();
    far.scene.approve(proposal);
    until("the question", || (asked() == 2).then_some(()));
    far.scene.decide(WriteDecision::Stop(id));
    far.scene.ended(id);
    vault.asks.store(false, Ordering::Relaxed);
}
