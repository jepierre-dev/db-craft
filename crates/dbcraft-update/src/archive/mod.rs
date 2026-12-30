//! Takes the programs out of a package, and nothing else.
//!
//! The package has already been checked against its signature. Even so, it can only write the two
//! names it is asked for, in one folder, and anything strange in the package rejects it whole.

mod tar;
mod zip;

use std::fs::File;
use std::io::{self, Read, Seek, Write};
use std::path::Path;

use crate::error::UpdateError;

/// Of each program once extracted.
const MAX_PROGRAM: u64 = 256 * 1024 * 1024;

pub(crate) struct Wanted<'a> {
    /// Folder of the package where the programs are, ending in `/`, or nothing.
    pub root: String,
    pub names: &'a [String],
    pub into: &'a Path,
    /// An error if the user has cancelled.
    pub go_on: &'a dyn Fn() -> Result<(), UpdateError>,
}

impl Wanted<'_> {
    fn name_of(&self, path: &str) -> Option<&str> {
        let name = path.strip_prefix(self.root.as_str())?;
        self.names.iter().find(|n| *n == name).map(String::as_str)
    }

    fn write(&self, name: &str, from: &mut impl Read, size: u64) -> Result<(), UpdateError> {
        if size == 0 || size > MAX_PROGRAM {
            return Err(bad("un programa tiene un tamaño imposible"));
        }
        let path = self.into.join(name);
        // Only new files: the same program twice is not a package of ours.
        let mut file = File::create_new(&path).map_err(|err| match err.kind() {
            io::ErrorKind::AlreadyExists => bad("un programa está repetido"),
            _ => err.into(),
        })?;
        self.copy(from, &mut file, size)?;
        file.sync_all()?;
        Ok(())
    }

    /// Exactly `size` bytes. A failure to read is of the package, and to write, of the disk.
    fn copy(&self, from: &mut impl Read, to: &mut File, size: u64) -> Result<(), UpdateError> {
        let mut buffer = vec![0; 64 * 1024];
        let mut left = size;
        while left > 0 {
            (self.go_on)()?;
            let wanted = left.min(buffer.len() as u64) as usize;
            let read = from
                .read(&mut buffer[..wanted])
                .map_err(|_| bad("está dañado"))?;
            if read == 0 {
                return Err(bad("está cortado"));
            }
            to.write_all(&buffer[..read])?;
            left -= read as u64;
        }
        Ok(())
    }

    fn check_all_there(&self) -> Result<(), UpdateError> {
        let there = self.names.iter().all(|name| self.into.join(name).is_file());
        there.then_some(()).ok_or(bad("falta un programa"))
    }
}

/// `package` is the open file whose sum has been checked, wherever it was left.
pub(crate) fn extract(mut package: File, is_zip: bool, wanted: &Wanted) -> Result<(), UpdateError> {
    package.rewind()?;
    if is_zip {
        zip::extract(package, wanted)?;
    } else {
        tar::extract(package, wanted)?;
    }
    wanted.check_all_there()
}

fn bad(reason: &'static str) -> UpdateError {
    UpdateError::BadPackage(reason)
}

/// Whether a name of the package stays inside its folder in every system.
fn is_safe(path: &str) -> bool {
    let path = path.strip_suffix('/').unwrap_or(path);
    !path.contains(['\\', ':', '\0'])
        && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

#[cfg(test)]
#[path = "tests.rs"]
pub(crate) mod tests;
