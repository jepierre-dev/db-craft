//! `.dbcraft-update`, next to the programs: what is being installed and what was there before.
//!
//! ```text
//! lock      only one window at a time
//! package   while it is downloaded
//! new/      the new programs
//! old-1/    the previous programs, and `done` once all of them have been replaced
//! ```

use std::fs::{self, File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::error::UpdateError;
use crate::installation::Installation;

const NAME: &str = ".dbcraft-update";
const DONE: &str = "done";

pub(crate) struct UpdateFolder {
    programs: PathBuf,
    path: PathBuf,
    lock: Option<File>,
}

impl UpdateFolder {
    /// Takes the turn. If another update was left halfway, it first puts back what it replaced.
    pub fn open(installation: &Installation) -> Result<Self, UpdateError> {
        let programs = installation.folder().to_path_buf();
        let path = programs.join(NAME);
        match fs::create_dir(&path) {
            Err(err) if err.kind() != io::ErrorKind::AlreadyExists => return Err(err.into()),
            _ => {}
        }
        let mut options = File::options();
        let options = options.create(true).write(true).truncate(false);
        let lock = options.open(path.join("lock"))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(UpdateError::Busy),
            Err(TryLockError::Error(err)) => return Err(err.into()),
        }
        let folder = Self {
            programs,
            path,
            lock: Some(lock),
        };
        folder.recover()?;
        folder.clean();
        Ok(folder)
    }

    /// After starting: finishes or undoes what was left, and deletes what is no longer needed.
    pub fn tidy(installation: &Installation) -> Result<(), UpdateError> {
        if installation.folder().join(NAME).is_dir() {
            Self::open(installation)?;
        }
        Ok(())
    }

    pub fn package(&self) -> PathBuf {
        self.path.join("package")
    }

    /// Where the new programs go. Empty.
    pub fn new_programs(&self) -> Result<PathBuf, UpdateError> {
        let path = self.path.join("new");
        fs::create_dir(&path)?;
        Ok(path)
    }

    /// Puts the new programs in place. If one fails, all of them are as before.
    pub fn replace(&self, names: &[String]) -> Result<(), UpdateError> {
        let old = self.new_old()?;
        let new = self.path.join("new");
        for (done, name) in names.iter().enumerate() {
            let current = self.programs.join(name);
            let result = keep_permissions(&current, &new.join(name))
                .and_then(|()| swap(&current, &new.join(name), &old.join(name)));
            if let Err(err) = result {
                self.put_back(&old, &names[..done])?;
                return Err(err.into());
            }
        }
        let done = File::create(old.join(DONE)).and_then(|file| file.sync_all());
        if let Err(err) = done {
            self.put_back(&old, names)?;
            return Err(err.into());
        }
        Ok(())
    }

    /// Without `done`, the programs could be of two different versions.
    fn recover(&self) -> Result<(), UpdateError> {
        for old in self.olds()? {
            if !old.join(DONE).exists() {
                let names =
                    fs::read_dir(&old)?.filter_map(|e| e.ok()?.file_name().into_string().ok());
                self.put_back(&old, &names.collect::<Vec<_>>())?;
            }
        }
        Ok(())
    }

    fn put_back(&self, old: &Path, names: &[String]) -> Result<(), UpdateError> {
        for name in names {
            let current = self.programs.join(name);
            // It may even be running already: an AI client can start it at any moment. The mark
            // goes first, so that nobody ever puts this one back.
            let rejected = self.new_old()?;
            File::create(rejected.join(DONE))?;
            let is_missing = !current.exists();
            let result = if is_missing {
                fs::rename(old.join(name), &current)
            } else {
                swap(&current, &old.join(name), &rejected.join(name))
            };
            result.map_err(|_| UpdateError::NotRestored(old.to_path_buf()))?;
        }
        let _ = fs::remove_dir(old);
        Ok(())
    }

    /// A folder of its own each time: a program that is still running cannot be deleted from the
    /// last one.
    fn new_old(&self) -> Result<PathBuf, UpdateError> {
        for number in 1.. {
            let path = self.path.join(format!("old-{number}"));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(path),
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
                Err(err) => return Err(err.into()),
            }
        }
        unreachable!("there is always a free number")
    }

    fn olds(&self) -> io::Result<Vec<PathBuf>> {
        let entries = fs::read_dir(&self.path)?.filter_map(Result::ok);
        let is_old = |e: &fs::DirEntry| e.file_name().to_string_lossy().starts_with("old-");
        Ok(entries.filter(is_old).map(|e| e.path()).collect())
    }

    /// What cannot be deleted because it is running stays for another time.
    fn clean(&self) {
        let _ = fs::remove_file(self.package());
        let _ = fs::remove_dir_all(self.path.join("new"));
        for old in self.olds().unwrap_or_default() {
            let done = old.join(DONE);
            if done.exists() {
                delete_all_but(&old, &done);
                // The mark goes last, or what is left would be put back.
                if fs::read_dir(&old).is_ok_and(|entries| entries.count() == 1) {
                    let _ = fs::remove_file(done);
                }
            }
            let _ = fs::remove_dir(&old);
        }
    }
}

