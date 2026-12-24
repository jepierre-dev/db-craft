//! Proposals between real processes: this one is the MCP server, and the windows of DB Craft are
//! copies of this same program that run `window_process`.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dbcraft_storage::{
    AppStore, Approver, MemorySecretStore, ProposalAnswer, ProposalContent, ProposalStatus,
    SentProposal,
};
use uuid::Uuid;

const DIR: &str = "DBCRAFT_TEST_PROPOSALS_DIR";
const ROLE: &str = "DBCRAFT_TEST_PROPOSALS_ROLE";
const PATIENCE: Duration = Duration::from_secs(60);

fn open(dir: &Path) -> AppStore {
    let vault = Arc::new(MemorySecretStore::new());
    AppStore::open_as_guest(&dir.join("dbcraft.sqlite"), vault).unwrap()
}

/// Not a test: the other process. Its user approves everything at once if the role is `approve`.
#[test]
#[ignore = "started by the other tests"]
fn window_process() {
    let (Some(dir), Ok(role)) = (std::env::var_os(DIR), std::env::var(ROLE)) else {
        return;
    };
    let dir = PathBuf::from(dir);
    let store = open(&dir);
    let mut approver: Option<Approver> = None;
    loop {
        let Some(approver) = &mut approver else {
            approver = store.become_approver().unwrap();
            say(if approver.is_some() { "ready" } else { "busy" });
            std::thread::sleep(Duration::from_millis(20));
            continue;
        };
        for proposal in approver.poll().unwrap().new {
            if role == "look" {
                say(&format!("shown {}", proposal.id));
                continue;
            }
            if !approver.claim(proposal.id).unwrap() {
                continue;
            }
            let mut log = std::fs::File::options();
            let mut log = log.append(true).create(true).open(executed(&dir)).unwrap();
            writeln!(log, "{} {}", proposal.id, proposal.content.sql).unwrap();
            if role == "stuck" {
                say(&format!("running {}", proposal.id));
                continue;
            }
            let affected = vec![Some(1)];
            let answer = ProposalAnswer::Done { affected };
            assert!(approver.settle(proposal.id, &answer).unwrap());
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn say(text: &str) {
    println!("\n@{text}");
}

fn executed(dir: &Path) -> PathBuf {
    dir.join("executed.txt")
}

struct Window {
    child: Child,
    lines: Receiver<String>,
}

impl Window {
    fn open(dir: &Path, role: &str) -> Self {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "window_process", "--ignored", "--nocapture"])
            .env(DIR, dir)
            .env(ROLE, role)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let (sender, lines) = channel();
        std::thread::spawn(move || {
            for line in output.lines().map_while(Result::ok) {
                if let Some(said) = line.strip_prefix('@') {
                    let _ = sender.send(said.to_string());
                }
            }
        });
        Self { child, lines }
    }

    fn wait_for(&self, expected: &str) {
        let start = Instant::now();
        loop {
            let left = PATIENCE.saturating_sub(start.elapsed());
            let said = self.lines.recv_timeout(left).expect(expected);
            if said == expected {
                return;
            }
        }
    }

    /// Like a crash: it can clean nothing.
    fn kill(mut self) {
        self.end();
    }

    fn end(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        self.end();
    }
}

struct Server {
    // Closed before its folder is deleted.
    store: AppStore,
    folder: Folder,
}

struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Server {
    fn start() -> Self {
        let dir = std::env::temp_dir().join(format!("dbcraft-windows-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        Self {
            store: open(&dir),
            folder: Folder(dir),
        }
    }

    fn window(&self, role: &str) -> Window {
        Window::open(&self.folder.0, role)
    }

    fn ready_window(&self, role: &str) -> Window {
        let window = self.window(role);
        window.wait_for("ready");
        window
    }

    fn try_send(&self, sql: &str) -> Option<SentProposal> {
        let content = ProposalContent {
            connection_id: Uuid::nil(),
            sql: sql.to_string(),
            max_rows: Some(1),
            client: None,
            reason: None,
        };
        let sent = self.store.deliver_proposal(Uuid::nil(), &content);
        sent.unwrap()
    }

    fn send(&self, sql: &str) -> SentProposal {
        self.try_send(sql).expect("there is a window")
    }

    fn end_of(&self, sent: &mut SentProposal) -> ProposalStatus {
        let start = Instant::now();
        loop {
            match sent.check(&self.store).unwrap() {
                ProposalStatus::Pending | ProposalStatus::Running => {}
                end => return end,
            }
            assert!(start.elapsed() < PATIENCE, "no answer");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn by_hand(&self, sql: &str) {
        let path = self.folder.0.join("dbcraft.sqlite");
        let conn = rusqlite::Connection::open(path).unwrap();
        conn.execute_batch(sql).unwrap();
    }

    fn executed(&self) -> Vec<String> {
        let text = std::fs::read_to_string(executed(&self.folder.0)).unwrap_or_default();
        text.lines().map(str::to_string).collect()
    }
}

fn done() -> ProposalStatus {
    ProposalStatus::Answered(ProposalAnswer::Done {
        affected: vec![Some(1)],
    })
}

#[test]
fn a_change_crosses_and_runs_once() {
    let server = Server::start();
    assert!(server.try_send("DELETE 0").is_none(), "nobody is there");
    let window = server.ready_window("approve");
    let mut sent = server.send("DELETE ñ");
    assert_eq!(server.end_of(&mut sent), done());
    assert_eq!(server.executed(), vec![format!("{} DELETE ñ", sent.id())]);
    window.kill();
    assert!(server.try_send("DELETE 2").is_none(), "nobody is there");
}

#[test]
fn a_window_killed_while_waiting_ran_nothing() {
    let server = Server::start();
    let window = server.ready_window("look");
    let [mut first, mut second] = [server.send("DELETE 1"), server.send("DELETE 2")];
    window.wait_for(&format!("shown {}", second.id()));
    window.kill();
    let void = ProposalStatus::Answered(ProposalAnswer::Void);
    assert_eq!(server.end_of(&mut first), void);

    // Nor does the next one, although it finds the row before the server looks.
    let _next = server.ready_window("approve");
    assert_eq!(server.end_of(&mut second), void);
    let mut sent = server.send("DELETE 3");
    assert_eq!(server.end_of(&mut sent), done());
    assert_eq!(server.executed(), vec![format!("{} DELETE 3", sent.id())]);
}

#[test]
fn a_window_killed_while_running_leaves_a_doubt() {
    let server = Server::start();
    let window = server.ready_window("stuck");
    let [mut first, mut second] = [server.send("DELETE 1"), server.send("DELETE 2")];
    window.wait_for(&format!("running {}", second.id()));
    let status = first.check(&server.store).unwrap();
    assert_eq!(status, ProposalStatus::Running);
    window.kill();
    let unknown = ProposalStatus::Answered(ProposalAnswer::Unknown);
    assert_eq!(server.end_of(&mut first), unknown);
    let _next = server.ready_window("approve");
    assert_eq!(server.end_of(&mut second), unknown);
    assert_eq!(server.executed().len(), 2, "nothing is repeated");
}

#[test]
fn only_one_of_two_windows_asks_and_the_other_takes_over() {
    let server = Server::start();
    let first = server.ready_window("approve");
    let second = server.window("approve");
    second.wait_for("busy");
    let mut all: Vec<_> = (0..20).map(|_| server.send("DELETE")).collect();
    assert!(all.iter_mut().all(|sent| server.end_of(sent) == done()));
    assert_eq!(server.executed().len(), 20);
    first.kill();
    second.wait_for("ready");
    assert_eq!(server.end_of(&mut server.send("DELETE")), done());
    assert_eq!(server.executed().len(), 21);
}

#[test]
fn withdrawing_and_approving_never_both_win() {
    let server = Server::start();
    let _window = server.ready_window("approve");
    let (mut withdrawn, mut run) = (0, 0);
    for i in 0..300 {
        let mut sent = server.send("DELETE");
        // From before it can be seen until after it has run.
        let pause = Duration::from_micros(i % 30 * 200);
        let start = Instant::now();
        while start.elapsed() < pause {
            std::thread::yield_now();
        }
        let mut end = sent.withdraw(&server.store).unwrap();
        if end != ProposalStatus::Withdrawn {
            end = server.end_of(&mut sent);
        }
        let times = server
            .executed()
            .iter()
            .filter(|line| line.starts_with(&sent.id().to_string()))
            .count();
        if end == ProposalStatus::Withdrawn {
            withdrawn += 1;
            assert_eq!(times, 0);
        } else {
            run += 1;
            assert_eq!((end, times), (done(), 1));
        }
    }
    println!("{withdrawn} withdrawn, {run} run");
    assert_eq!(server.executed().len(), run, "none ran later");
    assert!(withdrawn > 0 && run > 0, "{withdrawn} and {run}");
}

/// This user approves whatever is shown, so whatever is run was shown.
#[test]
fn what_is_written_by_hand_runs_nothing() {
    let server = Server::start();
    let look = server.ready_window("look");
    let sent = server.send("DELETE old");
    look.wait_for(&format!("shown {}", sent.id()));
    server.by_hand("CREATE TABLE stolen AS SELECT * FROM agent_proposals");
    look.kill();

    let _window = server.ready_window("approve");
    let mut good = server.send("DELETE good");
    assert_eq!(server.end_of(&mut good), done());
    let session = "(SELECT session FROM agent_approver)";
    let now = "CAST(strftime('%s') AS INTEGER) * 1000";
    for state in ["pending", "running", "approved", "done"] {
        server.by_hand(&format!(
            // Invented, one of an earlier window as it was, and the same for this one.
            "INSERT INTO agent_proposals VALUES
                ('{}', {session}, '{state}', {now}, {now} + 600000, randomblob(400), 'yes');
             INSERT OR REPLACE INTO agent_proposals
                SELECT id, session, '{state}', created_at, expires_at, sealed, 'yes' FROM stolen;
             INSERT OR REPLACE INTO agent_proposals
                SELECT '{}', {session}, '{state}', created_at, expires_at, sealed, 'yes'
                FROM stolen;",
            Uuid::new_v4(),
            Uuid::new_v4(),
        ));
    }
    // By the time this one is answered, the others have been read.
    let mut last = server.send("DELETE last");
    assert_eq!(server.end_of(&mut last), done());
    let expected = [
        format!("{} DELETE good", good.id()),
        format!("{} DELETE last", last.id()),
    ];
    assert_eq!(server.executed(), expected);
}
