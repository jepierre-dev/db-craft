//! An installed copy, a server with a release and the key that signs it.
#![allow(dead_code)] // Each test uses a part.

pub mod packages;
pub mod server;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use aws_lc_rs::digest::{digest, SHA256};
use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
use dbcraft_update::{Platform, Source, Updater, Version};

use packages::{file, package, Entry, TempDir};
use server::{Answer, Server};

pub const LIST: &str = "api.github.com/repos/jepierre-dev/db-craft/releases?per_page=10";
const ASSETS: &str = "release-assets.githubusercontent.com";

/// The version of a program that never answers which one it is.
pub const HANGS: &str = "hangs";

fn key() -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[42; 32]).unwrap()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn sign(message: &[u8]) -> String {
    hex(key().sign(message).as_ref()) + "\n"
}

pub fn sums(version: &str, package: &str, bytes: &[u8]) -> String {
    let sum = hex(digest(&SHA256, bytes).as_ref());
    format!("# DB Craft {version}\n{sum}  {package}\n")
}

/// Answers of the server by address. They can be changed while it runs.
type Answers = Arc<Mutex<HashMap<String, Answer>>>;

pub struct World {
    pub dir: TempDir,
    pub server: Server,
    pub version: String,
    answers: Answers,
}

impl World {
    /// Version 0.4.0 installed and 0.5.0 published, with everything in order.
    pub fn new() -> Self {
        let dir = TempDir::new();
        for name in ["dbcraft", "dbcraft-mcp"] {
            write_program(&dir.0.join(program(name)), "0.4.0");
        }
        let answers = Answers::default();
        let table = Arc::clone(&answers);
        let server = Server::start(move |address| {
            let table = table.lock().unwrap();
            table.get(address).cloned().unwrap_or(Answer::status(404))
        });
        let world = Self {
            dir,
            server,
            version: "0.5.0".to_string(),
            answers,
        };
        let notes = "## Novedades\\n\\n- **Algo** [nuevo](https://example.com)";
        // Finished versions, with the mark of pre-release or without it.
        let list = format!(
            r#"[{{"tag_name":"v0.5.0","draft":false,"prerelease":false,"body":"{notes}"}},
                {{"tag_name":"v0.4.0","draft":false,"prerelease":true,"body":null}}]"#
        );
        let list = Answer {
            chunked: true,
            ..Answer::ok(list)
        };
        world.answer(LIST, list);
        world.publish(&world.good_package("0.5.0"));
        world
    }

    pub fn answer(&self, address: &str, answer: Answer) {
        let mut answers = self.answers.lock().unwrap();
        answers.insert(address.to_string(), answer);
    }

    /// Address of a file of the release.
    pub fn asset(&self, name: &str) -> String {
        let version = &self.version;
        format!("github.com/jepierre-dev/db-craft/releases/download/v{version}/{name}")
    }

    pub fn package_name(&self) -> String {
        let (system, extension) = match Platform::current().expect("a system with packages") {
            Platform::WindowsX64 => ("windows-x86_64", "zip"),
            Platform::LinuxX64 => ("linux-x86_64", "tar.gz"),
            Platform::MacosArm64 => ("macos-aarch64", "tar.gz"),
        };
        format!("dbcraft-v{}-{system}.{extension}", self.version)
    }

    /// With programs that say they are `version`. Each one is only made once: without
    /// optimizations, compressing takes longer than the rest of a test.
    pub fn good_package(&self, version: &str) -> Vec<u8> {
        type Made = Mutex<HashMap<(String, String), Vec<u8>>>;
        static MADE: OnceLock<Made> = OnceLock::new();
        let mut made = MADE.get_or_init(Made::default).lock().unwrap();
        let key = (self.package_name(), version.to_string());
        let package = made
            .entry(key)
            .or_insert_with(|| self.make_package(version));
        package.clone()
    }

    fn make_package(&self, version: &str) -> Vec<u8> {
        let scratch = TempDir::new();
        let entries = ["dbcraft-mcp", "dbcraft"].map(|name| {
            let path = scratch.0.join(name);
            write_program(&path, version);
            self.entry(&program(name), &std::fs::read(path).unwrap())
        });
        self.pack(&entries)
    }

    pub fn entry(&self, name: &str, content: &[u8]) -> Entry {
        let package = self.package_name();
        let root = package
            .strip_suffix(".tar.gz")
            .map(|stem| format!("{stem}/"));
        file(&(root.unwrap_or_default() + name), content)
    }

    pub fn pack(&self, entries: &[Entry]) -> Vec<u8> {
        package(cfg!(windows), entries)
    }

    /// The package, its sum and the signature, with the detour that GitHub makes.
    pub fn publish(&self, bytes: &[u8]) {
        let name = self.package_name();
        self.publish_sums(&sums(&self.version, &name, bytes));
        self.publish_package(Answer::ok(bytes));
    }

    pub fn publish_sums(&self, sums: &str) {
        self.answer(&self.asset("SHA256SUMS.txt"), Answer::ok(sums));
        let signature = sign(sums.as_bytes());
        self.answer(&self.asset("SHA256SUMS.txt.sig"), Answer::ok(signature));
    }

    pub fn publish_package(&self, answer: Answer) {
        let detour = format!("https://{ASSETS}/package?sig=x%2By");
        self.answer(&self.asset(&self.package_name()), Answer::redirect(&detour));
        self.answer(&format!("{ASSETS}/package?sig=x%2By"), answer);
    }

    pub fn source(&self) -> Source {
        Source {
            keys: vec![key().public_key().as_ref().try_into().unwrap()],
            local: Some((Server::roots(), self.server.address)),
            patience: Duration::from_secs(600),
        }
    }

    pub fn updater(&self) -> Updater {
        let current = Version::new(0, 4, 0);
        Updater::new(current, Some(self.installed("dbcraft")), self.source())
    }

    pub fn installed(&self, name: &str) -> PathBuf {
        self.dir.0.join(program(name))
    }

    /// Where an update keeps the previous programs.
    pub fn kept(&self) -> PathBuf {
        self.dir.0.join(".dbcraft-update").join("old-1")
    }

    /// What both programs answer now.
    pub fn installed_versions(&self) -> [String; 2] {
        ["dbcraft", "dbcraft-mcp"].map(|name| {
            let mut command = Command::new(self.installed(name));
            let output = command.arg("--version").output().unwrap();
            let answer = String::from_utf8(output.stdout).unwrap();
            answer.split_whitespace().nth(1).unwrap().to_string()
        })
    }

    /// Until only the programs are left. If it was cancelled while one was starting, what was
    /// downloaded can only be deleted once it has.
    pub fn wait_until_tidy(&self) {
        let start = std::time::Instant::now();
        while self.files().len() != 2 {
            assert!(start.elapsed().as_secs() < 120, "{:?}", self.files());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Names in the installed folder.
    pub fn files(&self) -> Vec<String> {
        let entries = std::fs::read_dir(&self.dir.0).unwrap();
        let mut names: Vec<_> = entries
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }
}

fn program(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

#[cfg(unix)]
fn write_program(path: &Path, version: &str) {
    use std::os::unix::fs::PermissionsExt;
    let text = format!(
        "#!/bin/sh\nif [ \"$1\" = --version ]; then [ {version} = {HANGS} ] && exec sleep 300; \
         echo stand-in {version}; else echo running; exec cat > /dev/null; fi\n"
    );
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(windows)]
fn write_program(path: &Path, version: &str) {
    let test = std::env::current_exe().unwrap();
    let mut built = test
        .ancestors()
        .map(|dir| dir.join("examples/stand_in.exe"));
    let stand_in = built.find(|path| path.is_file());
    let stand_in = stand_in.expect("run first: cargo build -p dbcraft-update --examples");
    let mut bytes = std::fs::read(stand_in).unwrap();
    bytes.extend(format!("VERSION={version}").as_bytes());
    std::fs::write(path, bytes).unwrap();
}

/// A program that goes on running until this is dropped, as an AI client does with the server.
pub struct Running {
    child: Child,
    _output: ChildStdout,
}

impl Running {
    pub fn start(program: &Path) -> Self {
        let mut command = Command::new(program);
        let command = command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = command.spawn().unwrap();
        // Until it says that it is running.
        let mut output = child.stdout.take().unwrap();
        std::io::Read::read_exact(&mut output, &mut [0; 7]).unwrap();
        Self {
            child,
            _output: output,
        }
    }

    pub fn is_alive(&mut self) -> bool {
        self.child.try_wait().unwrap().is_none()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.child.stdin.take();
        let _ = self.child.wait();
    }
}

/// Until it is dropped, nobody can write in the folder.
pub struct Locked(PathBuf);

impl Locked {
    pub fn new(folder: &Path) -> Self {
        Self::set(folder, true);
        Self(folder.to_path_buf())
    }

    #[cfg(unix)]
    fn set(folder: &Path, locked: bool) {
        use std::os::unix::fs::PermissionsExt;
        let mode = if locked { 0o555 } else { 0o755 };
        let permissions = std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(folder, permissions).unwrap();
    }

    #[cfg(windows)]
    fn set(folder: &Path, locked: bool) {
        // Everybody, by its number because its name depends on the language.
        let what = if locked {
            ["/deny", "*S-1-1-0:(WD,AD,DC)"]
        } else {
            ["/remove:d", "*S-1-1-0"]
        };
        let mut icacls = Command::new("icacls");
        let output = icacls.arg(folder).args(what).output().unwrap();
        assert!(output.status.success());
    }
}

impl Drop for Locked {
    fn drop(&mut self) {
        Self::set(&self.0, false);
    }
}
