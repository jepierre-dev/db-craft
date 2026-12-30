//! `.dbcraft-update`, next to the programs: what is being installed and what was there before.
//!
//! ```text
//! lock      only one window at a time
//! package   while it is downloaded
//! new-1/    the new programs
//! old-1/    the previous programs, a `note` of what was being done, and `done` once there is
//!           nothing to put back from here
//! ```
//!
//! What is found here is only believed as far as the note goes, and links are never followed.

use std::fs::{self, File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use semver::Version;

use crate::error::UpdateError;
use crate::installation::{known_programs, Installation};
use crate::note::{is_file, sum_of_file, Note, Replaced};

const NAME: &str = ".dbcraft-update";
const DONE: &str = "done";

pub(crate) struct UpdateFolder {
    programs: PathBuf,
    path: PathBuf,
    /// The version of this program, which is not always the installed one.
    current: Version,
    /// A copy that should have gone back and is not what its note says.
    bad_copy: Option<PathBuf>,
    lock: Option<File>,
}

impl UpdateFolder {
    /// Takes the turn. If another update was left halfway, it first puts back what it replaced.
    pub fn open(installation: &Installation, current: &Version) -> Result<Self, UpdateError> {
        let programs = installation.folder().to_path_buf();
        let path = programs.join(NAME);
        match fs::create_dir(&path) {
            Err(err) if err.kind() != io::ErrorKind::AlreadyExists => return Err(err.into()),
            _ => {}
        }
        if !is_folder(&path) {
            let err = io::Error::other(format!("«{NAME}» no es una carpeta"));
            return Err(UpdateError::Disk(err));
        }
        let mut options = File::options();
        let options = options.create(true).write(true).truncate(false);
        let lock = options.open(path.join("lock"))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(UpdateError::Busy),
            Err(TryLockError::Error(err)) => return Err(err.into()),
        }
        let mut folder = Self {
            programs,
            path,
            current: current.clone(),
            bad_copy: None,
            lock: Some(lock),
        };
        folder.recover()?;
        folder.clean();
        Ok(folder)
    }

    /// After starting: finishes or undoes what was left, and deletes what is no longer needed.
    pub fn tidy(installation: &Installation, current: &Version) -> Result<(), UpdateError> {
        if is_folder(&installation.folder().join(NAME)) {
            let mut folder = Self::open(installation, current)?;
            if let Some(copy) = folder.bad_copy.take() {
                return Err(UpdateError::BadCopy(copy));
            }
        }
        Ok(())
    }

    pub fn package(&self) -> PathBuf {
        self.path.join("package")
    }

    /// Where the new programs go. Empty.
    pub fn new_programs(&self) -> Result<PathBuf, UpdateError> {
        self.numbered("new")
    }

    /// Puts the programs of `new` in place. If one fails, all of them are as before.
    /// `from` is the installed version, which may be later than that of this window.
    pub fn replace(
        &self,
        new: &Path,
        names: &[String],
        from: Option<Version>,
        version: &Version,
    ) -> Result<(), UpdateError> {
        let sums = |name: &String| {
            let sum = |folder: &Path| {
                let sum = sum_of_file(&folder.join(name))?;
                sum.ok_or(io::Error::from(io::ErrorKind::NotFound))
            };
            Ok(Replaced {
                name: name.clone(),
                old: sum(&self.programs)?,
                new: sum(new)?,
            })
        };
        let note = Note {
            from,
            to: version.clone(),
            programs: names.iter().map(sums).collect::<io::Result<_>>()?,
        };
        let old = self.numbered("old")?;
        note.write(&old)?;
        let replaced = names.iter().try_for_each(|name| {
            let current = self.programs.join(name);
            keep_permissions(&current, &new.join(name))?;
            swap(&current, &new.join(name), &old.join(name))?;
            #[cfg(feature = "trial")]
            crate::trial::wait_if_halfway();
            Ok(())
        });
        let finished = replaced.and_then(|()| mark_done(&old));
        finished.or_else(|err| {
            self.put_back(&old, &note)?;
            Err(err.into())
        })
    }

    /// Without `done`, the programs could be of two different versions.
    fn recover(&mut self) -> Result<(), UpdateError> {
        for old in self.olds()? {
            if is_done(&old) {
                continue;
            }
            // It is written before replacing anything.
            let Some(note) = Note::read(&old, &known_programs()) else {
                mark_done(&old)?;
                continue;
            };
            let mut installed = Vec::new();
            for program in &note.programs {
                installed.push((program, sum_of_file(&self.programs.join(&program.name))?));
            }
            if installed.iter().all(|(p, sum)| *sum == Some(p.new)) {
                // Only the mark was left to do.
                mark_done(&old)?;
            } else if installed
                .iter()
                .any(|(p, sum)| sum.is_some_and(|sum| sum != p.old && sum != p.new))
            {
                tracing::info!(
                    "no se deshace la actualización a la {}: se ha instalado otra a mano",
                    note.to
                );
                close(&old)?;
            } else {
                match self.put_back(&old, &note) {
                    // It stays as it is. Installing another version is what repairs it, so this
                    // does not get in the way.
                    Err(UpdateError::BadCopy(copy)) => self.bad_copy = Some(copy),
                    result => result?,
                }
            }
        }
        Ok(())
    }

    fn put_back(&self, old: &Path, note: &Note) -> Result<(), UpdateError> {
        // All of them before moving any.
        for program in &note.programs {
            let installed = sum_of_file(&self.programs.join(&program.name))?;
            let previous = old.join(&program.name);
            if installed != Some(program.old)
                && is_file(&previous)
                && sum_of_file(&previous)? != Some(program.old)
            {
                return Err(UpdateError::BadCopy(previous));
            }
        }
        let restored = note.programs.iter().try_for_each(|program| {
            let (current, previous) = (self.programs.join(&program.name), old.join(&program.name));
            let installed = sum_of_file(&current)?;
            // Also when both are names of the same file: for Unix, renaming one over the other is
            // doing nothing, and the second name would stay here.
            if installed == Some(program.old) || !is_file(&previous) {
                return Ok(());
            }
            if installed.is_none() {
                return fs::rename(previous, current);
            }
            // It may even be running already: an AI client can start it at any moment. The mark
            // goes first, so that nobody ever puts this one back.
            let rejected = self.numbered("old").map_err(io::Error::other)?;
            mark_done(&rejected)?;
            swap(&current, &previous, &rejected.join(&program.name))
        });
        let closed = restored.and_then(|()| close(old));
        closed.map_err(|_| UpdateError::NotRestored(old.to_path_buf()))
    }

    /// A folder of its own each time: a program that is still running, or that the antivirus is
    /// examining, cannot be deleted from the last one.
    fn numbered(&self, name: &str) -> Result<PathBuf, UpdateError> {
        for number in 1.. {
            let path = self.path.join(format!("{name}-{number}"));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(path),
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
                Err(err) => return Err(err.into()),
            }
        }
        unreachable!("there is always a free number")
    }

    fn olds(&self) -> io::Result<Vec<PathBuf>> {
        self.all_numbered("old-")
    }

    fn all_numbered(&self, start: &str) -> io::Result<Vec<PathBuf>> {
        let entries = fs::read_dir(&self.path)?.filter_map(Result::ok);
        let is_one = |e: &fs::DirEntry| e.file_name().to_string_lossy().starts_with(start);
        let found = entries.filter(is_one).map(|e| e.path());
        Ok(found.filter(|path| is_folder(path)).collect())
    }

    /// What has not been installed. What is in use stays for another time.
    fn clean_new(&self) {
        let _ = fs::remove_file(self.package());
        for new in self.all_numbered("new-").unwrap_or_default() {
            let _ = fs::remove_dir_all(new);
        }
    }

    /// The previous version stays until this program is the one that took its place, or a later
    /// one: that is how it is known that it can open. What cannot be deleted because it is running
    /// stays for another time.
    fn clean(&self) {
        self.clean_new();
        for old in self.olds().unwrap_or_default() {
            let note = Note::read(&old, &known_programs());
            if !is_done(&old) || note.is_some_and(|note| note.to > self.current) {
                continue;
            }
            let done = old.join(DONE);
            delete_all_but(&old, &done);
            // The mark goes last, or what is left would be put back.
            if fs::read_dir(&old).is_ok_and(|entries| entries.count() == 1) {
                let _ = fs::remove_file(done);
            }
            let _ = fs::remove_dir(&old);
        }
    }
}

