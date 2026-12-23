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
                keys.trusted.extend(store.trusted(&host, port)?);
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
    pub trusted: Vec<HostFingerprint>,
    pub revoked: Vec<HostFingerprint>,
}

impl KnownKeys {
    pub fn check(&self, host: &str, port: u16, key: &PublicKey) -> Result<(), SshError> {
        let received = fingerprint(key);
        let host = host.to_string();
        if self.revoked.contains(&received) {
            Err(SshError::HostKeyRevoked {
                host,
                port,
                received,
            })
        } else if self.trusted.contains(&received) {
            Ok(())
        } else if self.trusted.is_empty() {
            Err(SshError::UnknownHost {
                host,
                port,
                fingerprint: received,
            })
        } else {
            // Also when only the key type differs. The known types are requested first, so the
            // real server would have shown the known key; an impostor would choose another type
            // to look like a new server.
            Err(SshError::HostKeyChanged {
                host,
                port,
                received,
                known: self.trusted.clone(),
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
            !self.trusted.iter().any(|known| known.algorithm == name)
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
            revoked: Vec::new(),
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
}
