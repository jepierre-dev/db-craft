//! Encryption of the proposals, for the approver and nobody else, and of their answers, for
//! whoever proposed. X25519, HKDF-SHA256 and AES-256-GCM, each proposal with keys of its own.

use aws_lc_rs::aead::{Aad, Nonce, RandomizedNonceKey, AES_256_GCM, NONCE_LEN};
use aws_lc_rs::agreement::{agree, PrivateKey, UnparsedPublicKey, X25519};
use aws_lc_rs::hkdf::{Salt, HKDF_SHA256};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{ProposalAnswer, ProposalContent, Ticket};
use crate::error::StorageError;

const KEY_LEN: usize = 32;
type Key = [u8; KEY_LEN];

const PROPOSAL: &[u8] = b"db-craft/proposal/1";
const ANSWER: &[u8] = b"db-craft/proposal-answer/1";

/// Everything that goes inside.
#[derive(Serialize, Deserialize)]
pub(super) struct Body {
    pub content: ProposalContent,
    /// Which server process sends it.
    pub server: Uuid,
    /// The one outside can be changed by hand.
    pub created_ms: i64,
    pub answer_key: AnswerKey,
}

/// The one of an approver. It never leaves the memory, and is lost with it.
pub(super) struct SessionKey {
    private: PrivateKey,
    public: Key,
}

impl SessionKey {
    pub fn generate() -> Result<Self, StorageError> {
        let private = PrivateKey::generate(&X25519).map_err(|_| StorageError::SealFailed)?;
        let public = private
            .compute_public_key()
            .map_err(|_| StorageError::SealFailed)?;
        let public = Key::try_from(public.as_ref()).map_err(|_| StorageError::SealFailed)?;
        Ok(Self { private, public })
    }

    pub fn public(&self) -> &Key {
        &self.public
    }

    /// `None` if it was altered, belongs to another proposal or was for another approver.
    pub fn open(&self, ticket: Ticket, sealed: &[u8]) -> Option<Body> {
        let (sender, sealed) = sealed.split_first_chunk::<KEY_LEN>()?;
        let key = shared_key(&self.private, sender, [sender, &self.public]).ok()?;
        let plain = decrypt(&key, &associated(PROPOSAL, ticket), sealed)?;
        serde_json::from_slice(&plain).ok()
    }
}

/// Returns the public key of this message, followed by the nonce and the encrypted text.
pub(super) fn seal(approver: &Key, ticket: Ticket, body: &Body) -> Result<Vec<u8>, StorageError> {
    let sender = SessionKey::generate()?;
    let key = shared_key(&sender.private, approver, [&sender.public, approver])?;
    let plain = serde_json::to_vec(body).map_err(|_| StorageError::SealFailed)?;
    let mut sealed = sender.public.to_vec();
    sealed.extend(encrypt(&key, &associated(PROPOSAL, ticket), plain)?);
    Ok(sealed)
}

/// Travels inside the proposal, so only the approver that opened it can answer.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct AnswerKey(Key);

impl AnswerKey {
    pub fn generate() -> Result<Self, StorageError> {
        let mut key = Key::default();
        aws_lc_rs::rand::fill(&mut key).map_err(|_| StorageError::SealFailed)?;
        Ok(Self(key))
    }

    pub fn seal(&self, ticket: Ticket, answer: &ProposalAnswer) -> Result<Vec<u8>, StorageError> {
        let plain = serde_json::to_vec(answer).map_err(|_| StorageError::SealFailed)?;
        encrypt(&self.0, &associated(ANSWER, ticket), plain)
    }

    pub fn open(&self, ticket: Ticket, sealed: &[u8]) -> Option<ProposalAnswer> {
        let plain = decrypt(&self.0, &associated(ANSWER, ticket), sealed)?;
        serde_json::from_slice(&plain).ok()
    }
}

/// Both public keys, first the one of the sender, take part in the result.
fn shared_key(mine: &PrivateKey, theirs: &Key, publics: [&Key; 2]) -> Result<Key, StorageError> {
    let theirs = UnparsedPublicKey::new(&X25519, theirs);
    agree(mine, theirs, StorageError::SealFailed, |secret| {
        let info = [PROPOSAL, publics[0], publics[1]];
        let mut key = Key::default();
        Salt::new(HKDF_SHA256, &[])
            .extract(secret)
            .expand(&info, &AES_256_GCM)
            .and_then(|expanded| expanded.fill(&mut key))
            .map_err(|_| StorageError::SealFailed)?;
        Ok(key)
    })
}