impl Drop for UpdateFolder {
    fn drop(&mut self) {
        self.clean_new();
        // With nothing else in it, the folder is not needed.
        let entries = fs::read_dir(&self.path).map(Iterator::count);
        if entries.is_ok_and(|count| count == 1) {
            let _ = fs::remove_file(self.path.join("lock"));
        }
        if let Some(lock) = self.lock.take() {
            // Closing it is not enough: on Unix, a program that another thread is starting has a
            // copy of it until it runs, and that copy would keep the turn.
            let _ = lock.unlock();
        }
        let _ = fs::remove_dir(&self.path);
    }
}

/// A folder of its own, not a link to another one.
fn is_folder(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|data| data.is_dir())
}

fn is_done(old: &Path) -> bool {
    is_file(&old.join(DONE))
}

fn mark_done(old: &Path) -> io::Result<()> {
    File::create(old.join(DONE))?.sync_all()
}

/// There is nothing to keep here: neither to go back, nor until the new version opens.
fn close(old: &Path) -> io::Result<()> {
    mark_done(old)?;
    Note::delete(old);
    Ok(())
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

    const OLD: Version = Version::new(0, 4, 0);
    const NEW: Version = Version::new(0, 5, 0);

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
            UpdateFolder::open(&self.installation, &OLD).unwrap()
        }

        fn with_new(&self) -> UpdateFolder {
            let folder = self.open();
            let new = folder.new_programs().unwrap();
            for name in &self.names {
                fs::write(new.join(name), "new").unwrap();
            }
            folder
        }

        /// As if the power had failed with that many programs in their place.
        fn cut_after(&self, replaced: usize) -> PathBuf {
            let folder = self.with_new();
            let old = folder.numbered("old").unwrap();
            let sum = |path: PathBuf| sum_of_file(&path).unwrap().unwrap();
            let new = folder.path.join("new-1");
            let programs = self.names.iter().map(|name| Replaced {
                name: name.clone(),
                old: sum(self.dir.0.join(name)),
                new: sum(new.join(name)),
            });
            let note = Note {
                from: Some(OLD),
                to: NEW,
                programs: programs.collect(),
            };
            note.write(&old).unwrap();
            for name in &self.names[..replaced] {
                swap(&self.dir.0.join(name), &new.join(name), &old.join(name)).unwrap();
            }
            old
        }

        fn contents(&self) -> Vec<String> {
            let read = |name| fs::read_to_string(self.dir.0.join(name)).unwrap();
            self.names.iter().map(read).collect()
        }

        fn tidy(&self) {
            UpdateFolder::tidy(&self.installation, &OLD).unwrap();
        }

        fn is_clean(&self) -> bool {
            !self.dir.0.join(NAME).exists()
        }
    }

    /// The programs of the last attempt may still be starting, and then they cannot be touched.
    #[test]
    fn each_attempt_has_a_folder_of_its_own() {
        let world = World::new();
        let folder = world.with_new();
        let first = folder.path.join("new-1");
        let second = folder.new_programs().unwrap();
        assert_ne!(first, second);
        assert_eq!(fs::read_dir(&second).unwrap().count(), 0);
        for name in &world.names {
            assert_eq!(fs::read_to_string(first.join(name)).unwrap(), "new");
        }
        drop(folder);
        world.tidy();
        assert!(world.is_clean());
    }

    #[test]
    fn replaces_everything_and_keeps_the_previous_one_until_the_next_start() {
        let world = World::new();
        let folder = world.with_new();
        folder
            .replace(&folder.path.join("new-1"), &world.names, Some(OLD), &NEW)
            .unwrap();
        drop(folder);
        assert_eq!(world.contents(), ["new", "new"]);
        let old = world.dir.0.join(NAME).join("old-1");
        for name in &world.names {
            assert_eq!(fs::read_to_string(old.join(name)).unwrap(), "old");
        }
        // Another window of the old version does not know whether the new one works.
        world.tidy();
        assert!(old.exists());
        UpdateFolder::tidy(&world.installation, &NEW).unwrap();
        assert_eq!(world.contents(), ["new", "new"]);
        assert!(world.is_clean());
    }

    #[test]
    fn a_failure_halfway_puts_back_the_first_program() {
        let world = World::new();
        let folder = world.with_new();
        // The server is replaced before the app fails.
        fs::remove_file(folder.path.join("new-1").join(&world.names[1])).unwrap();
        assert!(folder
            .replace(&folder.path.join("new-1"), &world.names, Some(OLD), &NEW)
            .is_err());
        assert_eq!(world.contents(), ["old", "old"]);
        drop(folder);
        world.tidy();
        assert_eq!(world.contents(), ["old", "old"]);
        assert!(world.is_clean());
    }

    #[test]
    fn the_next_start_undoes_what_a_power_cut_left_halfway() {
        for replaced in 0..=2 {
            let world = World::new();
            world.cut_after(replaced);
            world.tidy();
            // With both in their place, only the mark was missing.
            let expected = if replaced == 2 { "new" } else { "old" };
            assert_eq!(world.contents(), [expected, expected], "{replaced}");
            assert_eq!(world.is_clean(), replaced < 2, "{replaced}");
            UpdateFolder::tidy(&world.installation, &NEW).unwrap();
            assert_eq!(world.contents(), [expected, expected], "{replaced}");
            assert!(world.is_clean(), "{replaced}");
        }
    }

    #[test]
    fn a_missing_program_comes_back() {
        // Only possible in a disk without hard links.
        let world = World::new();
        let old = world.cut_after(0);
        fs::rename(world.dir.0.join(&world.names[0]), old.join(&world.names[0])).unwrap();
        world.tidy();
        assert_eq!(world.contents(), ["old", "old"]);
        assert!(world.is_clean());
    }

    #[test]
    fn without_a_whole_note_nothing_is_put_back() {
        let world = World::new();
        let old = world.cut_after(1);
        fs::write(old.join("note"), "0.4.0 -> 0.5").unwrap();
        world.tidy();
        assert_eq!(world.contents(), ["new", "old"]);
        assert!(world.is_clean());
    }

    #[test]
    fn a_copy_that_is_not_what_the_note_says_does_not_come_back() {
        let world = World::new();
        let old = world.cut_after(1);
        let copy = old.join(&world.names[0]);
        fs::write(&copy, "damaged").unwrap();
        // Neither the first time nor later, and it does not stop the next update.
        for _ in 0..2 {
            let result = UpdateFolder::tidy(&world.installation, &OLD);
            assert!(matches!(result, Err(UpdateError::BadCopy(path)) if path == copy));
            assert_eq!(world.contents(), ["new", "old"]);
            assert_eq!(fs::read_to_string(&copy).unwrap(), "damaged");
        }
        let folder = world.with_new();
        for name in &world.names {
            fs::write(folder.path.join("new-1").join(name), "newer").unwrap();
        }
        folder
            .replace(&folder.path.join("new-1"), &world.names, None, &NEW)
            .unwrap();
        drop(folder);
        world.tidy();
        assert_eq!(world.contents(), ["newer", "newer"]);
        assert!(!copy.exists());
    }

    #[test]
    fn only_one_window_at_a_time() {
        let world = World::new();
        let first = world.open();
        let second = UpdateFolder::open(&world.installation, &OLD);
        assert!(matches!(second, Err(UpdateError::Busy)));
        drop(first);
        drop(world.open());
        assert!(world.is_clean());
    }

    /// Another thread may be starting a program: until it is running, it has a copy of every open
    /// file, and the turn of whoever has already finished is not its own.
    #[test]
    fn a_copy_of_the_lock_does_not_keep_the_turn() {
        let world = World::new();
        world.cut_after(2);
        let first = world.open();
        let copy = first.lock.as_ref().unwrap().try_clone().unwrap();
        drop(first);
        // The same file: what is there to keep did not let it be deleted.
        assert!(world.dir.0.join(NAME).join("lock").exists());
        drop(world.open());
        drop(copy);
    }

    #[test]
    fn without_hard_links_it_also_replaces() {
        let world = World::new();
        let folder = world.with_new();
        let old = folder.numbered("old").unwrap();
        let name = &world.names[0];
        // The name is taken, so the link fails; the rename then takes its place.
        fs::write(old.join(name), "").unwrap();
        let current = world.dir.0.join(name);
        swap(
            &current,
            &folder.path.join("new-1").join(name),
            &old.join(name),
        )
        .unwrap();
        assert_eq!(world.contents(), ["new", "old"]);
        assert_eq!(fs::read_to_string(old.join(name)).unwrap(), "old");
    }

    #[test]
    fn what_was_installed_by_hand_after_a_cut_stays() {
        let world = World::new();
        world.cut_after(1);
        for name in &world.names {
            fs::write(world.dir.0.join(name), "by hand").unwrap();
        }
        world.tidy();
        assert_eq!(world.contents(), ["by hand", "by hand"]);
        assert!(world.is_clean());
    }

    /// Cut after the second name and before the new file takes the first one.
    #[test]
    fn a_second_name_of_the_same_file_does_not_come_back_later() {
        let world = World::new();
        let old = world.cut_after(0);
        let name = &world.names[0];
        fs::hard_link(world.dir.0.join(name), old.join(name)).unwrap();
        world.tidy();
        assert_eq!(world.contents(), ["old", "old"]);
        assert!(world.is_clean());

        let folder = world.with_new();
        folder
            .replace(&folder.path.join("new-1"), &world.names, Some(OLD), &NEW)
            .unwrap();
        drop(folder);
        world.tidy();
        world.tidy();
        assert_eq!(world.contents(), ["new", "new"]);
    }

    #[cfg(windows)]
    fn link_folder(from: &Path, to: &Path) {
        let mut cmd = std::process::Command::new("cmd");
        let cmd = cmd.args(["/c", "mklink", "/J"]).arg(from).arg(to);
        assert!(cmd.output().unwrap().status.success());
    }

    #[cfg(unix)]
    fn link_folder(from: &Path, to: &Path) {
        std::os::unix::fs::symlink(to, from).unwrap();
    }

    #[test]
    fn links_are_neither_followed_nor_emptied() {
        for has_mark in [true, false] {
            for is_whole_folder in [true, false] {
                let world = World::new();
                let other = TempDir::new();
                let inside = if is_whole_folder {
                    other.0.join("old-9")
                } else {
                    other.0.clone()
                };
                fs::create_dir_all(&inside).unwrap();
                for name in world.names.iter().map(String::as_str).chain(["letter.txt"]) {
                    fs::write(inside.join(name), "of the user").unwrap();
                }
                if has_mark {
                    fs::write(inside.join(DONE), "").unwrap();
                }
                let root = world.dir.0.join(NAME);
                if is_whole_folder {
                    link_folder(&root, &other.0);
                } else {
                    fs::create_dir(&root).unwrap();
                    link_folder(&root.join("old-9"), &other.0);
                }
                world.tidy();
                assert_eq!(world.contents(), ["old", "old"]);
                assert!(!world.dir.0.join("letter.txt").exists());
                let left = fs::read_dir(&inside).unwrap().count();
                assert_eq!(left, 3 + usize::from(has_mark));
                if is_whole_folder {
                    assert!(UpdateFolder::open(&world.installation, &OLD).is_err());
                }
            }
        }
    }
}
