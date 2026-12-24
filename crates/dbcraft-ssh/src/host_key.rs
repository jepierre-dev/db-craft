use std::path::PathBuf;
use std::sync::Arc;

use dbcraft_core::{HostFingerprint, HostKeyStore, SshError};
use russh::keys::{Algorithm, EcdsaCurve, HashAlg, PublicKey};

use crate::known_hosts;

/// Where to look for the servers the user trusts. With no sources, every server is unknown.
#[derive(Clone, Default)]
pub struct HostTrust {
    known_hosts: Vec<PathBuf>,
    store: Option<Arc<dyn HostKeyStore>>,
}

impl HostTrust {
    /// `known_hosts` files are only read. See `default_known_hosts` for the user's own.
    pub fn new(known_hosts: Vec<PathBuf>, store: Option<Arc<dyn HostKeyStore>>) -> Self {
        Self { known_hosts, store }
    }

    pub(crate) async fn load(&self, host: &str, port: u16) -> Result<KnownKeys, SshError> {
        let sources = self.clone();
        let host = host.to_string();
        tokio::task::spawn_blocking(move || {
            let mut keys = KnownKeys::default();
            for path in &sources.known_hosts {
                known_hosts::read(path, &host, port, &mut keys)?;
            }
            if let Some(store) = &sources.store {
                keys.saved.extend(store.trusted(&host, port)?);
            }
            Ok(keys)
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()))
        .map_err(SshError::TrustUnavailable)
    }
}

/// What is already known about one server.
#[derive(Debug, Default)]
pub(crate) struct KnownKeys {
    /// In `known_hosts`, which may have several keys of the same server.
    pub trusted: Vec<HostFingerprint>,
    pub revoked: Vec<HostFingerprint>,
    /// Accepted by the user in the app.
    pub saved: Vec<HostFingerprint>,
}

impl KnownKeys {
    /// Every list that knows the server has to agree: when they contradict each other, one of
    /// them is right to distrust it.
    pub fn check(&self, host: &str, port: u16, key: &PublicKey) -> Result<(), SshError> {
        let received = fingerprint(key);
        let host = host.to_string();
        let lists = [&self.trusted, &self.saved];
        let against = lists.into_iter().filter(|list| !list.contains(&received));
        let against: Vec<_> = against.flatten().cloned().collect();
        if self.revoked.contains(&received) {
            Err(SshError::HostKeyRevoked {
                host,
                port,
                received,
            })
        } else if self.trusted.is_empty() && self.saved.is_empty() {
            Err(SshError::UnknownHost {
                host,
                port,
                fingerprint: received,
            })
        } else if against.is_empty() {
            Ok(())
        } else {
            // Also when only the key type differs. The known types are requested first, so the
            // real server would have shown the known key; an impostor would choose another type
            // to look like a new server.
            Err(SshError::HostKeyChanged {
                host,
                port,
                received,
                known: against,
            })
        }
    }

    /// Key types to request, starting with the ones already known. SHA-1 signatures are out.
    pub fn preferred_algorithms(&self) -> Vec<Algorithm> {
        let ecdsa = |curve| Algorithm::Ecdsa { curve };
        let rsa = |hash| Algorithm::Rsa { hash: Some(hash) };
        let mut algorithms = vec![
            Algorithm::Ed25519,
            ecdsa(EcdsaCurve::NistP256),
            ecdsa(EcdsaCurve::NistP384),
            ecdsa(EcdsaCurve::NistP521),
            rsa(HashAlg::Sha512),
            rsa(HashAlg::Sha256),
        ];
        // Stable: the order above decides between equals.
        algorithms.sort_by_key(|algorithm| {
            let name = key_type(algorithm);
            let mut known = self.trusted.iter().chain(&self.saved);
            !known.any(|known| known.algorithm == name)
        });
        algorithms
    }
}

pub(crate) fn fingerprint(key: &PublicKey) -> HostFingerprint {
    HostFingerprint {
        algorithm: key_type(&key.algorithm()),
        sha256: key.fingerprint(HashAlg::Sha256).to_string(),
    }
}

/// An RSA key is the same one whatever hash it signs with.
fn key_type(algorithm: &Algorithm) -> String {
    match algorithm {
        Algorithm::Rsa { .. } => Algorithm::Rsa { hash: None }.to_string(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known(algorithm: &str) -> KnownKeys {
        KnownKeys {
            trusted: vec![HostFingerprint {
                algorithm: algorithm.into(),
                sha256: "SHA256:otra".into(),
            }],
            ..KnownKeys::default()
        }
    }

    #[test]
    fn the_known_key_type_is_requested_first() {
        let first = |keys: KnownKeys| keys.preferred_algorithms()[0].to_string();
        assert_eq!(first(KnownKeys::default()), "ssh-ed25519");
        assert_eq!(first(known("ecdsa-sha2-nistp384")), "ecdsa-sha2-nistp384");
        assert_eq!(first(known("ssh-rsa")), "rsa-sha2-512");
        assert!(known("ssh-rsa")
            .preferred_algorithms()
            .iter()
            .all(|a| a.to_string() != "ssh-rsa"));
    }

    #[test]
    fn another_key_type_does_not_pass_for_a_new_server() {
        let key = "ssh-ed25519 \
                   AAAAC3NzaC1lZDI1NTE5AAAAIB9dG4kjRhQTtWTVzd2t27+t0DEHBPW7iOD23TUiYLio"
            .parse()
            .unwrap();
        let result = known("ssh-rsa").check("bastion", 22, &key);
        assert!(matches!(result, Err(SshError::HostKeyChanged { .. })));

        let mut keys = KnownKeys::default();
        keys.trusted.push(fingerprint(&key));
        assert_eq!(keys.check("bastion", 22, &key), Ok(()));
        keys.revoked.push(fingerprint(&key));
        let result = keys.check("bastion", 22, &key);
        assert!(matches!(result, Err(SshError::HostKeyRevoked { .. })));
    }

    #[test]
    fn when_the_lists_contradict_each_other_the_server_is_rejected() {
        let key = "ssh-ed25519 \
                   AAAAC3NzaC1lZDI1NTE5AAAAIB9dG4kjRhQTtWTVzd2t27+t0DEHBPW7iOD23TUiYLio"
            .parse()
            .unwrap();
        let (good, other) = (vec![fingerprint(&key)], known("ssh-ed25519").trusted);
        for (trusted, saved) in [(&good, &other), (&other, &good), (&other, &other)] {
            let keys = KnownKeys {
                trusted: trusted.clone(),
                saved: saved.clone(),
                ..KnownKeys::default()
            };
            match keys.check("bastion", 22, &key) {
                Err(SshError::HostKeyChanged { known, .. }) => {
                    assert!(!known.contains(&good[0]), "{known:?}");
                }
                other => panic!("{other:?}"),
            }
        }
        let empty = Vec::new();
        for (trusted, saved) in [(&good, &good), (&good, &empty), (&empty, &good)] {
            let keys = KnownKeys {
                trusted: trusted.clone(),
                saved: saved.clone(),
                ..KnownKeys::default()
            };
            assert_eq!(keys.check("bastion", 22, &key), Ok(()));
        }
    }
}
