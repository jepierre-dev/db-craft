//! The real programs updating themselves: the ones of the older package start, find the newer one
//! in a server of this computer, install it and open it again. Nobody touches the window: a build
//! option that is never published presses the buttons and writes down what happens.
//!
//! `.github/scripts/update-trial.sh` builds both packages and runs this.

mod common;

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
use common::packages::{file, package, TempDir};
use common::server::{Answer, Server};
use common::{sums, LIST};

const PROGRAMS: [&str; 2] = ["dbcraft-mcp", "dbcraft"];
/// A new version waits 20 seconds before deleting the previous one.
const PATIENCE: Duration = Duration::from_secs(90);
/// Between the end of the older app and the first word of the newer one, which the antivirus may
/// be looking at.
const CHANGE_OF_APP: Duration = Duration::from_secs(20);

fn given(name: &str) -> PathBuf {
    let value = std::env::var_os(name);
    PathBuf::from(value.unwrap_or_else(|| panic!("{name} is missing: use update-trial.sh")))
}

fn executable(folder: &Path, name: &str) -> PathBuf {
    folder.join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// `None` if it does not run.
fn version_of(program: &Path) -> Option<String> {
    let output = Command::new(program).arg("--version").output().ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    Some(text.split_whitespace().nth(1)?.to_string())
}

type Answers = Arc<Mutex<HashMap<String, Answer>>>;

/// The older version installed, and a server with the newer one.
struct Trial {
    /// Dropped first: nothing may be running when the folders are deleted.
    windows: Windows,
    installed: TempDir,
    folder: TempDir,
    data: TempDir,
    server: Server,
    answers: Answers,
    /// Made now and never written to disk.
    key: Ed25519KeyPair,
    old: String,
    new: String,
    package_name: String,
}

impl Trial {
    fn new() -> Self {
        let installed = TempDir::new();
        let older = given("DBCRAFT_TRIAL_OLDER");
        for name in PROGRAMS {
            let from = executable(&older, name);
            std::fs::copy(&from, executable(&installed.0, name)).unwrap();
        }
        let old = version_of(&executable(&installed.0, "dbcraft")).expect("the older one runs");
        let package = given("DBCRAFT_TRIAL_NEWER");
        let package_name = package.file_name().unwrap().to_str().unwrap().to_string();
        let new = package_name.strip_prefix("dbcraft-v").unwrap();
        let new = new.split('-').next().unwrap().to_string();

        let answers = Answers::default();
        let table = Arc::clone(&answers);
        let server = Server::start(move |address| {
            let table = table.lock().unwrap();
            table.get(address).cloned().unwrap_or(Answer::status(404))
        });
        let folder = TempDir::new();
        let key = Ed25519KeyPair::generate().unwrap();
        let put = |name: &str, content: &[u8]| {
            std::fs::write(folder.0.join(name), content).unwrap();
        };
        put("authority.der", Server::certificate());
        put("address", server.address.to_string().as_bytes());
        put("key", hex(key.public_key().as_ref()).as_bytes());
        let trial = Self {
            windows: Windows::new(&folder.0),
            installed,
            folder,
            data: TempDir::new(),
            server,
            answers,
            key,
            old,
            new,
            package_name,
        };
        trial.offer(&trial.new);
        trial.publish(&std::fs::read(package).unwrap());
        trial
    }

    fn answer(&self, address: &str, answer: Answer) {
        let mut answers = self.answers.lock().unwrap();
        answers.insert(address.to_string(), answer);
    }

    fn offer(&self, version: &str) {
        let list = format!(r#"[{{"tag_name":"v{version}","draft":false,"prerelease":false}}]"#);
        self.answer(LIST, Answer::ok(list));
    }

    fn asset(&self, name: &str) -> String {
        let version = &self.new;
        format!("github.com/jepierre-dev/db-craft/releases/download/v{version}/{name}")
    }

    fn sums_of(&self, version: &str, package: &[u8]) -> String {
        sums(version, &self.package_name, package)
    }

    fn publish(&self, package: &[u8]) {
        self.publish_sums(&self.sums_of(&self.new, package), &self.key);
        self.answer(&self.asset(&self.package_name), Answer::ok(package));
    }

    fn publish_sums(&self, sums: &str, key: &Ed25519KeyPair) {
        let signature = hex(key.sign(sums.as_bytes()).as_ref()) + "\n";
        self.answer(&self.asset("SHA256SUMS.txt"), Answer::ok(sums));
        self.answer(&self.asset("SHA256SUMS.txt.sig"), Answer::ok(signature));
    }

    fn set(&self, name: &str, content: &str) {
        std::fs::write(self.folder.0.join(name), content).unwrap();
    }

    fn unset(&self, name: &str) {
        std::fs::remove_file(self.folder.0.join(name)).unwrap();
    }

    fn installed(&self, name: &str) -> PathBuf {
        executable(&self.installed.0, name)
    }

    fn leftovers(&self) -> PathBuf {
        self.installed.0.join(".dbcraft-update")
    }

    /// Of the server and of the app.
    fn versions(&self) -> [Option<String>; 2] {
        PROGRAMS.map(|name| version_of(&self.installed(name)))
    }

    fn both(&self, version: &str) -> [Option<String>; 2] {
        [Some(version.to_string()), Some(version.to_string())]
    }

    /// Opens the installed app, whichever it is.
    fn open(&mut self) {
        let mut command = Command::new(self.installed("dbcraft"));
        command
            .env("DBCRAFT_TRIAL_FOLDER", &self.folder.0)
            .env("DBCRAFT_DATA_DIR", &self.data.0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        self.windows.first = Some(command.spawn().unwrap());
    }

    fn log(&self) -> String {
        self.windows.log()
    }

    fn wait(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let start = Instant::now();
        let mut last_seen = start;
        let mut next_look = start + Duration::from_secs(1);
        while !done(self) {
            let now = Instant::now();
            if now >= next_look {
                if !self.windows.running().is_empty() {
                    last_seen = Instant::now();
                }
                next_look = Instant::now() + Duration::from_secs(1);
            }
            let log = self.log();
            let is_gone = last_seen.elapsed() > CHANGE_OF_APP;
            assert!(!is_gone, "no {what}: the app has ended. It said:\n{log}");
            assert!(start.elapsed() < PATIENCE, "no {what}. It said:\n{log}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Why there was no window, if there was none.
    fn missing_window(&self) -> Option<String> {
        let log = self.log();
        let line = log.lines().find(|line| line.contains(" no window: "))?;
        Some(line.to_string())
    }

    /// Until the app of that version says it.
    fn wait_for(&mut self, version: &str, what: &str) {
        self.wait(what, |t| t.has_said(version, what));
    }

    fn has_said(&self, version: &str, what: &str) -> bool {
        self.log().lines().any(|line| {
            let mut parts = line.splitn(3, ' ');
            parts.next() == Some(version) && parts.nth(1).is_some_and(|said| said.contains(what))
        })
    }

    /// As when the user closes the window.
    fn close(&mut self) {
        self.windows.close();
        self.unset("close");
        std::fs::remove_file(self.folder.0.join("log")).unwrap();
    }

    /// As when the power fails.
    fn pull_the_plug(&mut self) {
        let mut app = self.windows.first.take().unwrap();
        app.kill().unwrap();
        app.wait().unwrap();
        std::fs::remove_file(self.folder.0.join("log")).unwrap();
    }

    /// The older version is offered this and refuses it. It goes on as it was, and leaves nothing.
    fn refused(&mut self, why: &str) {
        self.open();
        self.wait_for(&self.old.clone(), why);
        self.close();
        assert_eq!(self.versions(), self.both(&self.old));
        assert!(!self.leftovers().exists());
    }
}

/// The app that this started and the one that it opened when restarting.
struct Windows {
    first: Option<Child>,
    folder: PathBuf,
}

impl Windows {
    fn new(folder: &Path) -> Self {
        Self {
            first: None,
            folder: folder.to_path_buf(),
        }
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.folder.join("log")).unwrap_or_default()
    }

    fn running(&mut self) -> Vec<u32> {
        // The one started here has to be waited for, or Unix goes on listing it.
        if let Some(first) = &mut self.first {
            let _ = first.try_wait();
        }
        let log = self.log();
        let mut ids: Vec<u32> = log
            .lines()
            .filter_map(|line| line.split(' ').nth(1)?.parse().ok())
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids.retain(|id| is_running(*id));
        ids
    }

    fn close(&mut self) {
        std::fs::write(self.folder.join("close"), "").unwrap();
        let start = Instant::now();
        while !self.running().is_empty() {
            assert!(start.elapsed() < PATIENCE, "it does not close");
            std::thread::sleep(Duration::from_millis(100));
        }
        if let Some(mut first) = self.first.take() {
            first.wait().unwrap();
        }
    }
}

/// Only for what a failed trial leaves: they are all closed otherwise.
impl Drop for Windows {
    fn drop(&mut self) {
        let _ = std::fs::write(self.folder.join("close"), "");
        let start = Instant::now();
        while !self.running().is_empty() && start.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(100));
        }
        for id in self.running() {
            stop(id);
        }
        if let Some(mut first) = self.first.take() {
            let _ = first.kill();
            let _ = first.wait();
        }
    }
}

#[cfg(windows)]
fn is_running(id: u32) -> bool {
    let mut tasklist = Command::new("tasklist");
    let tasklist = tasklist.args(["/NH", "/FO", "CSV", "/FI", &format!("PID eq {id}")]);
    let output = tasklist.output().unwrap();
    // Its number may already belong to somebody else.
    String::from_utf8_lossy(&output.stdout).contains("\"dbcraft.exe\"")
}

#[cfg(unix)]
fn is_running(id: u32) -> bool {
    let mut ps = Command::new("ps");
    let output = ps.args(["-o", "stat=,comm=", "-p", &id.to_string()]);
    let output = output.output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    text.contains("dbcraft") && !text.trim_start().starts_with('Z')
}

/// Only of the ids that `is_running` has just said that are of `dbcraft`.
fn stop(id: u32) {
    let mut command = if cfg!(windows) {
        let mut command = Command::new("taskkill");
        command.args(["/F", "/PID"]);
        command
    } else {
        let mut command = Command::new("kill");
        command.arg("-9");
        command
    };
    let _ = command.arg(id.to_string()).output();
}

/// The server, used by an application of AI.
struct Agent {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
}

impl Agent {
    fn start(trial: &Trial) -> Self {
        let mut command = Command::new(trial.installed("dbcraft-mcp"));
        let command = command
            .env("DBCRAFT_DATA_DIR", &trial.data.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = command.spawn().unwrap();
        let input = child.stdin.take();
        let output = BufReader::new(child.stdout.take().unwrap());
        let mut agent = Self {
            child,
            input,
            output,
        };
        let hello = agent.ask(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"trial","version":"1"}}}"#,
        );
        assert!(hello.contains("serverInfo"), "{hello}");
        agent.say(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
        agent
    }

    fn say(&mut self, message: &str) {
        writeln!(self.input.as_mut().unwrap(), "{message}").unwrap();
    }

    fn ask(&mut self, message: &str) -> String {
        self.say(message);
        let mut answer = String::new();
        self.output.read_line(&mut answer).unwrap();
        answer
    }

    fn works(&mut self) {
        let answer = self.ask(
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"list_connections","arguments":{}}}"#,
        );
        assert!(answer.contains("\"id\":2"), "{answer}");
        assert!(self.child.try_wait().unwrap().is_none());
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        // It ends when nobody talks to it any more.
        self.input.take();
        let _ = self.child.wait();
    }
}

