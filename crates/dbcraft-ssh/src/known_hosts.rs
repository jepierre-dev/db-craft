use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use aws_lc_rs::hmac;
use dbcraft_core::HostFingerprint;
use ssh_key::known_hosts::{Entry, HostPatterns, KnownHosts, Marker};

use crate::host_key::{fingerprint, KnownKeys};

/// Where OpenSSH keeps the servers this user trusts.
pub fn default_known_hosts() -> Option<PathBuf> {
    std::env::home_dir().map(|home| home.join(".ssh").join("known_hosts"))
}

/// Adds to `keys` what the file says about a server. The file is only read, never written, and
/// it is fine for it not to exist.
pub(crate) fn read(path: &Path, host: &str, port: u16, keys: &mut KnownKeys) -> Result<(), String> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        // Going on would treat a server whose key changed as merely unknown.
        Err(e) => return Err(format!("no se pudo leer {} ({e})", path.display())),
    };
    collect(&String::from_utf8_lossy(&bytes), host, port, keys);
    Ok(())
}

fn collect(text: &str, host: &str, port: u16, keys: &mut KnownKeys) {
    let name = lookup_name(host, port);
    // Lines that cannot be read (e.g. obsolete key types) say nothing about this server.
    for entry in KnownHosts::new(text).flatten() {
        if !matches(entry.host_patterns(), &name) {
            continue;
        }
        let found: HostFingerprint = fingerprint(entry.public_key());
        match Entry::marker(&entry) {
            None => keys.trusted.push(found),
            Some(Marker::Revoked) => keys.revoked.push(found),
            // The key of an authority, not of the server. Certificates are never requested.
            Some(Marker::CertAuthority) => {}
        }
    }
}

/// Name under which OpenSSH records a server.
fn lookup_name(host: &str, port: u16) -> String {
    let host = host.to_ascii_lowercase();
    if port == dbcraft_core::DEFAULT_SSH_PORT {
        host
    } else {
        format!("[{host}]:{port}")
    }
}

fn matches(patterns: &HostPatterns, name: &str) -> bool {
    match patterns {
        HostPatterns::HashedName { salt, hash } => {
            // SHA-1 is what the file format uses, to hide names and not to authenticate.
            let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, salt);
            hmac::verify(&key, name.as_bytes(), hash).is_ok()
        }
        HostPatterns::Patterns(patterns) => {
            let mut matched = false;
            for pattern in patterns {
                let pattern = pattern.to_ascii_lowercase();
                match pattern.strip_prefix('!') {
                    Some(excluded) if glob(excluded.as_bytes(), name.as_bytes()) => return false,
                    Some(_) => {}
                    None => matched |= glob(pattern.as_bytes(), name.as_bytes()),
                }
            }
            matched
        }
    }
}

/// `*` stands for any run of characters and `?` for exactly one. Linear in practice: on a
/// mismatch only the last `*` is retried.
fn glob(pattern: &[u8], text: &[u8]) -> bool {
    let (mut p, mut t) = (0, 0);
    let mut last_star = None;
    while t < text.len() {
        match pattern.get(p) {
            Some(b'*') => {
                last_star = Some((p, t));
                p += 1;
            }
            Some(c) if *c == b'?' || *c == text[t] => {
                p += 1;
                t += 1;
            }
            _ => match last_star {
                Some((star, from)) => {
                    last_star = Some((star, from + 1));
                    p = star + 1;
                    t = from + 1;
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|c| *c == b'*')
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "ssh-ed25519 \
                       AAAAC3NzaC1lZDI1NTE5AAAAIB9dG4kjRhQTtWTVzd2t27+t0DEHBPW7iOD23TUiYLio";

    fn lookup(text: &str, host: &str, port: u16) -> (usize, usize) {
        let mut keys = KnownKeys::default();
        collect(text, host, port, &mut keys);
        (keys.trusted.len(), keys.revoked.len())
    }

    #[test]
    fn plain_entries_match_name_port_and_patterns() {
        let file = format!("Bastion,10.0.0.1 {KEY} comentario\n");
        assert_eq!(lookup(&file, "bastion", 22), (1, 0));
        assert_eq!(lookup(&file, "10.0.0.1", 22), (1, 0));
        assert_eq!(lookup(&file, "bastion", 2222), (0, 0));
        assert_eq!(lookup(&file, "bastion.otro", 22), (0, 0));

        let file = format!("[bastion]:2222 {KEY}\n");
        assert_eq!(lookup(&file, "bastion", 2222), (1, 0));
        assert_eq!(lookup(&file, "bastion", 22), (0, 0));

        let file = format!("*.corp.test,!malo.corp.test {KEY}\n");
        assert_eq!(lookup(&file, "db.corp.test", 22), (1, 0));
        assert_eq!(lookup(&file, "malo.corp.test", 22), (0, 0));
        assert_eq!(lookup(&file, "corp.test", 22), (0, 0));
    }

    #[test]
    fn hashed_entries_match() {
        // Written by `ssh-keygen -H` for `bastion.test` and `[bastion.test]:2222`.
        let file = include_str!("../tests/fixtures/known_hosts_hashed");
        assert_eq!(lookup(file, "bastion.test", 22), (1, 0));
        assert_eq!(lookup(file, "bastion.test", 2222), (1, 0));
        assert_eq!(lookup(file, "bastion.test", 2223), (0, 0));
        assert_eq!(lookup(file, "otro.test", 22), (0, 0));
    }

    #[test]
    fn markers_and_unreadable_lines_never_grant_trust() {
        let file = format!(
            "# nota\nbastion esto no es una clave\n@revoked bastion {KEY}\n\
             @cert-authority bastion {KEY}\n"
        );
        assert_eq!(lookup(&file, "bastion", 22), (0, 1));
    }

    #[test]
    fn globs() {
        for (pattern, text, expected) in [
            ("*", "", true),
            ("a*c", "abbc", true),
            ("a*c", "abbd", false),
            ("*ab", "aab", true),
            ("a?c", "abc", true),
            ("a?c", "ac", false),
            ("a", "ab", false),
        ] {
            let result = glob(pattern.as_bytes(), text.as_bytes());
            assert_eq!(result, expected, "{pattern} {text}");
        }
    }
}
