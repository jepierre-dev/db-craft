//! The file, as it goes in a package.

use std::error::Error;
use std::fmt::Write;

use sha2::{Digest, Sha256};

use crate::packages::{self, Package};
use crate::texts::Texts;
use crate::{gaps, others, standard_library, texts};

/// `check-notices.sh` compares the sum that follows, to know that the file is whole.
const END: &str = "End of the notices. SHA-256 of the lines above:";

pub fn of(system: &str) -> Result<String, Box<dyn Error>> {
    let library = standard_library::read()?;
    let packages = packages::inside(system)?;
    let mut texts = Texts::default();
    let mut out = String::new();
    writeln!(out, "Software of others inside DB Craft for {system}")?;
    // `check-notices.sh` compares it too, and the crates.
    writeln!(out, "SHA-256 of Cargo.lock: {}\n", sum_of_the_lock()?)?;
    writeln!(
        out,
        "DB Craft has its own licence: MIT or Apache-2.0. Its two programs also have inside the \
         software of this list.\nThe numbers are the ones of the texts below: all those that each \
         crate brings, which may not be one for each licence that it offers.\nThe crates that can be \
         used under Apache-2.0 and bring no text are used under that one, and only its text is here. \
         It is said below their names.\nThe sources of each one are in \
         https://crates.io/crates/NAME/VERSION\n"
    )?;

    writeln!(out, "== Crates: {} ==\n", packages.len())?;
    for package in &packages {
        let (note, mut numbers) = (&mut String::new(), Vec::new());
        for text in texts_of(package, note)? {
            numbers.push(texts.add(&text));
        }
        let Package {
            name,
            version,
            licence,
            ..
        } = package;
        writeln!(out, "{name} {version} | {licence} | {}", list(numbers))?;
        out.push_str(note);
    }

    others::write(&mut out, &mut texts, system, &packages)?;

    writeln!(out, "\n== The standard library of Rust ==\n")?;
    writeln!(out, "{}\n{}\n", library.compiler, library.about)?;
    writeln!(
        out,
        "The Rust project gives one list for all the systems, so not everything in it is in these \
         programs:\n"
    )?;
    for found in &library.crates {
        let numbers = found.texts.iter().map(|text| texts.add(text)).collect();
        writeln!(
            out,
            "{} | {} | {}",
            found.name,
            found.licence,
            list(numbers)
        )?;
    }

    writeln!(out, "\n== Texts ==")?;
    for (number, text) in texts.iter() {
        writeln!(out, "\n---------- {number} ----------\n\n{text}")?;
    }
    out.push('\n');
    let sum = hex(&Sha256::digest(&out));
    writeln!(out, "{END} {sum}")?;
    Ok(out)
}

/// In `note`, what has to be said about them.
fn texts_of(package: &Package, note: &mut String) -> Result<Vec<String>, Box<dyn Error>> {
    let mut texts = texts::of_folder(&package.folder)?;
    let instead = match texts.is_empty() {
        true => Some(gaps::instead_of_none(package)?),
        false => None,
    };
    if instead.is_some() && !package.authors.is_empty() {
        writeln!(note, "    by {}", package.authors.join(", "))?;
    }
    for found in instead.into_iter().chain(gaps::missing_in(package)) {
        writeln!(note, "    {}", found.note)?;
        texts.extend(found.texts.iter().map(|text| text.to_string()));
    }
    Ok(texts)
}

fn list(mut numbers: Vec<usize>) -> String {
    numbers.sort_unstable();
    numbers.dedup();
    let numbers: Vec<_> = numbers.iter().map(usize::to_string).collect();
    match numbers.is_empty() {
        true => "-".to_string(),
        false => numbers.join(", "),
    }
}

/// Git may have changed its line endings on Windows.
fn sum_of_the_lock() -> Result<String, Box<dyn Error>> {
    let mut lock = std::fs::read(packages::root().join("Cargo.lock"))?;
    lock.retain(|byte| *byte != b'\r');
    Ok(hex(&Sha256::digest(&lock)))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use super::*;

    /// So that a crate without a licence text is known when it arrives, and not in a release. It needs
    /// the sources of the crates of the three systems.
    #[test]
    fn every_system_has_all_its_notices() {
        // The Rust of some distributions comes without that page. Ours always have it, and there a
        // package without notices would be published.
        if !standard_library::page().unwrap().exists()
            && std::env::var_os("GITHUB_ACTIONS").is_none()
        {
            // Not `eprintln!`, which the tests hide when they pass.
            let why =
                "SKIPPED every_system_has_all_its_notices: this Rust has no COPYRIGHT-library.html";
            writeln!(std::io::stderr(), "{why}").unwrap();
            return;
        }
        for (system, _) in packages::SYSTEMS {
            let report = of(system).unwrap_or_else(|err| panic!("{system}: {err}"));
            assert!(report.contains(&sum_of_the_lock().unwrap()));
            let (above, sum) = report.rsplit_once(END).unwrap();
            assert_eq!(sum.trim(), hex(&Sha256::digest(above)));
            assert_eq!(
                report.contains("C runtime of Microsoft"),
                system == "windows-x86_64"
            );
            assert_texts_are_there(&report);
            for (name, notice) in [
                ("egui", "Apache License"),
                ("epaint_default_fonts", "UBUNTU FONT LICENCE Version 1.0"),
                ("aws-lc-sys", "The OpenSSL Project"),
                ("accesskit", "The Chromium Authors"),
                ("SQLite", "May you do good and not evil."),
            ] {
                assert!(report.contains(&format!("\n{name} ")), "{system}: {name}");
                assert!(report.contains(notice), "{system}: {notice}");
            }
            // It only runs while compiling.
            assert!(!report.contains("\nserde_derive "), "{system}");
        }
        assert!(of("windows").is_err());
    }

    /// Each crate has some, and each number leads to one.
    fn assert_texts_are_there(report: &str) {
        let (lists, texts) = report.split_once("\n== Texts ==\n").unwrap();
        let (_, crates) = lists.split_once("\n== Crates: ").unwrap();
        let (crates, _) = crates.split_once("\n== Fonts ==\n").unwrap();
        for line in crates.lines().filter(|line| line.contains(" | ")) {
            let numbers = line.rsplit(" | ").next().unwrap();
            for number in numbers.split(", ") {
                let title = format!("\n---------- {number} ----------\n");
                assert!(texts.contains(&title), "{line}");
            }
        }
    }
}