/// Neither by accident: `--all-features` does not compile unless this is asked for too.
#[test]
fn the_option_has_to_be_asked_for_twice() {
    let source = include_str!("../src/trial.rs");
    assert!(source.contains(r#"option_env!("DBCRAFT_BUILD_UPDATE_TRIAL").is_some()"#));
    let release = include_str!("../../../.github/workflows/release.yml");
    assert!(!release.contains("DBCRAFT_BUILD_UPDATE_TRIAL"));
}

/// Whoever has these programs has to trust the server that somebody else chooses.
#[test]
fn what_is_published_never_has_this_option() {
    let release = include_str!("../../../.github/workflows/release.yml");
    let build = "cargo build --locked --release -p dbcraft-ui -p dbcraft-mcp\n";
    assert_eq!(release.matches("cargo build").count(), 1);
    assert!(release.replace("\r\n", "\n").contains(build));
    assert!(!release.contains("features"));
    assert!(release.contains(".github/scripts/check-package.sh"));
    let check = include_str!("../../../.github/scripts/check-package.sh");
    assert!(check.contains("grep -aq DBCRAFT_TRIAL_FOLDER"));
    for manifest in [
        include_str!("../Cargo.toml"),
        include_str!("../../dbcraft-ui/Cargo.toml"),
    ] {
        assert!(!manifest.contains("default = ["));
    }
}

#[test]
#[ignore = "needs the packages of update-trial.sh"]
fn the_older_version_updates_itself_and_opens_the_newer_one() {
    let mut trial = Trial::new();
    assert_eq!(trial.versions(), trial.both(&trial.old));
    trial.open();
    trial.wait_for(&trial.old.clone(), "restart");
    trial.wait_for(&trial.new.clone(), "open");
    assert_eq!(trial.versions(), trial.both(&trial.new));
    // It asks again by itself, and there is nothing newer.
    trial.wait_for(&trial.new.clone(), "up to date");
    trial.wait("clean folder", |t| !t.leftovers().exists());
    // At the start of a line, GitHub shows it with the result of the job.
    if let Some(why) = trial.missing_window() {
        println!("\n::warning::NOT TESTED: the window. The rest of the update did run. {why}");
    }
    let mut names: Vec<_> = std::fs::read_dir(&trial.installed.0)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    names.sort();
    let mut expected = PROGRAMS.map(|name| trial.installed(name));
    expected.sort();
    assert_eq!(names, expected);
    trial.close();
    // What it asked for, and nothing else.
    let requests = trial.server.requests();
    assert_eq!(requests.len(), 5, "{requests:#?}");
}

/// As in a machine whose driver has no usable OpenGL. It says so, and the trial goes on without a
/// window.
#[cfg(windows)]
#[test]
#[ignore = "needs the packages of update-trial.sh"]
fn without_graphics_the_app_says_why_and_the_update_is_still_tried() {
    let mut trial = Trial::new();
    trial.set("no-graphics", "");
    trial.open();
    trial.wait_for(&trial.new.clone(), "up to date");
    for version in [&trial.old, &trial.new] {
        assert!(trial.has_said(version, "no window: "), "{}", trial.log());
    }
    assert_eq!(trial.versions(), trial.both(&trial.new));
    trial.close();
}

#[test]
#[ignore = "needs the packages of update-trial.sh"]
fn an_agent_goes_on_with_its_server_while_it_is_replaced() {
    let mut trial = Trial::new();
    // The app creates the local data, which the server needs.
    trial.offer(&trial.old);
    trial.open();
    trial.wait_for(&trial.old.clone(), "up to date");
    trial.close();
    trial.offer(&trial.new);

    let mut agent = Agent::start(&trial);
    agent.works();
    trial.open();
    trial.wait_for(&trial.new.clone(), "up to date");
    assert_eq!(trial.versions(), trial.both(&trial.new));
    agent.works();
    // The next one that starts from the same path is the new one, at the same time.
    Agent::start(&trial).works();
    agent.works();
    trial.close();
    drop(agent);
    // What was in use could not be deleted on Windows. A later start does it.
    trial.open();
    trial.wait("clean folder", |t| !t.leftovers().exists());
    trial.close();
}

#[test]
#[ignore = "needs the packages of update-trial.sh"]
fn a_signature_of_another_key_is_refused() {
    let mut trial = Trial::new();
    let package = std::fs::read(given("DBCRAFT_TRIAL_NEWER")).unwrap();
    let other = Ed25519KeyPair::generate().unwrap();
    trial.publish_sums(&trial.sums_of(&trial.new, &package), &other);
    trial.refused("La firma de esta versión no es válida");
}

#[test]
#[ignore = "needs the packages of update-trial.sh"]
fn a_package_that_was_changed_is_refused() {
    let mut trial = Trial::new();
    let mut package = std::fs::read(given("DBCRAFT_TRIAL_NEWER")).unwrap();
    let middle = package.len() / 2;
    package[middle] ^= 1;
    trial.answer(&trial.asset(&trial.package_name), Answer::ok(package));
    trial.refused("El paquete descargado no es el que se firmó");
}

#[test]
#[ignore = "needs the packages of update-trial.sh"]
fn an_older_version_is_not_offered() {
    let mut trial = Trial::new();
    trial.offer("0.0.1");
    trial.refused("up to date");
}

/// Signed by the right key, but in its day and for another version.
#[test]
#[ignore = "needs the packages of update-trial.sh"]
fn an_older_version_with_the_name_of_a_newer_one_is_refused() {
    let mut trial = Trial::new();
    let package = std::fs::read(given("DBCRAFT_TRIAL_NEWER")).unwrap();
    trial.publish_sums(&trial.sums_of(&trial.old, &package), &trial.key);
    trial.refused("La firma es de otra versión");
}

#[test]
#[ignore = "needs the packages of update-trial.sh"]
fn a_folder_that_cannot_be_written_only_leads_to_the_page() {
    let mut trial = Trial::new();
    let locked = common::Locked::new(&trial.installed.0);
    let probe = std::fs::write(trial.installed.0.join("x"), "");
    assert!(probe.is_err(), "this user can write everywhere");
    trial.refused("only the page: NoPermission");
    drop(locked);
}

#[test]
#[ignore = "needs the packages of update-trial.sh"]
fn a_cut_during_the_download_changes_nothing_and_it_can_be_tried_again() {
    let mut trial = Trial::new();
    let package = std::fs::read(given("DBCRAFT_TRIAL_NEWER")).unwrap();
    let stops = Answer {
        stop_at: Some(package.len() / 2),
        ..Answer::ok(package.clone())
    };
    trial.answer(&trial.asset(&trial.package_name), stops);
    trial.open();
    let part = trial.leftovers().join("package");
    let size = move || std::fs::metadata(&part).map_or(0, |data| data.len());
    trial.wait("half a package", |_| size() > 1_000_000);
    trial.pull_the_plug();
    assert_eq!(trial.versions(), trial.both(&trial.old));

    trial.publish(&package);
    trial.open();
    trial.wait_for(&trial.new.clone(), "open");
    assert_eq!(trial.versions(), trial.both(&trial.new));
    trial.close();
}

#[test]
#[ignore = "needs the packages of update-trial.sh"]
fn a_cut_between_the_two_programs_is_undone_at_the_next_start() {
    let mut trial = Trial::new();
    trial.set("stop-halfway", "");
    trial.open();
    trial.wait_for(&trial.old.clone(), "halfway");
    trial.pull_the_plug();
    let mixed = [Some(trial.new.clone()), Some(trial.old.clone())];
    assert_eq!(trial.versions(), mixed);

    trial.unset("stop-halfway");
    trial.offer(&trial.old);
    trial.open();
    trial.wait_for(&trial.old.clone(), "up to date");
    trial.wait("clean folder", |t| !t.leftovers().exists());
    assert_eq!(trial.versions(), trial.both(&trial.old));
    trial.close();
}

#[test]
#[ignore = "needs the packages of update-trial.sh"]
fn a_version_that_does_not_run_here_is_not_installed() {
    let mut trial = Trial::new();
    let root = trial.package_name.strip_suffix(".tar.gz");
    let root = root.map_or(String::new(), |stem| format!("{stem}/"));
    let entries = PROGRAMS.map(|name| {
        let name = format!("{root}{name}{}", std::env::consts::EXE_SUFFIX);
        file(&name, b"for another system")
    });
    trial.publish(&package(cfg!(windows), &entries));
    trial.refused("La versión nueva no funciona en este equipo");
}

/// It says its version, so it is installed, and then it does not open. The user is told, and what
/// the design says brings the previous one back: moving its two files.
#[test]
#[ignore = "needs the packages of update-trial.sh"]
fn from_a_version_that_does_not_open_there_is_a_way_back() {
    let mut trial = Trial::new();
    trial.set("cannot-open", &trial.new);
    trial.open();
    trial.wait_for(&trial.old.clone(), "not opened again");
    trial.close();
    assert_eq!(trial.versions(), trial.both(&trial.new));
    let kept = trial.leftovers().join("old-1");
    for name in PROGRAMS {
        std::fs::rename(executable(&kept, name), trial.installed(name)).unwrap();
    }
    assert_eq!(trial.versions(), trial.both(&trial.old));
    trial.offer(&trial.old);
    trial.open();
    trial.wait_for(&trial.old.clone(), "up to date");
    trial.close();
}
