use std::fs::File;
use std::io::{self, Seek, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use rustls::crypto::aws_lc_rs::default_provider;
use rustls::{ClientConfig, RootCertStore};
use semver::Version;
use tokio::sync::watch;
use tokio::time::timeout;

use crate::archive::{extract, Wanted};
use crate::error::UpdateError;
use crate::folder::UpdateFolder;
use crate::http::Http;
use crate::installation::{this_program, Installation, Obstacle};
use crate::note::sum_of;
use crate::platform::Platform;
use crate::programs;
use crate::releases::{newest, Published, Release};
use crate::signature::{release_keys, signed_sum, PublicKey, SIGNATURES_LIMIT, SUMS_LIMIT};

const LIST: &str = "https://api.github.com/repos/jepierre-dev/db-craft/releases?per_page=10";
const DOWNLOADS: &str = "https://github.com/jepierre-dev/db-craft/releases/download";
const LIST_LIMIT: u64 = 2 * 1024 * 1024;
const PACKAGE_LIMIT: u64 = 200 * 1024 * 1024;
const CHECK_WAIT: Duration = Duration::from_secs(60);

/// Turns `true` when the user cancels. Losing the other end also cancels.
pub type Cancel = watch::Receiver<bool>;

/// Where versions come from and whose signature they need.
pub struct Source {
    pub keys: Vec<PublicKey>,
    /// The only authority to trust, instead of the usual ones, and the address where every host
    /// is. Only for tests.
    pub local: Option<(RootCertStore, SocketAddr)>,
}

impl Source {
    pub fn github() -> Self {
        Self {
            keys: release_keys(),
            local: None,
        }
    }
}

/// What can be done with a new version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    Install,
    /// Only by hand, from its page.
    Page(Obstacle),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Downloading { done: u64, total: Option<u64> },
    Installing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Installed,
    /// Another window did it before.
    AlreadyInstalled,
}

pub struct Updater {
    current: Version,
    program: Option<PathBuf>,
    platform: Option<Platform>,
    source: Source,
}

impl Updater {
    pub fn new(current: Version, program: Option<PathBuf>, source: Source) -> Self {
        Self {
            current,
            program,
            platform: Platform::current(),
            source,
        }
    }

    /// For the running app. To be called at startup: see `this_program`.
    pub fn for_this_program(current: &str) -> Option<Self> {
        let current = Version::parse(current).ok()?;
        Some(Self::new(current, this_program().ok(), Source::github()))
    }

    pub fn current(&self) -> &Version {
        &self.current
    }

    /// The newest version, if it is after this one.
    pub async fn newest(&self) -> Result<Option<Release>, UpdateError> {
        let http = self.http()?;
        let list = timeout(CHECK_WAIT, http.get(LIST, LIST_LIMIT)).await;
        let list = list.map_err(|_| UpdateError::Network("tarda demasiado".to_string()))??;
        let list: Vec<Published> = serde_json::from_slice(&list)
            .map_err(|_| UpdateError::Protocol("la lista de versiones está mal"))?;
        Ok(newest(list, &self.current))
    }

    /// Whether it could be installed. It writes in the folder to find out.
    pub fn way(&self) -> Way {
        match self.installable() {
            Ok(installation) if installation.is_writable() => Way::Install,
            Ok(_) => Way::Page(Obstacle::NoPermission),
            Err(obstacle) => Way::Page(obstacle),
        }
    }

    /// Downloads, checks and replaces. It only touches the installed programs at the very end,
    /// and until then it can be cancelled. It blocks the thread while it is not downloading.
    pub async fn install(
        &self,
        version: &Version,
        mut cancel: Cancel,
        mut tell: impl FnMut(Stage),
    ) -> Result<Outcome, UpdateError> {
        let installation = self
            .installable()
            .map_err(|_| UpdateError::NotInstallable)?;
        let platform = self.platform.ok_or(UpdateError::NotInstallable)?;
        if *version <= self.current {
            return Err(UpdateError::OtherVersion);
        }
        let folder = UpdateFolder::open(&installation, &self.current)?;
        if programs::version_of(&installation.app()).is_some_and(|there| there >= *version) {
            return Ok(Outcome::AlreadyInstalled);
        }
        let package = tokio::select! {
            result = self.download(version, platform, &folder, &mut tell) => result?,
            _ = cancel.wait_for(|cancel| *cancel) => return Err(UpdateError::Cancelled),
        };
        let names = installation.programs();
        let new = folder.new_programs()?;
        let wanted = Wanted {
            root: platform.root(version),
            names: &names,
            into: &new,
        };
        extract(package, platform.is_zip(), &wanted)?;
        make_executable(&new, &names)?;
        go_on(&cancel)?;
        programs::check(&new, &names, version)?;
        go_on(&cancel)?;
        tell(Stage::Installing);
        folder.replace(&names, version)?;
        Ok(Outcome::Installed)
    }

