//! Which crates are inside the programs, according to cargo.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

/// The packages of `release.yml` and what they are built for.
pub const SYSTEMS: [(&str, &str); 3] = [
    ("windows-x86_64", "x86_64-pc-windows-msvc"),
    ("linux-x86_64", "x86_64-unknown-linux-gnu"),
    ("macos-aarch64", "aarch64-apple-darwin"),
];

pub struct Package {
    pub name: String,
    pub version: String,
    pub licence: String,
    /// Without their addresses.
    pub authors: Vec<String>,
    pub folder: PathBuf,
}

pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Everything that the two programs link for that system. What only runs while compiling, like
/// build scripts and procedural macros, is not in them.
pub fn inside(system: &str) -> Result<Vec<Package>, Box<dyn Error>> {
    let Some((_, target)) = SYSTEMS.iter().find(|(name, _)| *name == system) else {
        let known = SYSTEMS.map(|(name, _)| name).join(", ");
        return Err(format!("say which system: {known}").into());
    };
    let tree = cargo(&[
        "tree",
        "--locked",
        "--package=dbcraft-ui",
        "--package=dbcraft-mcp",
        "--edges=normal,no-proc-macro",
        "--prefix=none",
        "--format={p}",
        "--target",
        target,
    ])?;
    let linked: BTreeSet<_> = tree.lines().filter_map(name_and_version).collect();
    let mut known = described()?;
    let mut packages = Vec::new();
    for key in linked {
        // `None` for the ones of this repository.
        if let Some(package) = known
            .remove(&key)
            .ok_or(format!("unknown crate: {key:?}"))?
        {
            packages.push(package);
        }
    }
    Ok(packages)
}

/// `name v1.2.3 (more things)`.
fn name_and_version(line: &str) -> Option<(String, String)> {
    let mut words = line.split_whitespace();
    let name = words.next()?.to_string();
    Some((name, words.next()?.strip_prefix('v')?.to_string()))
}

type Described = BTreeMap<(String, String), Option<Package>>;

fn described() -> Result<Described, Box<dyn Error>> {
    let metadata = cargo(&["metadata", "--locked", "--format-version=1"])?;
    let metadata: Value = serde_json::from_str(&metadata)?;
    let all = metadata["packages"].as_array().ok_or("no packages")?;
    let mut described = Described::new();
    for found in all {
        let text = |field: &str| found[field].as_str().unwrap_or_default().to_string();
        let (name, version) = (text("name"), text("version"));
        let authors = found["authors"].as_array().into_iter().flatten();
        let authors = authors.filter_map(Value::as_str).map(|author| {
            let name = author.split('<').next().unwrap_or_default();
            name.trim().to_string()
        });
        let package = Package {
            name: name.clone(),
            version: version.clone(),
            licence: text("license"),
            authors: authors.filter(|name| !name.is_empty()).collect(),
            folder: PathBuf::from(text("manifest_path"))
                .parent()
                .ok_or("a crate without a folder")?
                .to_path_buf(),
        };
        let is_ours = found["source"].is_null();
        described.insert((name, version), (!is_ours).then_some(package));
    }
    Ok(described)
}

fn cargo(arguments: &[&str]) -> Result<String, Box<dyn Error>> {
    let cargo = std::env::var_os("CARGO").unwrap_or("cargo".into());
    let done = Command::new(cargo)
        .args(arguments)
        .current_dir(root())
        .output()?;
    if !done.status.success() {
        let why = String::from_utf8_lossy(&done.stderr);
        return Err(format!("cargo {} failed: {why}", arguments[0]).into());
    }
    Ok(String::from_utf8(done.stdout)?)
}
