use aws_lc_rs::signature::{UnparsedPublicKey, ED25519};
use semver::Version;

use crate::error::UpdateError;

pub type PublicKey = [u8; 32];

/// Keys that can sign a release, in hexadecimal. Without any, nothing can be installed and the
/// app only offers the download page. Several, to be able to replace them.
///
/// With one, installing is enabled in the three systems, and `release.yml`, which reads them here,
/// leaves each release as a draft until it is signed. Before that, see «Before installing is
/// enabled» in `docs/design/SELF_UPDATE.md`.
pub const RELEASE_KEYS: &[&str] = &[
    // The public lines of the maintainer go here, each one between quotes and with a comma:
    // first the key that signs, and then the spare one.
];

pub(crate) const SUMS_LIMIT: u64 = 8 * 1024;
pub(crate) const SIGNATURES_LIMIT: u64 = 2 * 1024;

pub(crate) fn release_keys() -> Vec<PublicKey> {
    RELEASE_KEYS.iter().filter_map(|key| hex(key)).collect()
}

/// The SHA-256 of `package`, only if a known key signed it for this very version.
pub(crate) fn signed_sum(
    sums: &[u8],
    signatures: &[u8],
    keys: &[PublicKey],
    version: &Version,
    package: &str,
) -> Result<[u8; 32], UpdateError> {
    if !is_signed(sums, signatures, keys) {
        return Err(UpdateError::BadSignature);
    }
    let sums = std::str::from_utf8(sums).map_err(|_| UpdateError::NotListed)?;
    let mut lines = sums.lines();
    if lines.next() != Some(format!("# DB Craft {version}").as_str()) {
        return Err(UpdateError::OtherVersion);
    }
    let mut found = lines.filter_map(|line| {
        let (sum, name) = line.split_once(' ')?;
        // The second character says how it was read: text or binary.
        let name = name.strip_prefix([' ', '*'])?;
        (name == package).then(|| hex(sum))
    });
    match (found.next(), found.next()) {
        (Some(Some(sum)), None) => Ok(sum),
        _ => Err(UpdateError::NotListed),
    }
}

/// One signature per line. It is enough that one known key made one of them.
fn is_signed(message: &[u8], signatures: &[u8], keys: &[PublicKey]) -> bool {
    let Ok(signatures) = std::str::from_utf8(signatures) else {
        return false;
    };
    let mut signatures = signatures.lines().filter_map(hex::<64>);
    signatures.any(|signature| {
        let made_by = |key: &PublicKey| {
            let key = UnparsedPublicKey::new(&ED25519, key);
            key.verify(message, &signature).is_ok()
        };
        keys.iter().any(made_by)
    })
}

