//! Crates that are published without the text of their licence, or without all of it. Each text here
//! was read in the repository of its author. Nothing is made up: a crate that is not covered stops
//! the build of the package, and somebody has to look for its text.

use crate::packages::Package;

const APACHE: &str = include_str!("../../../LICENSE-APACHE");
const OBJC2_BEFORE: &str = include_str!("../texts/objc2-Steven-Sheldon-MIT.txt");
const OBJC2: &str = include_str!("../texts/objc2-Mads-Marquart-MIT.txt");
const CHROMIUM: &str = include_str!("../texts/accesskit-chromium.txt");
const BOOST: &str = include_str!("../texts/clipboard-win-BSL-1.0.txt");
const MIT: &str = include_str!("../texts/MIT-without-notice.txt");

pub struct Found {
    /// Where it comes from, for whoever reads the file.
    pub note: &'static str,
    pub texts: &'static [&'static str],
}

/// What a crate asks for and does not bring, even if it brings something.
pub fn missing_in(package: &Package) -> Option<Found> {
    if package.name == "wayland-protocols-plasma" {
        return Some(Found {
            note: "its code is made from descriptions of protocols by KDE, which have their own \
                   licences: LGPL-2.1-or-later for the one that is used here, of blurred windows",
            texts: &[],
        });
    }
    let is_accesskit = package.name == "accesskit" || package.name.starts_with("accesskit_");
    is_accesskit.then_some(Found {
        note: "part of it comes from Chromium; that text is from github.com/AccessKit/accesskit, \
               commit f3026222",
        texts: &[CHROMIUM],
    })
}

/// For a crate without any text.
pub fn instead_of_none(package: &Package) -> Result<Found, String> {
    let Package {
        name,
        version,
        licence,
        ..
    } = package;
    if admits_apache(licence) {
        // Its text is the same for everybody, and it does not ask for a notice that is not there.
        return Ok(Found {
            note: "used under Apache-2.0",
            texts: &[APACHE],
        });
    }
    // With the version: another one may bring its text, or have changed its licence.
    match (name.as_str(), version.as_str()) {
        ("block2", "0.5.1")
        | ("objc-sys", "0.3.5")
        | ("objc2", "0.5.3")
        | ("objc2-app-kit" | "objc2-foundation", "0.2.2") => Ok(Found {
            note: "text from github.com/madsmtm/objc2, commit 4fc083f1",
            texts: &[OBJC2_BEFORE],
        }),
        ("block2", "0.6.2")
        | ("objc2", "0.6.5")
        | ("objc2-encode", "4.1.0")
        | ("objc2-foundation", "0.3.2") => Ok(Found {
            note: "when it was published its repository had no text: these are from \
                   github.com/madsmtm/objc2, commits 4fc083f1, earlier, and ee9a7ada, later",
            texts: &[OBJC2_BEFORE, OBJC2],
        }),
        ("clipboard-win", "5.5.0") => Ok(Found {
            note: "text from github.com/DoumanAsh/clipboard-win, commit a71229f8",
            texts: &[BOOST],
        }),
        ("dispatch", "0.2.0") => Ok(Found {
            note: "neither the crate nor its repository has a copyright notice: this is the \
                   general text of the licence that it declares",
            texts: &[MIT],
        }),
        _ => Err(format!(
            "{name} {version} ({licence}) does not bring the text of its licence. Look for it in \
             its repository and add it to crates/dbcraft-notices/src/gaps.rs"
        )),
    }
}

/// Whether it can be used under Apache-2.0 alone.
fn admits_apache(licence: &str) -> bool {
    !licence.contains(" AND ")
        && licence
            .split(['/', '('])
            .flat_map(|part| part.split(" OR "))
            .any(|one| one.trim() == "Apache-2.0")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apache_is_only_used_where_it_is_offered() {
        for (licence, expected) in [
            ("Apache-2.0", true),
            ("MIT OR Apache-2.0", true),
            ("Zlib OR Apache-2.0 OR MIT", true),
            ("MIT/Apache-2.0", true),
            ("MIT", false),
            ("Apache-2.0 AND MIT", false),
            ("Apache-2.0 WITH LLVM-exception", false),
        ] {
            assert_eq!(admits_apache(licence), expected, "{licence}");
        }
    }

    #[test]
    fn what_is_not_known_is_not_guessed() {
        let package = Package {
            name: "objc2".to_string(),
            version: "9.9.9".to_string(),
            licence: "MIT".to_string(),
            authors: Vec::new(),
            folder: Default::default(),
        };
        assert!(instead_of_none(&package).is_err());
    }
}