impl Drop for UpdateFolder {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.package());
        let _ = fs::remove_dir_all(self.path.join("new"));
        // With nothing else in it, the folder is not needed.
        let entries = fs::read_dir(&self.path).map(Iterator::count);
        if entries.is_ok_and(|count| count == 1) {
            let _ = fs::remove_file(self.path.join("lock"));
        }
        self.lock.take();
        let _ = fs::remove_dir(&self.path);
    }
}

fn delete_all_but(folder: &Path, kept: &Path) {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    for path in entries.map(|e| e.path()).filter(|path| path != kept) {
        let _ = fs::remove_file(path);
    }
}

/// `new` takes the place of `current`, which goes to `old`. `current` may be running, and there
/// is always one of the two under its name if the disk has hard links.
fn swap(current: &Path, new: &Path, old: &Path) -> io::Result<()> {
    patiently(|| {
        if fs::hard_link(current, old).is_ok() {
            // Windows only accepts it for a program that is running if it has another name left.
            if fs::rename(new, current).is_ok() {
                return Ok(());
            }
            fs::remove_file(old)?;
        }
        fs::rename(current, old)?;
        fs::rename(new, current).inspect_err(|_| {
            let _ = fs::rename(old, current);
        })
    })
}

/// The antivirus opens every new program for a moment, and Windows refuses to move it meanwhile.
fn patiently(work: impl Fn() -> io::Result<()>) -> io::Result<()> {
    let tries = if cfg!(windows) { 15 } else { 1 };
    for _ in 1..tries {
        match work() {
            Err(err) if is_in_use(&err) => std::thread::sleep(Duration::from_millis(200)),
            result => return result,
        }
    }
    work()
}

fn is_in_use(err: &io::Error) -> bool {
    const SHARING_VIOLATION: i32 = 32;
    err.kind() == io::ErrorKind::PermissionDenied || err.raw_os_error() == Some(SHARING_VIOLATION)
}

#[cfg(unix)]
fn keep_permissions(current: &Path, new: &Path) -> io::Result<()> {
    fs::set_permissions(new, fs::metadata(current)?.permissions())
}