pub(crate) fn digits(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let digits = text.trim().as_bytes();
    if digits.len() != N * 2 {
        return None;
    }
    let mut bytes = [0; N];
    for (byte, pair) in bytes.iter_mut().zip(digits.as_chunks::<2>().0) {
        let digit = |c: u8| char::from(c).to_digit(16);
        *byte = u8::try_from(digit(pair[0])? * 16 + digit(pair[1])?).ok()?;
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};

    use super::*;

    const PACKAGE: &str = "dbcraft-v0.5.0-linux-x86_64.tar.gz";

    /// Made with `sign-release.sh` and a key of `openssl` that was thrown away.
    const SUMS_BY_SCRIPT: &[u8] = include_bytes!("../tests/fixtures/SHA256SUMS.txt");
    const SIGNATURE_BY_SCRIPT: &[u8] = include_bytes!("../tests/fixtures/SHA256SUMS.txt.sig");
    const KEY_OF_SCRIPT: &str = include_str!("../tests/fixtures/public_key.txt");

    fn pair(seed: u8) -> (Ed25519KeyPair, PublicKey) {
        let pair = Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap();
        let public = pair.public_key().as_ref().try_into().unwrap();
        (pair, public)
    }

    fn sign(pair: &Ed25519KeyPair, message: &[u8]) -> String {
        let signature = pair.sign(message);
        let digits = signature.as_ref().iter().map(|b| format!("{b:02x}"));
        digits.collect::<String>() + "\n"
    }

    fn sums(version: &str, names: &[&str]) -> String {
        let mut text = format!("# DB Craft {version}\n");
        for name in names {
            text += &format!("{}  {name}\n", "ab".repeat(32));
        }
        text
    }

    fn check(sums: &str, signatures: &str, keys: &[PublicKey]) -> Result<[u8; 32], UpdateError> {
        let version = Version::new(0, 5, 0);
        signed_sum(
            sums.as_bytes(),
            signatures.as_bytes(),
            keys,
            &version,
            PACKAGE,
        )
    }

    #[test]
    fn every_key_of_the_program_can_be_read() {
        assert_eq!(release_keys().len(), RELEASE_KEYS.len());
        for (index, key) in RELEASE_KEYS.iter().enumerate() {
            let is_plain = |c: char| c.is_ascii_digit() || ('a'..='f').contains(&c);
            assert!(key.len() == 64 && key.chars().all(is_plain), "{key}");
            assert!(!RELEASE_KEYS[..index].contains(key), "repeated: {key}");
            assert_ne!(*key, KEY_OF_SCRIPT.trim(), "the one of the tests");
        }
    }

    /// `release.yml` counts them in this file to know whether a release has to wait for its
    /// signature. The count is the one of that step, line by line.
    #[test]
    fn the_workflow_finds_the_keys_where_they_are() {
        let workflow = include_str!("../../../.github/workflows/release.yml");
        assert!(workflow.contains("sed -n '/^pub const RELEASE_KEYS/,/^\\];/p'"));
        assert!(workflow.contains(r#"grep -Ec '^ *"[0-9a-f]{64}",$'"#));
        let is_key = |line: &str| {
            let quoted = line.trim_start_matches(' ').strip_prefix('"');
            let key = quoted.and_then(|line| line.strip_suffix("\","));
            key.is_some_and(|key| hex::<32>(key).is_some())
        };
        let mut lines = include_str!("signature.rs").lines();
        assert!(lines.any(|line| line.starts_with("pub const RELEASE_KEYS")));
        let found = lines.take_while(|line| *line != "];").filter(|l| is_key(l));
        assert_eq!(found.count(), RELEASE_KEYS.len());
    }

    #[test]
    fn what_the_script_signs_is_accepted() {
        let key = hex(KEY_OF_SCRIPT).unwrap();
        let sum = signed_sum(
            SUMS_BY_SCRIPT,
            SIGNATURE_BY_SCRIPT,
            &[key],
            &Version::new(0, 5, 0),
            PACKAGE,
        );
        assert_eq!(sum.unwrap(), [0xab; 32]);
    }

    /// Before publishing: see «Publishing a release» in `docs/design/SELF_UPDATE.md`.
    #[test]
    #[ignore = "needs DBCRAFT_SIGNED_SUMS, a SHA256SUMS.txt with its .sig next to it"]
    fn signed_by_the_maintainer() {
        let path = std::env::var("DBCRAFT_SIGNED_SUMS").expect("DBCRAFT_SIGNED_SUMS");
        let sums = std::fs::read(&path).expect("the checksums");
        let signatures = std::fs::read(path + ".sig").expect("their signature");
        assert!(
            !RELEASE_KEYS.is_empty(),
            "these sources have no release key"
        );
        let text = std::str::from_utf8(&sums).unwrap();
        let version = text.lines().next().unwrap().strip_prefix("# DB Craft ");
        let version = Version::parse(version.expect("the version")).unwrap();
        for package in [
            "windows-x86_64.zip",
            "linux-x86_64.tar.gz",
            "macos-aarch64.tar.gz",
        ] {
            let package = format!("dbcraft-v{version}-{package}");
            let sum = signed_sum(&sums, &signatures, &release_keys(), &version, &package);
            sum.unwrap_or_else(|error| panic!("{package}: {error:?}"));
        }
        for (index, key) in release_keys().iter().enumerate() {
            if is_signed(&sums, &signatures, &[*key]) {
                let number = index + 1;
                println!("DB Craft {version}: accepted, signed with key {number}");
            }
        }
    }

    #[test]
    fn a_key_can_be_replaced_while_both_sign() {
        let ((old, old_public), (new, new_public)) = (pair(1), pair(2));
        let text = sums("0.5.0", &["other.zip", PACKAGE]);
        let both = sign(&old, text.as_bytes()) + &sign(&new, text.as_bytes());
        for keys in [
            [old_public].as_slice(),
            &[new_public],
            &[new_public, old_public],
        ] {
            assert_eq!(check(&text, &both, keys).unwrap(), [0xab; 32]);
        }
        let only_new = sign(&new, text.as_bytes());
        let result = check(&text, &only_new, &[old_public]);
        assert!(matches!(result, Err(UpdateError::BadSignature)));
        let result = check(&text, &both, &[]);
        assert!(matches!(result, Err(UpdateError::BadSignature)));
    }

    #[test]
    fn nothing_changed_or_damaged_is_accepted() {
        let (key, public) = pair(1);
        let text = sums("0.5.0", &[PACKAGE]);
        let good = sign(&key, text.as_bytes());
        let other_sum = text.replace("abab", "cdcd");
        let mut flipped = good.clone().into_bytes();
        flipped[10] = if flipped[10] == b'0' { b'1' } else { b'0' };
        let flipped = String::from_utf8(flipped).unwrap();
        for (text, signature) in [
            (&other_sum, good.as_str()),
            (&(text.clone() + "\n"), &good),
            (&text, &flipped),
            (&text, &good[..100]),
            (&text, ""),
            (&text, "ñ"),
        ] {
            let result = check(text, signature, &[public]);
            assert!(matches!(result, Err(UpdateError::BadSignature)));
        }
    }

    #[test]
    fn an_old_release_is_not_taken_for_a_new_one() {
        let (key, public) = pair(1);
        let first_lines = [
            sums("0.4.0", &[PACKAGE]),
            sums("0.5.0-rc.1", &[PACKAGE]),
            sums("0.5.00", &[PACKAGE]),
            sums("0.5.0", &[PACKAGE]).replace("# DB Craft 0.5.0\n", ""),
        ];
        for text in first_lines {
            let result = check(&text, &sign(&key, text.as_bytes()), &[public]);
            assert!(matches!(result, Err(UpdateError::OtherVersion)), "{text}");
        }
    }

    #[test]
    fn the_package_has_to_be_there_once() {
        let (key, public) = pair(1);
        for text in [
            sums("0.5.0", &["dbcraft-v0.5.0-windows-x86_64.zip"]),
            sums("0.5.0", &[PACKAGE, PACKAGE]),
            sums("0.5.0", &[PACKAGE]).replace("abab", "ab"),
        ] {
            let result = check(&text, &sign(&key, text.as_bytes()), &[public]);
            assert!(matches!(result, Err(UpdateError::NotListed)), "{text}");
        }
    }
}
