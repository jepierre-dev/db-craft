//! Running the new programs once, before anything depends on them.

use std::io::{self, Read};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::{Duration, Instant};

use semver::Version;

use crate::error::UpdateError;

/// The first time, an antivirus may take long to let it start.
const WAIT: Duration = Duration::from_secs(60);
/// How often it looks at whether the user has cancelled.
const STEP: Duration = Duration::from_millis(20);

type GoOn<'a> = &'a dyn Fn() -> Result<(), UpdateError>;

/// Being tried. It never outlives whoever asks.
struct Trying(Child);

impl Drop for Trying {
    fn drop(&mut self) {
        // It does nothing to one that has already ended.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The version that a program says it is. `None` if it does not run here. The only error is that of
/// `go_on`, when the user cancels. `late` runs if that was while the program was starting, once it
/// has: until then the system does not let anybody delete it.
pub(crate) fn version_of(
    program: &Path,
    go_on: GoOn,
    late: impl FnOnce() + Send + 'static,
) -> Result<Option<Version>, UpdateError> {
    let path = program.to_path_buf();
    let Ok(mut trying) = without_blocking(move || start(&path), go_on, late)? else {
        return Ok(None);
    };
    let ended = wait(&mut trying.0, go_on)?;
    let answered = ended.is_some_and(|status| status.success());
    Ok(answered.then(|| read_version(&mut trying.0)).flatten())
}

/// Starting a program that has just been written can take many seconds on Windows, while the
/// antivirus examines it, and nothing can interrupt that. So another thread waits for it.
fn without_blocking(
    start: impl FnOnce() -> io::Result<Child> + Send + 'static,
    go_on: GoOn,
    late: impl FnOnce() + Send + 'static,
) -> Result<io::Result<Trying>, UpdateError> {
    let (tx, started) = channel();
    let thread = std::thread::Builder::new().name("dbcraft-try".to_string());
    let thread = thread.spawn(move || {
        // If nobody waits for it any more, sending it back ends it.
        if tx.send(start().map(Trying)).is_err() {
            late();
        }
    });
    if let Err(err) = thread {
        return Ok(Err(err));
    }
    loop {
        go_on()?;
        match started.recv_timeout(STEP) {
            Ok(result) => return Ok(result),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(Err(io::ErrorKind::Other.into())),
        }
    }
}

/// `None` if it takes too long.
fn wait(child: &mut Child, go_on: GoOn) -> Result<Option<ExitStatus>, UpdateError> {
    let deadline = Instant::now() + WAIT;
    loop {
        go_on()?;
        match child.try_wait() {
            Ok(Some(status)) => return Ok(Some(status)),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(STEP),
            _ => return Ok(None),
        }
    }
}

fn read_version(child: &mut Child) -> Option<Version> {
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
    go_on: GoOn,
    late: impl FnOnce() + Clone + Send + 'static,
) -> Result<(), UpdateError> {
    names.iter().try_for_each(|name| {
        let answer = version_of(&folder.join(name), go_on, late.clone())?;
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

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::sync::mpsc::channel;

    use super::*;

    /// A program of this system that goes on for longer than any test.
    fn long() -> io::Result<Child> {
        let mut command = if cfg!(windows) {
            let mut command = Command::new("ping");
            command.args(["-n", "600", "127.0.0.1"]);
            command
        } else {
            let mut command = Command::new("sleep");
            command.arg("600");
            command
        };
        command.stdout(Stdio::null()).spawn()
    }

    /// Only so that a fault does not leave the tests waiting for ever.
    const PATIENCE: Duration = Duration::from_secs(20);

    /// The antivirus takes as long as it wants: here, until the user has got an answer.
    #[test]
    fn cancelling_does_not_wait_for_a_program_that_is_starting() {
        let (examined, antivirus) = channel::<()>();
        let (tell, late) = channel();
        let start = move || {
            // If the answer waits for this, it goes on, and then nobody hears the end below.
            antivirus.recv_timeout(PATIENCE).map_err(io::Error::other)?;
            long()
        };
        let asked = Cell::new(0);
        let go_on = || {
            asked.set(asked.get() + 1);
            (asked.get() < 3)
                .then_some(())
                .ok_or(UpdateError::Cancelled)
        };
        let result = without_blocking(start, &go_on, move || tell.send(()).unwrap());
        assert!(matches!(result, Err(UpdateError::Cancelled)));
        assert!(late.try_recv().is_err(), "it has not even started");
        // Now it starts. Nobody wants it: it is stopped, and then there is time to tidy up.
        examined.send(()).unwrap();
        late.recv_timeout(PATIENCE).expect("it goes on");
    }

    #[test]
    fn what_starts_in_time_is_not_late() {
        let (tell, late) = channel::<()>();
        let go_on = || Ok(());
        let trying = without_blocking(long, &go_on, move || drop(tell));
        let mut trying = trying.unwrap().unwrap();
        assert!(trying.0.try_wait().unwrap().is_none());
        assert!(late.recv().is_err());
        let missing = || Err(io::ErrorKind::NotFound.into());
        assert!(without_blocking(missing, &go_on, || ()).unwrap().is_err());
    }
}
