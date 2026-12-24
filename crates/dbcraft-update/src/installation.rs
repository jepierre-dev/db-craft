use std::ffi::OsStr;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use thiserror::Error;

/// The app is replaced last: with it in place, the next start can put the rest in order.
const SERVER: &str = "dbcraft-mcp";
const APP: &str = "dbcraft";

/// Folders that belong to a package manager, which has its own way to update.
const MANAGED: &[&str] = &[
    "cellar",
    "homebrew",
    "linuxbrew",
    "scoop",
    "chocolatey",
    "winget",
    "windowsapps",
    "snap",
    "nix",
];

/// Why it cannot install. For the user, after «No se puede instalar desde aquí:».
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum Obstacle {
    #[error("las versiones todavía no van firmadas, y DB Craft no instala nada sin firma")]
    NoKey,
    #[error("no hay paquetes para este sistema")]
    NoPackage,
    #[error("no es una copia instalada desde un paquete, sino compilada o con otro nombre")]
    NotInstalled,
    #[error("lo instaló un gestor de paquetes, que es quien debe actualizarlo")]
    Managed,
    #[error("no hay permiso para escribir en su carpeta")]
    NoPermission,
}

/// The programs of a package, side by side in a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installation {
    folder: PathBuf,
}

impl Installation {
    /// The one that `program`, which is the app, is part of.
    pub fn of(program: &Path) -> Result<Self, Obstacle> {
        let is_app = program.file_name().is_some_and(is_app);
        let folder = program.parent().filter(|_| is_app);
        let folder = folder.ok_or(Obstacle::NotInstalled)?.to_path_buf();
        let is_managed = folder.components().any(|part| {
            let part = part.as_os_str().to_string_lossy().to_lowercase();
            MANAGED.contains(&part.as_str())
        });
        if is_managed {
            return Err(Obstacle::Managed);
        }
        let installation = Self { folder };
        // Cargo leaves this next to what it builds. A link would be replaced instead of its file.
        if installation.folder.join(".cargo-lock").exists() || installation.has_links() {
            return Err(Obstacle::NotInstalled);
        }
        Ok(installation)
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    pub fn app(&self) -> PathBuf {
        self.folder.join(file_name(APP))
    }

    /// Names of the programs there are, in the order they are replaced. The server may be
    /// missing if the user does not want it.
    pub(crate) fn programs(&self) -> Vec<String> {
        let mut names = known_programs();
        names.retain(|name| self.folder.join(name).is_file());
        names
    }

    pub(crate) fn has_server(&self) -> bool {
        self.folder.join(file_name(SERVER)).is_file()
    }

    /// Asks the disk: permissions cannot be calculated.
    pub(crate) fn is_writable(&self) -> bool {
        let probe = self.folder.join(format!(".dbcraft-{}", std::process::id()));
        let written = File::create_new(&probe);
        let is_writable = written.is_ok();
        drop(written);
        if is_writable {
            let _ = fs::remove_file(probe);
        }
        is_writable
    }

    fn has_links(&self) -> bool {
        let is_link = |name: &String| {
            let data = fs::symlink_metadata(self.folder.join(name));
            data.is_ok_and(|data| data.is_symlink())
        };
        self.programs().iter().any(is_link)
    }
}

/// Windows gives the name as it was written to start it, with any capitals.
fn is_app(name: &OsStr) -> bool {
    let app = file_name(APP);
    if cfg!(windows) {
        name.eq_ignore_ascii_case(&app)
    } else {
        name == app.as_str()
    }
}

/// The only names that an update can write.
pub(crate) fn known_programs() -> Vec<String> {
    vec![file_name(SERVER), file_name(APP)]
}

fn file_name(program: &str) -> String {
    format!("{program}{}", std::env::consts::EXE_SUFFIX)
}

/// Where this program is, without the links that lead to it. To be asked at startup: Linux gives
/// another answer once the file has been replaced.
pub(crate) fn this_program() -> io::Result<PathBuf> {
    let program = std::env::current_exe()?;
    // On Windows it would only change the form of the path into one that others do not expect.
    if cfg!(windows) {
        Ok(program)
    } else {
        program.canonicalize()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::tests::TempDir;

    fn install(folder: &Path) -> PathBuf {
        fs::create_dir_all(folder).unwrap();
        for program in [APP, SERVER] {
            fs::write(folder.join(file_name(program)), program).unwrap();
        }
        folder.join(file_name(APP))
    }

    #[test]
    fn recognizes_an_installed_copy() {
        let dir = TempDir::new();
        let app = install(&dir.0);
        let installation = Installation::of(&app).unwrap();
        assert_eq!(installation.app(), app);
        assert_eq!(installation.programs(), [file_name(SERVER), file_name(APP)]);
        assert!(installation.is_writable());
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2, "leaves nothing");

        fs::remove_file(dir.0.join(file_name(SERVER))).unwrap();
        assert_eq!(installation.programs(), [file_name(APP)]);
    }

    #[test]
    fn leaves_alone_what_others_installed() {
        let dir = TempDir::new();
        let managed = install(&dir.0.join("Homebrew").join("bin"));
        assert_eq!(Installation::of(&managed), Err(Obstacle::Managed));

        let app = install(&dir.0);
        let renamed = dir.0.join(file_name("dbcraft-ui"));
        assert_eq!(Installation::of(&renamed), Err(Obstacle::NotInstalled));
        fs::write(dir.0.join(".cargo-lock"), "").unwrap();
        assert_eq!(Installation::of(&app), Err(Obstacle::NotInstalled));
    }

    #[cfg(unix)]
    #[test]
    fn does_not_replace_links() {
        let dir = TempDir::new();
        let app = install(&dir.0.join("real"));
        let link = dir.0.join(APP);
        std::os::unix::fs::symlink(app, &link).unwrap();
        assert_eq!(Installation::of(&link), Err(Obstacle::NotInstalled));
    }
}
