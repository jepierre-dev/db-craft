use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use dbcraft_core::{SpillFile, SpillStorage};
use uuid::Uuid;

const EXTENSION: &str = "rows";

/// Folder for the rows that do not fit in memory.
///
/// They are data of the user, so nobody else can open the files, and the operating system
/// itself deletes them when the program ends, even if it is killed: on Unix they are unlinked
/// right after being created, and on Windows they are opened as delete-on-close.
pub struct SpillDir {
    path: PathBuf,
}

impl SpillDir {
    /// Prepares the folder and deletes whatever a power cut may have left there.
    pub fn open(path: PathBuf) -> Self {
        remove_leftovers(&path);
        Self { path }
    }
}

impl SpillStorage for SpillDir {
    fn create(&self) -> io::Result<Box<dyn SpillFile>> {
        create_private_dir(&self.path)?;
        let path = self.path.join(format!("{}.{EXTENSION}", Uuid::new_v4()));
        Ok(Box::new(TempFile {
            file: open_vanishing(&path)?,
            end: Mutex::new(0),
        }))
    }
}

/// Files in use by another window are locked on Windows and have no name on Unix, so this can
/// only delete abandoned ones.
fn remove_leftovers(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for path in entries.flatten().map(|e| e.path()) {
        if path.extension().is_some_and(|e| e == EXTENSION) {
            let _ = std::fs::remove_file(path);
        }
    }
}

struct TempFile {
    file: File,
    end: Mutex<u64>,
}

impl SpillFile for TempFile {
    fn append(&self, data: &[u8]) -> io::Result<u64> {
        let mut end = self.end.lock().map_err(|_| io::ErrorKind::Other)?;
        let offset = *end;
        write_all_at(&self.file, data, offset)?;
        *end += data.len() as u64;
        Ok(offset)
    }

    fn read(&self, offset: u64, buffer: &mut [u8]) -> io::Result<()> {
        read_exact_at(&self.file, buffer, offset)
    }
}

#[cfg(unix)]
fn create_private_dir(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
}

/// Inside the data folder of the user, which on Windows only gives access to them.
#[cfg(not(unix))]
fn create_private_dir(path: &Path) -> io::Result<()> {
    std::fs::create_dir_all(path)
}

#[cfg(unix)]
fn open_vanishing(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    std::fs::remove_file(path)?;
    Ok(file)
}

#[cfg(windows)]
fn open_vanishing(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_ATTRIBUTE_TEMPORARY: u32 = 0x100;
    const FILE_ATTRIBUTE_NOT_CONTENT_INDEXED: u32 = 0x2000;
    const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
    OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .share_mode(0)
        .attributes(FILE_ATTRIBUTE_TEMPORARY | FILE_ATTRIBUTE_NOT_CONTENT_INDEXED)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
        .open(path)
}

#[cfg(unix)]
fn write_all_at(file: &File, data: &[u8], offset: u64) -> io::Result<()> {
    std::os::unix::fs::FileExt::write_all_at(file, data, offset)
}

#[cfg(unix)]
fn read_exact_at(file: &File, buffer: &mut [u8], offset: u64) -> io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, buffer, offset)
}

#[cfg(windows)]
fn write_all_at(file: &File, mut data: &[u8], mut offset: u64) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !data.is_empty() {
        let written = file.seek_write(data, offset)?;
        if written == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        data = &data[written..];
        offset += written as u64;
    }
    Ok(())
}

#[cfg(windows)]
fn read_exact_at(file: &File, mut buffer: &mut [u8], mut offset: u64) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buffer.is_empty() {
        let read = file.seek_read(buffer, offset)?;
        if read == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        buffer = &mut buffer[read..];
        offset += read as u64;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir() -> PathBuf {
        std::env::temp_dir().join(format!("dbcraft-spill-{}", Uuid::new_v4()))
    }

    fn files(dir: &Path) -> usize {
        std::fs::read_dir(dir).unwrap().count()
    }

    #[test]
    fn rows_come_back_and_the_file_is_gone_when_dropped() {
        let dir = temp_dir();
        let file = SpillDir::open(dir.clone()).create().unwrap();
        assert_eq!(file.append(b"uno").unwrap(), 0);
        assert_eq!(file.append(b"dos y tres").unwrap(), 3);
        let mut buffer = [0; 3];
        file.read(3, &mut buffer).unwrap();
        assert_eq!(&buffer, b"dos");
        assert!(file.read(12, &mut buffer).is_err());
        drop(file);
        assert_eq!(files(&dir), 0);
        std::fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn only_abandoned_files_are_cleaned_at_startup() {
        let dir = temp_dir();
        let in_use = SpillDir::open(dir.clone()).create().unwrap();
        in_use.append(b"dato").unwrap();
        std::fs::write(dir.join("viejo.rows"), "abandonado").unwrap();
        std::fs::write(dir.join("otro.txt"), "ajeno").unwrap();

        let _second_window = SpillDir::open(dir.clone());
        assert!(!dir.join("viejo.rows").exists());
        assert!(dir.join("otro.txt").exists());
        let mut buffer = [0; 4];
        in_use.read(0, &mut buffer).unwrap();
        assert_eq!(&buffer, b"dato");

        drop(in_use);
        std::fs::remove_file(dir.join("otro.txt")).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn nobody_else_can_open_the_file_while_it_exists() {
        let dir = temp_dir();
        let file = SpillDir::open(dir.clone()).create().unwrap();
        file.append(b"secreto").unwrap();
        let path = std::fs::read_dir(&dir).unwrap().next().unwrap().unwrap();
        assert!(File::open(path.path()).is_err());
        drop(file);
        std::fs::remove_dir(&dir).unwrap();
    }
}