    /// Puts in order what an earlier update left. Once the window is open: this version works.
    /// Without keys there cannot have been any.
    pub fn tidy(&self) {
        if self.source.keys.is_empty() {
            return;
        }
        let installation = self.program.as_deref().map(Installation::of);
        if let Some(Ok(installation)) = installation {
            if let Err(err) = UpdateFolder::tidy(&installation, &self.current) {
                tracing::warn!("no se pudo ordenar la carpeta de actualizaciones: {err}");
            }
        }
    }

    /// Opens the program that is now under the name of this one.
    pub fn start_installed(&self) -> io::Result<()> {
        let program = self.program.as_ref().ok_or(io::ErrorKind::NotFound)?;
        let mut command = Command::new(program);
        let nothing = command.stdin(Stdio::null()).stdout(Stdio::null());
        nothing.stderr(Stdio::null()).spawn().map(drop)
    }

    fn installable(&self) -> Result<Installation, Obstacle> {
        if self.source.keys.is_empty() {
            return Err(Obstacle::NoKey);
        }
        if self.platform.is_none() {
            return Err(Obstacle::NoPackage);
        }
        Installation::of(self.program.as_deref().ok_or(Obstacle::NotInstalled)?)
    }

    /// Leaves the package on disk, only if it is the one that was signed. It has to be read from
    /// the open file that this gives: nobody can have changed it for another.
    async fn download(
        &self,
        version: &Version,
        platform: Platform,
        folder: &UpdateFolder,
        tell: &mut impl FnMut(Stage),
    ) -> Result<File, UpdateError> {
        let http = self.http()?;
        let url = |name: &str| format!("{DOWNLOADS}/v{version}/{name}");
        let package = platform.package(version);
        let signatures = http.get(&url("SHA256SUMS.txt.sig"), SIGNATURES_LIMIT).await;
        let signatures = signatures.map_err(|err| match err {
            UpdateError::Server(404) => UpdateError::NotSigned,
            err => err,
        })?;
        let sums = http.get(&url("SHA256SUMS.txt"), SUMS_LIMIT).await?;
        let expected = signed_sum(&sums, &signatures, &self.source.keys, version, &package)?;

        let mut body = http.open(&url(&package), PACKAGE_LIMIT).await?;
        let total = body.length;
        let mut file = create_package(&folder.package())?;
        let mut done = 0;
        tell(Stage::Downloading { done, total });
        while let Some(chunk) = body.chunk().await? {
            file.write_all(chunk)?;
            done += chunk.len() as u64;
            tell(Stage::Downloading { done, total });
        }
        file.sync_all()?;
        // Of what is in the disk, which is what is going to be opened: not of what arrived.
        file.rewind()?;
        if sum_of(&file)? != expected {
            return Err(UpdateError::BadSum);
        }
        Ok(file)
    }

    /// Reads the certificates of the system each time, so that it does not keep them in memory.
    fn http(&self) -> Result<Http, UpdateError> {
        let (roots, route) = match &self.source.local {
            Some((roots, address)) => (roots.clone(), Some(*address)),
            None => (usual_authorities(), None),
        };
        let tls = ClientConfig::builder_with_provider(Arc::new(default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(|err| UpdateError::Network(err.to_string()))?
            .with_root_certificates(roots)
            .with_no_client_auth();
        Ok(Http::new(tls, route))
    }
}

/// To write it and read it back. On Windows, nobody else can write in it meanwhile.
fn create_package(path: &Path) -> io::Result<File> {
    let mut options = File::options();
    options.read(true).write(true).create_new(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        options.share_mode(FILE_SHARE_READ);
    }
    options.open(path)
}

fn go_on(cancel: &Cancel) -> Result<(), UpdateError> {
    let is_lost = cancel.has_changed().is_err();
    let goes_on = !is_lost && !*cancel.borrow();
    goes_on.then_some(()).ok_or(UpdateError::Cancelled)
}

/// Mozilla's list, plus the authorities of this computer: a company may open TLS with its own.
/// It is not what protects an update. The signature is.
fn usual_authorities() -> RootCertStore {
    let mut roots = RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
    roots
}

#[cfg(unix)]
fn make_executable(folder: &std::path::Path, names: &[String]) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::Permissions::from_mode(0o755);
    let mut paths = names.iter().map(|name| folder.join(name));
    paths.try_for_each(|path| std::fs::set_permissions(path, mode.clone()))
}

#[cfg(not(unix))]
fn make_executable(_folder: &std::path::Path, _names: &[String]) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With the real GitHub: that our reader understands it and that its hosts are still these.
    #[tokio::test]
    #[ignore = "needs network"]
    async fn github_is_understood() {
        let updater = Updater::new(Version::new(0, 1, 0), None, Source::github());
        println!("{:?}", updater.newest().await.unwrap().map(|r| r.version));
        let url = format!("{DOWNLOADS}/v0.3.1/SHA256SUMS.txt");
        let sums = updater.http().unwrap().get(&url, SUMS_LIMIT).await.unwrap();
        let sums = String::from_utf8(sums).unwrap();
        assert!(sums.contains("dbcraft-v0.3.1-linux-x86_64.tar.gz"));
    }
}
