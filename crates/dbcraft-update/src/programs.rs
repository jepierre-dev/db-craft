//! Running the new programs once, before anything depends on them.

use std::io::{self, Read};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use semver::Version;

use crate::error::UpdateError;

/// The first time, an antivirus may take long to let it start.
const WAIT: Duration = Duration::from_secs(60);

/// The version that a program says it is. `None` if it does not run here.
pub(crate) fn version_of(program: &Path) -> Option<Version> {
    let mut child = start(program).ok()?;
    let deadline = Instant::now() + WAIT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    // One short line: it fits in the pipe, so it does not block whoever writes it.
    let mut answer = String::new();
    let output = child.stdout.take()?;
    output.take(200).read_to_string(&mut answer).ok()?;
    let version = answer
        .split_whitespace()
        .nth(1)
        .filter(|_| status.success())?;
    Version::parse(version).ok()
}

pub(crate) fn check(folder: &Path, names: &[String], version: &Version) -> Result<(), UpdateError> {
    let is_good = |name: &String| version_of(&folder.join(name)).as_ref() == Some(version);
    let all = names.iter().all(is_good);
    all.then_some(()).ok_or(UpdateError::DoesNotRun)
}

fn start(program: &Path) -> io::Result<Child> {
    let mut command = Command::new(program);
    command
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    // Another thread starting a program at this moment keeps the new file open for an instant.
    for _ in 0..20 {
        match command.spawn() {
            Err(err) if err.kind() == io::ErrorKind::ExecutableFileBusy => {
                std::thread::sleep(Duration::from_millis(50));
            }
            result => return result,
        }
    }
    command.spawn()
}
