use aws_lc_rs::encoding::{AsDer, Pkcs8V1Der};
use aws_lc_rs::rsa::KeySize;
use aws_lc_rs::signature::RsaKeyPair;
use dbcraft_core::HostFingerprint;
use russh::keys::key::safe_rng;
use russh::keys::ssh_key::LineEnding;
use russh::keys::{pkcs8, Algorithm, EcdsaCurve, HashAlg, PrivateKey, PublicKey};

pub fn ed25519() -> PrivateKey {
    PrivateKey::random(&mut safe_rng(), Algorithm::Ed25519).unwrap()
}

pub fn ecdsa(curve: EcdsaCurve) -> PrivateKey {
    PrivateKey::random(&mut safe_rng(), Algorithm::Ecdsa { curve }).unwrap()
}

/// Generated with `aws-lc-rs` because the pure Rust version takes many seconds without
/// optimizations.
pub fn rsa() -> PrivateKey {
    let pair = RsaKeyPair::generate(KeySize::Rsa2048).unwrap();
    let der: Pkcs8V1Der = pair.as_der().unwrap();
    pkcs8::decode_pkcs8(der.as_ref(), None).unwrap()
}

pub fn openssh(key: &PrivateKey) -> String {
    key.to_openssh(LineEnding::LF).unwrap().to_string()
}

pub fn encrypted(key: &PrivateKey, passphrase: &str) -> String {
    openssh(&key.encrypt(&mut safe_rng(), passphrase).unwrap())
}

pub fn fingerprint(key: &PublicKey) -> HostFingerprint {
    HostFingerprint {
        algorithm: key.algorithm().to_string(),
        sha256: key.fingerprint(HashAlg::Sha256).to_string(),
    }
}
