//! Running the new programs once, before anything depends on them.

use std::io::{self, Read};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use semver::Version;

use crate::error::UpdateError;

/// The first time, an antivirus may take long to let it start.
const WAIT: Duration = Duration::from_secs(60);

/// The version that a program says it is. `None` if it does not run here. The only error is that of
/// `go_on`, when the user cancels.
pub(crate) fn version_of(
    program: &Path,
    go_on: &dyn Fn() -> Result<(), UpdateError>,
) -> Result<Option<Version>, UpdateError> {
    let Ok(mut child) = start(program) else {
        return Ok(None);
    };
    let ended = wait(&mut child, go_on);
    if !matches!(ended, Ok(Some(_))) {
        let _ = child.kill();
        let _ = child.wait();
    }
    let answered = ended?.is_some_and(|status| status.success());
    Ok(answered.then(|| read_version(child)).flatten())
}

/// `None` if it takes too long.
fn wait(
    child: &mut Child,
    go_on: &dyn Fn() -> Result<(), UpdateError>,
) -> Result<Option<ExitStatus>, UpdateError> {
    let deadline = Instant::now() + WAIT;
    loop {
        go_on()?;
        match child.try_wait() {
            Ok(Some(status)) => return Ok(Some(status)),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => return Ok(None),
        }
    }
}

fn read_version(mut child: Child) -> Option<Version> {
    // One short line: it fits in the pipe, so it does not block whoever writes it.
    let mut answer = String::new();
    let output = child.stdout.take()?;
    output.take(200).read_to_string(&mut answer).ok()?;
    Version::parse(answer.split_whitespace().nth(1)?).ok()
}

pub(crate) fn check(
    folder: &Path,
    names: &[String],
    version: &Version,
    go_on: &dyn Fn() -> Result<(), UpdateError>,
) -> Result<(), UpdateError> {
    names.iter().try_for_each(|name| {
        let answer = version_of(&folder.join(name), go_on)?;
        let is_good = answer.as_ref() == Some(version);
        is_good.then_some(()).ok_or(UpdateError::DoesNotRun)
    })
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
