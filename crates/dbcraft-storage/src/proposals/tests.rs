//! Rows touched by hand, clocks and limits. With real processes, see `tests/proposals.rs`.

use std::path::PathBuf;
use std::sync::Arc;

use super::*;
use crate::secrets::MemorySecretStore;

const SQL: &str = "ALTER ROLE ana PASSWORD 'hunter2'";

struct Desk {
    dir: PathBuf,
    store: AppStore,
}

impl Desk {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("dbcraft-proposals-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let vault = Arc::new(MemorySecretStore::new());
        let store = AppStore::open_as_guest(&dir.join("dbcraft.sqlite"), vault).unwrap();
        Self { dir, store }
    }

    fn approver(&self) -> Approver {
        self.store.become_approver().unwrap().expect("it is free")
    }

    fn send(&self) -> SentProposal {
        self.send_of(now_ms())
    }

    fn send_of(&self, created_ms: i64) -> SentProposal {
        let content = content();
        let sent = self
            .store
            .deliver_proposal_of(created_ms, Uuid::nil(), &content);
        sent.unwrap().expect("there is an approver")
    }

    /// As another program of the same user would.
    fn by_hand(&self, sql: &str) -> usize {
        let conn = Connection::open(self.dir.join("dbcraft.sqlite")).unwrap();
        conn.execute(sql, []).unwrap()
    }

