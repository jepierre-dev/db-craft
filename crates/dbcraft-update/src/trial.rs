//! For the trial of an update with the real programs, which `tests/trial.rs` directs through a
//! folder. It decides whom to trust, so no published program may have it: see «How it is tried» in
//! `docs/design/SELF_UPDATE.md`.

use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use rustls::pki_types::CertificateDer;
use rustls::RootCertStore;

use crate::signature::hex;
use crate::updater::Source;

/// A build with every option (`--all-features`) must not get this one by accident.
const _: () = assert!(
    option_env!("DBCRAFT_BUILD_UPDATE_TRIAL").is_some(),
    "the option `update-trial` is only for .github/scripts/update-trial.sh, which sets \
     DBCRAFT_BUILD_UPDATE_TRIAL: a program built with it can be told whom to trust"
);

/// `check-package.sh` looks for this name inside the programs.
const FOLDER: &str = "DBCRAFT_TRIAL_FOLDER";

fn file(name: &str) -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os(FOLDER)?).join(name))
}

fn read(name: &str) -> Option<String> {
    fs::read_to_string(file(name)?).ok()
}

/// Whether somebody directs this program. Without it, it behaves like any other.
pub fn is_on() -> bool {
    std::env::var_os(FOLDER).is_some()
}

/// The server and the key of the trial, instead of the usual ones.
pub(crate) fn source() -> Option<Source> {
    let mut roots = RootCertStore::empty();
    let authority = fs::read(file("authority.der")?).ok()?;
    roots.add(CertificateDer::from(authority)).ok()?;
    let address = read("address")?.parse().ok()?;
    Some(Source {
        keys: vec![hex(&read("key")?)?],
        local: Some((roots, address)),
        patience: Duration::from_secs(300),
    })
}

/// Writes down what this program is doing.
pub fn tell(what: &str) {
    let Some(path) = file("log") else {
        return;
    };
    let line = format!(
        "{} {} {what}\n",
        env!("CARGO_PKG_VERSION"),
        std::process::id()
    );
    // In one go, because two programs write here.
    let log = File::options().create(true).append(true).open(path);
    let _ = log.and_then(|mut log| log.write_all(line.as_bytes()));
}

pub fn must_close() -> bool {
    file("close").is_some_and(|path| path.exists())
}

/// As a program that says its version but cannot open its window.
pub fn cannot_open() -> bool {
    read("cannot-open").is_some_and(|version| version == env!("CARGO_PKG_VERSION"))
}

/// As if this computer had no usable graphics. Only Windows has something to do it with.
pub fn has_no_graphics() -> bool {
    file("no-graphics").is_some_and(|path| path.exists())
}

/// With one program replaced and the other one not: the moment to pull the plug.
pub(crate) fn wait_if_halfway() {
    if file("stop-halfway").is_some_and(|path| path.exists()) {
        tell("halfway");
        std::thread::sleep(Duration::from_secs(600));
    }
}
