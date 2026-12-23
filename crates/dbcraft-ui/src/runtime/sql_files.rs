use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use dbcraft_storage::ConsoleFile;
use uuid::Uuid;

use crate::state::sql_file::{decode, encode, fingerprint};

/// The editor lays out the whole text, so a bigger file would freeze it.
const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;

pub enum FileCommand {
    Open {
        path: PathBuf,
    },
    Save {
        tab_id: Uuid,
        path: PathBuf,
        text: String,
        bom: bool,
        crlf: bool,
        /// Fingerprint the file must still have. `None` writes over whatever is there.
        expected: Option<u64>,
    },
}

pub enum FileEvent {
    Opened {
        path: PathBuf,
        result: Result<(String, ConsoleFile), String>,
    },
    Saved {
        tab_id: Uuid,
        path: PathBuf,
        result: Result<ConsoleFile, SaveError>,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum SaveError {
    /// Another program wrote the file since we last read it.
    ChangedOutside,
    Failed(String),
}

impl std::fmt::Display for SaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SaveError::ChangedOutside => f.write_str("otro programa cambió el archivo"),
            SaveError::Failed(reason) => f.write_str(reason),
        }
    }
}

/// Blocking: it must run on a thread meant for it.
pub fn run(command: FileCommand) -> FileEvent {
    match command {
        FileCommand::Open { path } => FileEvent::Opened {
            result: open(&path),
            path,
        },
        FileCommand::Save {
            tab_id,
            path,
            text,
            bom,
            crlf,
            expected,
        } => {
            let bytes = encode(&text, bom, crlf);
            let result = save(&path, &bytes, expected).map(|()| ConsoleFile {
                path: path.to_string_lossy().into_owned(),
                bom,
                crlf,
                fingerprint: fingerprint(&bytes),
            });
            FileEvent::Saved {
                tab_id,
                path,
                result,
            }
        }
    }
}

fn open(path: &Path) -> Result<(String, ConsoleFile), String> {
    let size = fs::metadata(path).map_err(|e| e.to_string())?.len();
    if size > MAX_FILE_BYTES {
        return Err(format!(
            "ocupa {} MB y el editor admite hasta {} MB",
            size / (1024 * 1024),
            MAX_FILE_BYTES / (1024 * 1024)
        ));
    }
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    let sql = decode(&bytes)
        .ok_or("no está en UTF-8. Conviértelo primero para no estropear sus caracteres")?;
    let file = ConsoleFile {
        path: path.to_string_lossy().into_owned(),
        bom: sql.bom,
        crlf: sql.crlf,
        fingerprint: fingerprint(&bytes),
    };
    Ok((sql.text, file))
}

/// Writes a temporary file next to the target and renames it, so a crash or a full disk leaves
/// either the old file or the new one, never half of it.
pub(super) fn save(path: &Path, bytes: &[u8], expected: Option<u64>) -> Result<(), SaveError> {
    let failed = |e: std::io::Error| SaveError::Failed(e.to_string());
    // Through a link, the file it points to is the one replaced.
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let previous = match fs::metadata(&target) {
        Ok(metadata) => Some(metadata.permissions()),
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => return Err(failed(e)),
    };
    if previous.as_ref().is_some_and(fs::Permissions::readonly) {
        return Err(SaveError::Failed(
            "el archivo es de solo lectura".to_string(),
        ));
    }
    if let (Some(expected), Some(_)) = (expected, &previous) {
        if fingerprint(&fs::read(&target).map_err(failed)?) != expected {
            return Err(SaveError::ChangedOutside);
        }
    }

    let name = target.file_name().unwrap_or_default().to_string_lossy();
    let temporary = target.with_file_name(format!(".{name}.{}.tmp", Uuid::new_v4().simple()));
    let written = write_synced(&temporary, bytes, previous)
        .and_then(|()| fs::rename(&temporary, &target))
        .map_err(failed);
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}

fn write_synced(
    path: &Path,
    bytes: &[u8],
    permissions: Option<fs::Permissions>,
) -> std::io::Result<()> {
    let mut file = fs::File::create_new(path)?;
    if let Some(permissions) = permissions {
        file.set_permissions(permissions)?;
    }
    file.write_all(bytes)?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("dbcraft-files-{}", Uuid::new_v4()));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn files(&self) -> usize {
            fs::read_dir(&self.0).unwrap().count()
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_file_keeps_its_bom_and_line_endings() {
        let dir = TempDir::new();
        let path = dir.0.join("año.sql");
        fs::write(&path, b"\xEF\xBB\xBFSELECT 1;\r\nSELECT 2;\r\n").unwrap();
        let (text, file) = open(&path).unwrap();
        assert_eq!(text, "SELECT 1;\nSELECT 2;\n");

        let edited = encode(&text.replace('1', "10"), file.bom, file.crlf);
        save(&path, &edited, Some(file.fingerprint)).unwrap();
        assert_eq!(
            fs::read(&path).unwrap(),
            b"\xEF\xBB\xBFSELECT 10;\r\nSELECT 2;\r\n"
        );
        assert_eq!(dir.files(), 1, "no temporary file is left behind");
    }

    #[test]
    fn a_file_changed_outside_is_not_overwritten() {
        let dir = TempDir::new();
        let path = dir.0.join("a.sql");
        fs::write(&path, "uno").unwrap();
        let (_, file) = open(&path).unwrap();
        fs::write(&path, "otro programa").unwrap();
        assert_eq!(
            save(&path, b"dos", Some(file.fingerprint)),
            Err(SaveError::ChangedOutside)
        );
        assert_eq!(fs::read(&path).unwrap(), b"otro programa");
        save(&path, b"dos", None).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"dos");
    }

    #[test]
    fn a_deleted_file_is_created_again() {
        let dir = TempDir::new();
        let path = dir.0.join("a.sql");
        save(&path, b"x", Some(1)).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"x");
    }

    #[test]
    fn a_failed_save_leaves_the_folder_as_it_was() {
        let dir = TempDir::new();
        let path = dir.0.join("no-existe").join("a.sql");
        assert!(matches!(save(&path, b"x", None), Err(SaveError::Failed(_))));
        assert_eq!(dir.files(), 0);
        fs::write(dir.0.join("latin1.sql"), b"a\xF1o").unwrap();
        assert!(open(&dir.0.join("latin1.sql"))
            .unwrap_err()
            .contains("UTF-8"));
    }
}