/// They come from the folder.
#[cfg(not(unix))]
fn keep_permissions(_current: &Path, _new: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::tests::TempDir;

    struct World {
        dir: TempDir,
        installation: Installation,
        names: Vec<String>,
    }

    impl World {
        fn new() -> Self {
            let dir = TempDir::new();
            let suffix = std::env::consts::EXE_SUFFIX;
            for name in ["dbcraft", "dbcraft-mcp"] {
                fs::write(dir.0.join(format!("{name}{suffix}")), "old").unwrap();
            }
            let app = dir.0.join(format!("dbcraft{suffix}"));
            let installation = Installation::of(&app).unwrap();
            let names = installation.programs();
            Self {
                dir,
                installation,
                names,
            }
        }

        fn open(&self) -> UpdateFolder {
            UpdateFolder::open(&self.installation).unwrap()
        }

        fn with_new(&self) -> UpdateFolder {
            let folder = self.open();
            let new = folder.new_programs().unwrap();
            for name in &self.names {
                fs::write(new.join(name), "new").unwrap();
            }
            folder
        }

        fn contents(&self) -> Vec<String> {
            let read = |name| fs::read_to_string(self.dir.0.join(name)).unwrap();
            self.names.iter().map(read).collect()
        }

        fn is_clean(&self) -> bool {
            !self.dir.0.join(NAME).exists()
        }
    }

    #[test]
    fn replaces_everything_and_keeps_the_previous_one_until_the_next_start() {
        let world = World::new();
        let folder = world.with_new();
        folder.replace(&world.names).unwrap();
        drop(folder);
        assert_eq!(world.contents(), ["new", "new"]);
        let old = world.dir.0.join(NAME).join("old-1");
        for name in &world.names {
            assert_eq!(fs::read_to_string(old.join(name)).unwrap(), "old");
        }
        UpdateFolder::tidy(&world.installation).unwrap();
        assert_eq!(world.contents(), ["new", "new"]);
        assert!(world.is_clean());
    }

    #[test]
    fn a_failure_halfway_puts_back_the_first_program() {
        let world = World::new();
        let folder = world.with_new();
        // The server is replaced before the app fails.
        fs::remove_file(folder.path.join("new").join(&world.names[1])).unwrap();
        assert!(folder.replace(&world.names).is_err());
        assert_eq!(world.contents(), ["old", "old"]);
        drop(folder);
        UpdateFolder::tidy(&world.installation).unwrap();
        assert_eq!(world.contents(), ["old", "old"]);
        assert!(world.is_clean());
    }

    #[test]
    fn the_next_start_undoes_what_a_power_cut_left_halfway() {
        for replaced in 0..=2 {
            let world = World::new();
            let folder = world.with_new();
            let old = folder.new_old().unwrap();
            for name in &world.names[..replaced] {
                let current = world.dir.0.join(name);
                swap(
                    &current,
                    &folder.path.join("new").join(name),
                    &old.join(name),
                )
                .unwrap();
            }
            drop(folder);
            UpdateFolder::tidy(&world.installation).unwrap();
            assert_eq!(world.contents(), ["old", "old"], "{replaced}");
            UpdateFolder::tidy(&world.installation).unwrap();
            assert!(world.is_clean(), "{replaced}");
        }
    }

    #[test]
    fn a_missing_program_comes_back() {
        // Only possible in a disk without hard links.
        let world = World::new();
        let folder = world.open();
        let old = folder.new_old().unwrap();
        fs::rename(world.dir.0.join(&world.names[0]), old.join(&world.names[0])).unwrap();
        drop(folder);
        UpdateFolder::tidy(&world.installation).unwrap();
        assert_eq!(world.contents(), ["old", "old"]);
    }

    #[test]
    fn only_one_window_at_a_time() {
        let world = World::new();
        let first = world.open();
        let second = UpdateFolder::open(&world.installation);
        assert!(matches!(second, Err(UpdateError::Busy)));
        drop(first);
        drop(world.open());
        assert!(world.is_clean());
    }

    #[test]
    fn without_hard_links_it_also_replaces() {
        let world = World::new();
        let folder = world.with_new();
        let old = folder.new_old().unwrap();
        let name = &world.names[0];
        // The name is taken, so the link fails; the rename then takes its place.
        fs::write(old.join(name), "").unwrap();
        let current = world.dir.0.join(name);
        swap(
            &current,
            &folder.path.join("new").join(name),
            &old.join(name),
        )
        .unwrap();
        assert_eq!(world.contents(), ["new", "old"]);
        assert_eq!(fs::read_to_string(old.join(name)).unwrap(), "old");
    }
}