fn associated(purpose: &[u8], ticket: Ticket) -> Vec<u8> {
    let (proposal, session) = (ticket.proposal.as_bytes(), ticket.session.as_bytes());
    [purpose, proposal, session].concat()
}

fn encrypt(key: &Key, associated: &[u8], mut text: Vec<u8>) -> Result<Vec<u8>, StorageError> {
    let nonce = RandomizedNonceKey::new(&AES_256_GCM, key)
        .and_then(|key| key.seal_in_place_append_tag(Aad::from(associated), &mut text))
        .map_err(|_| StorageError::SealFailed)?;
    Ok([nonce.as_ref().as_slice(), &text].concat())
}

fn decrypt(key: &Key, associated: &[u8], sealed: &[u8]) -> Option<Vec<u8>> {
    let (nonce, text) = sealed.split_first_chunk::<NONCE_LEN>()?;
    let mut text = text.to_vec();
    let key = RandomizedNonceKey::new(&AES_256_GCM, key).ok()?;
    let plain = key
        .open_in_place(Nonce::from(nonce), Aad::from(associated), &mut text)
        .ok()?;
    Some(plain.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ticket() -> Ticket {
        Ticket {
            proposal: Uuid::new_v4(),
            session: Uuid::new_v4(),
        }
    }

    fn body() -> Body {
        Body {
            content: ProposalContent {
                connection_id: Uuid::new_v4(),
                sql: "ALTER ROLE ana PASSWORD 'hunter2' -- ñ\r\n".to_string(),
                max_rows: Some(3),
                client: None,
                reason: Some("porque sí".to_string()),
            },
            server: Uuid::new_v4(),
            created_ms: 7,
            answer_key: AnswerKey::generate().unwrap(),
        }
    }

    #[test]
    fn only_its_approver_opens_a_proposal_and_only_if_it_is_whole() {
        let approver = SessionKey::generate().unwrap();
        let (ticket, body) = (ticket(), body());
        let sealed = seal(approver.public(), ticket, &body).unwrap();
        assert!(!String::from_utf8_lossy(&sealed).contains("hunter2"));
        let opened = approver.open(ticket, &sealed).unwrap();
        assert!(opened.content == body.content && opened.server == body.server);

        assert!(SessionKey::generate()
            .unwrap()
            .open(ticket, &sealed)
            .is_none());
        let id = Uuid::new_v4();
        for other in [
            Ticket {
                proposal: id,
                ..ticket
            },
            Ticket {
                session: id,
                ..ticket
            },
        ] {
            assert!(approver.open(other, &sealed).is_none());
        }
        for i in 0..sealed.len() {
            let mut altered = sealed.clone();
            altered[i] ^= 1;
            assert!(approver.open(ticket, &altered).is_none(), "byte {i}");
            assert!(approver.open(ticket, &sealed[..i]).is_none(), "cut at {i}");
        }
        // The same thing twice does not look the same.
        assert_ne!(seal(approver.public(), ticket, &body).unwrap(), sealed);
    }

    #[test]
    fn a_key_that_gives_no_secret_is_refused() {
        assert!(seal(&[0; KEY_LEN], ticket(), &body()).is_err());
        let approver = SessionKey::generate().unwrap();
        assert!(approver.open(ticket(), &[0; 200]).is_none());
    }

    #[test]
    fn an_answer_is_for_one_proposal() {
        let key = AnswerKey::generate().unwrap();
        let ours = ticket();
        let sealed = key.seal(ours, &ProposalAnswer::Rejected).unwrap();
        assert_eq!(key.open(ours, &sealed), Some(ProposalAnswer::Rejected));
        assert_eq!(key.open(ticket(), &sealed), None);
        assert_eq!(
            AnswerKey::generate().unwrap().open(ours, &sealed),
            None,
            "another key"
        );
        assert_eq!(key.open(ours, b"rejected"), None);
    }
}
