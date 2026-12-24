//! What an update was doing, written next to the previous programs before touching any of them.
//!
//! ```text
//! 0.4.0 -> 0.5.0
//! sum-of-the-previous sum-of-the-new dbcraft-mcp
//! sum-of-the-previous sum-of-the-new dbcraft
//! ```

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;

use aws_lc_rs::digest::{Context, SHA256};
use semver::Version;

use crate::signature::{digits, hex};

const NAME: &str = "note";
const UNKNOWN: &str = "unknown";
const MAX_SIZE: u64 = 4 * 1024;

pub(crate) type Sum = [u8; 32];

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Note {
    /// The one that is kept here. `None` if it did not say which one it was.
    pub from: Option<Version>,
    pub to: Version,
    pub programs: Vec<Replaced>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Replaced {
    pub name: String,
    pub old: Sum,
    pub new: Sum,
}

impl Note {
    pub fn write(&self, folder: &Path) -> io::Result<()> {
        let from = self.from.as_ref().map(Version::to_string);
        let from = from.as_deref().unwrap_or(UNKNOWN);
        let mut text = format!("{from} -> {}\n", self.to);
        for program in &self.programs {
            let (old, new) = (digits(&program.old), digits(&program.new));
            text += &format!("{old} {new} {}\n", program.name);
        }
        let mut file = File::create_new(folder.join(NAME))?;
        file.write_all(text.as_bytes())?;
        file.sync_all()
    }

    /// `None` if it is not whole: then nothing had been replaced yet. Of the programs, only those
    /// in `known` count.
    pub fn read(folder: &Path, known: &[String]) -> Option<Self> {
        let path = folder.join(NAME);
        if !is_file(&path) {
            return None;
        }
        let mut text = String::new();
        let file = File::open(path).ok()?;
        file.take(MAX_SIZE).read_to_string(&mut text).ok()?;
        let text = text.strip_suffix('\n')?;
        let mut lines = text.lines();
        let (from, to) = lines.next()?.split_once(" -> ")?;
        let programs = lines.map(|line| {
            let mut parts = line.splitn(3, ' ');
            Some(Replaced {
                old: hex(parts.next()?)?,
                new: hex(parts.next()?)?,
                name: parts.next()?.to_string(),
            })
        });
        let from = match from {
            UNKNOWN => None,
            from => Some(Version::parse(from).ok()?),
        };
        let mut programs = programs.collect::<Option<Vec<_>>>()?;
        programs.retain(|program| known.contains(&program.name));
        Some(Self {
            from,
            to: Version::parse(to).ok()?,
            programs,
        })
    }

    pub fn delete(folder: &Path) {
        let _ = fs::remove_file(folder.join(NAME));
    }
}

/// A file of its own, not a link to another one.
pub(crate) fn is_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|data| data.is_file())
}

pub(crate) fn sum_of(mut from: impl Read) -> io::Result<Sum> {
    let mut sum = Context::new(&SHA256);
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let read = match from.read(&mut buffer) {
            Ok(read) => read,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };
        if read == 0 {
            let sum = sum.finish();
            return sum.as_ref().try_into().map_err(io::Error::other);
        }
        sum.update(&buffer[..read]);
    }
}

/// `None` if there is nothing under that name.
pub(crate) fn sum_of_file(path: &Path) -> io::Result<Option<Sum>> {
    match File::open(path) {
        Ok(file) => sum_of(file).map(Some),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::tests::TempDir;

    #[test]
    fn it_is_read_as_it_was_written_or_not_at_all() {
        let dir = TempDir::new();
        let program = |name: &str| Replaced {
            name: name.to_string(),
            old: [0xa1; 32],
            new: [0x0b; 32],
        };
        let known = ["dbcraft-mcp".to_string(), "dbcraft".to_string()];
        let mut note = Note {
            from: None,
            to: Version::new(0, 5, 0),
            programs: vec![program("dbcraft-mcp"), program("dbcraft")],
        };
        note.write(&dir.0).unwrap();
        assert_eq!(Note::read(&dir.0, &known).as_ref(), Some(&note));
        Note::delete(&dir.0);
        note.from = Some(Version::new(0, 4, 0));
        note.write(&dir.0).unwrap();
        assert_eq!(Note::read(&dir.0, &known), Some(note));
        assert!(Note::read(&dir.0, &[]).unwrap().programs.is_empty());

        let path = dir.0.join(NAME);
        let whole = fs::read(&path).unwrap();
        for end in 0..whole.len() {
            fs::write(&path, &whole[..end]).unwrap();
            // Cut at the end of a line, it would be seen as whole. It is written before touching
            // anything, so what it does not say has not been replaced.
            let is_line = end > 0 && whole[end - 1] == b'\n';
            assert_eq!(Note::read(&dir.0, &known).is_some(), is_line, "{end}");
        }
    }
}