    fn state(&self) -> Option<String> {
        let query = "SELECT max(state) FROM agent_proposals";
        let row = self.store.conn.query_row(query, [], |row| row.get(0));
        row.unwrap()
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
        // The files are closed later than this, so the system may refuse.
        self.store.conn = Connection::open_in_memory().unwrap();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn content() -> ProposalContent {
    ProposalContent {
        connection_id: Uuid::nil(),
        sql: SQL.to_string(),
        max_rows: None,
        client: Some("cliente".to_string()),
        reason: None,
    }
}

fn done() -> ProposalAnswer {
    ProposalAnswer::done(vec![Some(2), None])
}

fn answered(answer: ProposalAnswer) -> ProposalStatus {
    ProposalStatus::Answered(answer)
}

#[test]
fn a_proposal_goes_and_its_answer_comes_back() {
    let desk = Desk::new();
    assert!(desk
        .store
        .deliver_proposal(Uuid::nil(), &content())
        .unwrap()
        .is_none());
    assert_eq!(desk.state(), None, "nothing is kept for later");

    let mut approver = desk.approver();
    let mut sent = desk.send();
    let mut polled = approver.poll().unwrap();
    let received = polled.new.remove(0);
    assert!(received.content == content() && received.id == sent.id());
    assert!(!received.is_expired() && !polled.replaced && polled.gone.is_empty());
    assert!(approver.poll().unwrap().new.is_empty());
    assert_eq!(sent.check(&desk.store).unwrap(), ProposalStatus::Pending);

    // What does not fit the state changes nothing.
    assert!(!approver.settle(sent.id(), &done()).unwrap());
    assert!(!approver.claim(Uuid::new_v4()).unwrap());
    assert!(approver.claim(sent.id()).unwrap());
    assert!(!approver.claim(sent.id()).unwrap(), "only once");
    assert!(!approver
        .settle(sent.id(), &ProposalAnswer::Rejected)
        .unwrap());
    assert!(desk.store.proposal_is_running(sent.id()).unwrap());
    assert_eq!(sent.withdraw(&desk.store).unwrap(), ProposalStatus::Running);

    assert!(approver.settle(sent.id(), &done()).unwrap());
    assert!(!desk.store.proposal_is_running(sent.id()).unwrap());
    for _ in 0..2 {
        assert_eq!(sent.check(&desk.store).unwrap(), answered(done()));
        assert_eq!(desk.state(), None, "it is deleted once read");
    }
    assert_eq!(sent.withdraw(&desk.store).unwrap(), answered(done()));
}

#[test]
fn the_user_and_the_application_can_say_no() {
    let desk = Desk::new();
    let mut approver = desk.approver();
    let reason = "hay demasiadas".to_string();
    for no in [
        ProposalAnswer::Rejected,
        ProposalAnswer::NotAllowed {
            reason: reason.clone(),
        },
        ProposalAnswer::NotStarted { reason },
        ProposalAnswer::Void,
    ] {
        let mut sent = desk.send();
        approver.poll().unwrap();
        assert!(approver.settle(sent.id(), &no).unwrap());
        assert!(!approver.claim(sent.id()).unwrap());
        assert_eq!(sent.check(&desk.store).unwrap(), answered(no));
    }
}

#[test]
fn neither_the_sql_nor_the_answer_can_be_read_on_disk() {
    let desk = Desk::new();
    let mut approver = desk.approver();
    let sent = desk.send();
    approver.poll().unwrap();
    approver.claim(sent.id()).unwrap();
    let failed = ProposalAnswer::Failed {
        statement: Some(0),
        message: "hunter2 ya existe".to_string(),
        unconfirmed: true,
    };
    approver.settle(sent.id(), &failed).unwrap();
    let mut seen = 0;
    for file in std::fs::read_dir(&desk.dir).unwrap() {
        // The lock cannot be read while it is held.
        let Ok(bytes) = std::fs::read(file.unwrap().path()) else {
            continue;
        };
        seen += bytes.len();
        let text = String::from_utf8_lossy(&bytes);
        for private in ["hunter2", "ALTER ROLE", "cliente"] {
            assert!(!text.contains(private), "{private}");
        }
    }
    assert!(seen > 0);
}

#[test]
fn it_can_be_taken_back_until_it_is_approved() {
    let desk = Desk::new();
    let mut approver = desk.approver();
    let mut sent = desk.send();
    approver.poll().unwrap();
    let end = sent.withdraw(&desk.store).unwrap();
    assert_eq!(end, ProposalStatus::Withdrawn);
    assert!(!approver.claim(sent.id()).unwrap());

    let mut sent = desk.send();
    approver.poll().unwrap();
    sent.withdraw(&desk.store).unwrap();
    assert_eq!(approver.poll().unwrap().gone, vec![sent.id()]);
    assert!(!approver.claim(sent.id()).unwrap());
}

#[test]
fn it_expires_for_both_sides() {
    let desk = Desk::new();
    let mut approver = desk.approver();
    let nearly = PROPOSAL_LIFETIME.as_millis() as i64 - 3_000;
    let mut sent = desk.send_of(now_ms() - nearly);
    let mut unseen = desk.send_of(now_ms() - nearly);
    let received = approver.poll().unwrap().new;
    assert_eq!(received.len(), 2);
    std::thread::sleep(Duration::from_millis(3_100));
    assert!(received[0].is_expired());
    assert!(!approver.claim(sent.id()).unwrap(), "too late");
    // The server does not need the application to know it.
    let expired = answered(ProposalAnswer::Expired);
    assert_eq!(unseen.check(&desk.store).unwrap(), expired);
    let mut gone = approver.poll().unwrap().gone;
    gone.sort();
    let mut both = vec![sent.id(), unseen.id()];
    both.sort();
    assert_eq!(gone, both);
    assert_eq!(sent.check(&desk.store).unwrap(), expired);

    // One that says it comes from the future does not live longer.
    let expiry = Expiry::of(now_ms() + 1_000_000);
    assert!(expiry.deadline <= Instant::now() + PROPOSAL_LIFETIME);
    assert!(Expiry::of(i64::MAX).deadline <= Instant::now() + PROPOSAL_LIFETIME);
}

#[test]
fn a_row_altered_in_any_way_never_reaches_the_user() {
    let changes = [
        "id = 'A' || substr(id, 2)",
        "id = upper(id)",
        "id = x'00'",
        "created_at = created_at + 1",
        "expires_at = expires_at + 60000",
        "expires_at = 'mañana'",
        "sealed = zeroblob(200)",
        "sealed = zeroblob(1000000)",
        "sealed = 'texto'",
        "sealed = substr(sealed, 1, length(sealed) - 1)",
        "session = 'otra'",
        "state = 'approved'",
        "state = 'running'",
        "state = 'done'",
    ];
    for change in changes {
        let desk = Desk::new();
        let mut approver = desk.approver();
        let mut sent = desk.send();
        // One with letters in its id, so that `upper` does something.
        while sent.id().to_string() == sent.id().to_string().to_uppercase() {
            sent = desk.send();
        }
        let edit = format!(
            "UPDATE agent_proposals SET {change} WHERE id = '{}'",
            sent.id()
        );
        assert_eq!(desk.by_hand(&edit), 1);
        let new = approver.poll().unwrap().new;
        assert!(new.iter().all(|p| p.id != sent.id()), "{change}");
        assert!(!approver.claim(sent.id()).unwrap(), "{change}");
        // It does not say that nothing was run, because it cannot know.
        let status = sent.check(&desk.store).unwrap();
        let unknown = answered(ProposalAnswer::Unknown);
        assert_eq!(status, unknown, "{change}");
    }
}

#[test]
fn one_altered_after_the_user_sees_it_cannot_run() {
    for change in ["state = 'done'", "state = 'running'", "session = 'otra'"] {
        let desk = Desk::new();
        let mut approver = desk.approver();
        let sent = desk.send();
        approver.poll().unwrap();
        desk.by_hand(&format!("UPDATE agent_proposals SET {change}"));
        assert!(!approver.claim(sent.id()).unwrap(), "{change}");

        let sent = desk.send();
        approver.poll().unwrap();
        desk.by_hand(&format!("UPDATE agent_proposals SET {change}"));
        assert_eq!(approver.poll().unwrap().gone, vec![sent.id()], "{change}");
    }
}

#[test]
fn copies_are_not_shown() {
    let desk = Desk::new();
    let mut approver = desk.approver();
    let sent = desk.send();
    let copy = |id: &str| {
        desk.by_hand(&format!(
            "INSERT INTO agent_proposals SELECT {id}, session, state, created_at, expires_at,
                    sealed, answer FROM agent_proposals WHERE id = '{}'",
            sent.id()
        ))
    };
    assert_eq!(copy(&format!("'{}'", Uuid::new_v4())), 1);
    assert_eq!(copy("' ' || id"), 1);
    let new = approver.poll().unwrap().new;
    assert_eq!(new.len(), 1);
    assert_eq!(new[0].id, sent.id());
    assert_eq!(copy(&format!("'{}'", Uuid::new_v4())), 1);
    assert!(approver.poll().unwrap().new.is_empty());
}

#[test]
fn a_restored_row_neither_runs_again_nor_hides_what_happened() {
    let desk = Desk::new();
    let mut approver = desk.approver();
    let mut sent = desk.send();
    approver.poll().unwrap();
    desk.by_hand("CREATE TABLE backup AS SELECT * FROM agent_proposals");
    approver.claim(sent.id()).unwrap();
    approver.settle(sent.id(), &done()).unwrap();
    let restore = "INSERT OR REPLACE INTO agent_proposals SELECT * FROM backup";
    assert_eq!(desk.by_hand(restore), 1);

    assert!(approver.poll().unwrap().new.is_empty());
    assert!(!approver.claim(sent.id()).unwrap());
    assert_eq!(sent.check(&desk.store).unwrap(), answered(done()));

    // Neither after its answer was read and deleted.
    desk.by_hand(restore);
    let polled = approver.poll().unwrap();
    assert!(polled.new.is_empty() && !approver.claim(sent.id()).unwrap());
    assert_eq!(desk.state().as_deref(), Some("done"));
}

#[test]
fn a_row_restored_while_it_runs_is_noticed_before_the_commit() {
    let desk = Desk::new();
    let mut approver = desk.approver();
    let mut sent = desk.send();
    approver.poll().unwrap();
    approver.claim(sent.id()).unwrap();
    desk.by_hand("UPDATE agent_proposals SET state = 'pending'");
    assert!(!desk.store.proposal_is_running(sent.id()).unwrap());
    let polled = approver.poll().unwrap();
    assert!(polled.new.is_empty() && polled.gone.is_empty());
    assert!(!approver.claim(sent.id()).unwrap());

    let undone = ProposalAnswer::Failed {
        statement: None,
        message: "alguien tocó la propuesta".to_string(),
        unconfirmed: false,
    };
    assert!(!approver.settle(sent.id(), &undone).unwrap());
    approver.poll().unwrap();
    assert_eq!(sent.check(&desk.store).unwrap(), answered(undone));
}

#[test]
fn an_invented_answer_is_not_believed() {
    let states = [
        "done",
        "failed",
        "rejected",
        "expired",
        "void",
        "withdrawn",
        "approved",
    ];
    for state in states {
        for answer in ["NULL", "x'00'", "'{\"Done\":{\"affected\":[]}}'"] {
            let desk = Desk::new();
            let _approver = desk.approver();
            let mut sent = desk.send();
            desk.by_hand(&format!(
                "UPDATE agent_proposals SET state = '{state}', answer = {answer}"
            ));
            let status = sent.check(&desk.store).unwrap();
            assert_eq!(status, answered(ProposalAnswer::Unknown), "{state}");
        }
    }
    let desk = Desk::new();
    let mut approver = desk.approver();
    let mut sent = desk.send();
    desk.by_hand("DELETE FROM agent_proposals");
    let status = sent.check(&desk.store).unwrap();
    assert_eq!(status, answered(ProposalAnswer::Unknown));

    // The answer of another proposal, although it is real.
    let [mut first, mut second] = [desk.send(), desk.send()];
    approver.poll().unwrap();
    approver.claim(first.id()).unwrap();
    approver.settle(first.id(), &done()).unwrap();
    desk.by_hand(&format!(
        "UPDATE agent_proposals SET state = 'done',
                answer = (SELECT answer FROM agent_proposals WHERE id = '{}')",
        first.id()
    ));
    assert_eq!(first.check(&desk.store).unwrap(), answered(done()));
    let status = second.check(&desk.store).unwrap();
    assert_eq!(status, answered(ProposalAnswer::Unknown));
}

#[test]
fn the_next_approver_closes_what_the_last_one_left() {
    let desk = Desk::new();
    let mut approver = desk.approver();
    assert!(desk.store.become_approver().unwrap().is_none(), "only one");
    let [mut waiting, mut running, mut seen] = [desk.send(), desk.send(), desk.send()];
    approver.poll().unwrap();
    approver.claim(running.id()).unwrap();
    approver.claim(seen.id()).unwrap();
    assert_eq!(seen.check(&desk.store).unwrap(), ProposalStatus::Running);
    drop(approver);

    let mut next = desk.approver();
    let polled = next.poll().unwrap();
    assert!(polled.new.is_empty() && polled.gone.is_empty() && !polled.replaced);
    assert!(!desk.store.proposal_is_running(running.id()).unwrap());
    let void = answered(ProposalAnswer::Void);
    let unknown = answered(ProposalAnswer::Unknown);
    assert_eq!(waiting.check(&desk.store).unwrap(), void);
    assert_eq!(running.check(&desk.store).unwrap(), unknown);
    // Whoever saw it running does not believe that it was not.
    desk.by_hand("UPDATE agent_proposals SET state = 'void'");
    assert_eq!(seen.check(&desk.store).unwrap(), unknown);
}

#[test]
fn an_approver_knows_that_its_key_is_no_longer_the_published_one() {
    let desk = Desk::new();
    let mut approver = desk.approver();
    assert!(!approver.poll().unwrap().replaced);
    desk.by_hand("UPDATE agent_approver SET public_key = zeroblob(32)");
    assert!(approver.poll().unwrap().replaced);
    let sent = desk.store.deliver_proposal(Uuid::nil(), &content());
    assert!(sent.is_err(), "that key gives no secret");
    desk.by_hand("UPDATE agent_approver SET public_key = 'x'");
    let sent = desk.store.deliver_proposal(Uuid::nil(), &content());
    assert!(sent.unwrap().is_none());
    assert_eq!(desk.state(), None);
}

#[test]
fn what_nobody_reads_is_deleted() {
    let desk = Desk::new();
    let approver = desk.approver();
    let recent = desk.send();
    let insert = |created: i64| {
        desk.by_hand(&format!(
            "INSERT INTO agent_proposals VALUES ('{}', 's', 'done', {created}, 0, x'00', NULL)",
            Uuid::new_v4()
        ))
    };
    insert(now_ms() - KEPT_MS - 1_000);
    insert(now_ms() + KEPT_MS + 60_000);
    drop(approver);
    let _next = desk.approver();
    let query = "SELECT group_concat(id) FROM agent_proposals";
    let left: String = desk.store.conn.query_row(query, [], |r| r.get(0)).unwrap();
    assert_eq!(left, recent.id().to_string());
}

#[test]
fn every_end_has_an_outcome_of_its_own() {
    let ends = [
        ProposalStatus::Withdrawn,
        answered(done()),
        answered(ProposalAnswer::Rejected),
        answered(ProposalAnswer::NotAllowed {
            reason: "hay demasiadas".to_string(),
        }),
        answered(ProposalAnswer::Expired),
        answered(ProposalAnswer::Void),
        answered(ProposalAnswer::Failed {
            statement: None,
            message: "x".to_string(),
            unconfirmed: false,
        }),
        answered(ProposalAnswer::Unknown),
    ];
    let outcomes: Vec<_> = ends.iter().map(|end| end.outcome().unwrap()).collect();
    for (i, outcome) in outcomes.iter().enumerate() {
        assert!(!outcomes[..i].contains(outcome), "{outcome:?}");
    }
    for unfinished in [ProposalStatus::Pending, ProposalStatus::Running] {
        assert_eq!(unfinished.outcome(), None);
    }
}
