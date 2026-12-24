use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use uuid::Uuid;

use super::ClientConfigError;

/// A calculated change. Nothing has been written yet.
pub struct ConfigChange {
    path: PathBuf,
    before: Option<Vec<u8>>,
    after: Vec<u8>,
}

/// A change already written, which can be undone while nobody else changes the file.
pub struct AppliedChange {
    path: PathBuf,
    before: Option<Vec<u8>>,
    after: Vec<u8>,
    backup: Option<PathBuf>,
}

impl ConfigChange {
    pub(super) fn new(path: PathBuf, before: Option<Vec<u8>>, after: String) -> Self {
        Self {
            path,
            before,
            after: after.into_bytes(),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn creates_file(&self) -> bool {
        self.before.is_none()
    }

    /// Whole file after the change. It may hold keys of other servers: do not log it.
    pub fn new_text(&self) -> &str {
        std::str::from_utf8(&self.after).unwrap_or_default()
    }

    /// Keeps a copy of the previous file next to it and replaces it in one step.
    pub fn apply(self) -> Result<AppliedChange, ClientConfigError> {
        let Self {
            path,
            before,
            after,
        } = self;
        // Many people keep these files as links to a repository: the link must survive.
        let is_link = fs::symlink_metadata(&path).is_ok_and(|m| m.is_symlink());
        let target = if is_link {
            fs::canonicalize(&path)?
        } else {
            path
        };
        expect(&target, before.as_deref())?;
        let backup = match &before {
            Some(bytes) => Some(write_backup(&target, bytes)?),
            None => {
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent)?;
                }
                None
            }
        };
        if let Err(error) = replace(&target, before.as_deref(), &after) {
            // Nothing changed, so the copy is of no use.
            if let Some(backup) = &backup {
                let _ = fs::remove_file(backup);
            }
            return Err(error);
        }
        Ok(AppliedChange {
            path: target,
            before,
            after,
            backup,
        })
    }
}

impl AppliedChange {
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Copy of the previous file. There is none if the file did not exist.
    pub fn backup(&self) -> Option<&Path> {
        self.backup.as_deref()
    }

    /// Leaves the file byte by byte as it was, unless something else changed it afterwards.
    pub fn undo(self) -> Result<(), ClientConfigError> {
        match &self.before {
            Some(before) => replace(&self.path, Some(&self.after), before)?,
            None => {
                expect(&self.path, Some(&self.after))?;
                fs::remove_file(&self.path)?;
            }
        }
        if let Some(backup) = &self.backup {
            let _ = fs::remove_file(backup);
        }
        Ok(())
    }
}

/// Without the contents: they may hold keys of other servers.
impl fmt::Debug for ConfigChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = f.debug_struct("ConfigChange");
        debug.field("path", &self.path).finish_non_exhaustive()
    }
}

impl fmt::Debug for AppliedChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = f.debug_struct("AppliedChange");
        debug.field("path", &self.path);
        debug.field("backup", &self.backup).finish_non_exhaustive()
    }
}

pub(super) fn read(path: &Path) -> Result<Option<Vec<u8>>, ClientConfigError> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn decode(bytes: &[u8]) -> Result<&str, ClientConfigError> {
    std::str::from_utf8(bytes).map_err(|_| ClientConfigError::not_understood("no es texto UTF-8"))
}

fn expect(path: &Path, bytes: Option<&[u8]>) -> Result<(), ClientConfigError> {
    if read(path)?.as_deref() == bytes {
        Ok(())
    } else {
        Err(ClientConfigError::ChangedMeanwhile)
    }
}

/// Writes a complete file beside the original and swaps them, so that the application never
/// finds half a file. The last check leaves only an instant for someone else to write.
fn replace(path: &Path, expected: Option<&[u8]>, bytes: &[u8]) -> Result<(), ClientConfigError> {
    let temporary = beside(path, &format!("{}.tmp", Uuid::new_v4().simple()));
    let result = write_new(&temporary, path, bytes)
        .map_err(ClientConfigError::from)
        .and_then(|()| expect(path, expected))
        .and_then(|()| Ok(fs::rename(&temporary, path)?));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn write_backup(path: &Path, bytes: &[u8]) -> io::Result<PathBuf> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let mut stamp = now.unwrap_or_default().as_millis();
    loop {
        let backup = beside(path, &format!("dbcraft-{stamp}.bak"));
        match write_new(&backup, path, bytes) {
            Ok(()) => return Ok(backup),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => stamp += 1,
            Err(error) => return Err(error),
        }
    }
}

fn beside(path: &Path, suffix: &str) -> PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    path.with_file_name(format!("{name}.{suffix}"))
}

/// Creates a file that at no moment is more open than `model`, whose permissions it takes.
fn write_new(path: &Path, model: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path)?;
    let written = copy_permissions(&file, model)
        .and_then(|()| file.write_all(bytes))
        .and_then(|()| file.sync_all());
    drop(file);
    if written.is_err() {
        let _ = fs::remove_file(path);
    }
    written
}

#[cfg(unix)]
fn copy_permissions(file: &File, model: &Path) -> io::Result<()> {
    match fs::metadata(model) {
        Ok(metadata) => file.set_permissions(metadata.permissions()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// On Windows new files inherit the permissions of their folder, like the original did.
#[cfg(not(unix))]
fn copy_permissions(_: &File, _: &Path) -> io::Result<()> {
    Ok(())
}
