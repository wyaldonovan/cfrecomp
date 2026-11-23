//! Nostr keys and events (NIP-01) with BIP-340 Schnorr signatures.

use k256::schnorr::{Signature, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The largest event the lobby accepts, as JSON.
pub const MAX_EVENT_BYTES: usize = 65536;

pub(crate) fn to_hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub(crate) fn from_hex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 || !s.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

/// A player's key pair: secp256k1, the public half as its 32-byte x
/// coordinate (BIP-340), which is how Nostr names a player.
#[derive(Clone)]
pub struct Keys {
    secret: [u8; 32],
    signing: SigningKey,
}

impl std::fmt::Debug for Keys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Keys({})", self.public_hex())
    }
}

impl Keys {
    pub fn generate() -> Keys {
        loop {
            let mut b = [0u8; 32];
            getrandom::getrandom(&mut b).expect("the system's random numbers");
            if let Ok(k) = Keys::from_bytes(b) {
                return k;
            }
        }
    }

    fn from_bytes(secret: [u8; 32]) -> Result<Keys, String> {
        let signing = SigningKey::from_bytes(&secret).map_err(|_| "not a valid secret key".to_string())?;
        Ok(Keys { secret, signing })
    }

    pub fn from_secret_hex(s: &str) -> Result<Keys, String> {
        let b: [u8; 32] = from_hex(s).and_then(|v| v.try_into().ok()).ok_or("a secret key is 64 hex digits")?;
        Keys::from_bytes(b)
    }

    pub fn secret_hex(&self) -> String {
        to_hex(&self.secret)
    }

    pub(crate) fn secret_bytes(&self) -> &[u8; 32] {
        &self.secret
    }

    /// The public key, 64 hex digits (x only).
    pub fn public_hex(&self) -> String {
        to_hex(&self.signing.verifying_key().to_bytes())
    }
}

/// Signs `msg` (32 bytes, hashed already) with the BIP-340 scheme; hex.
pub fn schnorr_sign(secret_hex: &str, msg: &[u8], aux: &[u8; 32]) -> Result<String, String> {
    let k = Keys::from_secret_hex(secret_hex)?;
    let sig: Signature = k.signing.sign_raw(msg, aux).map_err(|e| e.to_string())?;
    Ok(to_hex(&sig.to_bytes()))
}

/// Whether `sig_hex` is a valid BIP-340 signature of `msg` by `pub_hex`.
pub fn schnorr_verify(pub_hex: &str, msg: &[u8], sig_hex: &str) -> bool {
    let (Some(pk), Some(sig)) = (from_hex(pub_hex), from_hex(sig_hex)) else { return false };
    let (Ok(vk), Ok(sig)) = (VerifyingKey::from_bytes(&pk), Signature::try_from(sig.as_slice())) else { return false };
    vk.verify_raw(msg, &sig).is_ok()
}

/// A Nostr event, as the relays carry it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub id: String,
    pub pubkey: String,
    pub created_at: u64,
    pub kind: u32,
    pub tags: Vec<Vec<String>>,
    pub content: String,
    pub sig: String,
}

impl Event {
    /// The id: SHA-256 of `[0,pubkey,created_at,kind,tags,content]` as
    /// compact JSON (NIP-01).
    pub fn compute_id(&self) -> String {
        let ser = serde_json::to_string(&(0, &self.pubkey, self.created_at, self.kind, &self.tags, &self.content)).unwrap_or_default();
        to_hex(&Sha256::digest(ser.as_bytes()))
    }

    /// A new event by `keys`, signed.
    pub fn sign(keys: &Keys, kind: u32, tags: Vec<Vec<String>>, content: String, created_at: u64) -> Event {
        let mut e = Event { id: String::new(), pubkey: keys.public_hex(), created_at, kind, tags, content, sig: String::new() };
        e.id = e.compute_id();
        let mut aux = [0u8; 32];
        getrandom::getrandom(&mut aux).expect("the system's random numbers");
        let id = from_hex(&e.id).expect("our own id is hex");
        // With the key as it is kept: no secret re-parsed per event.
        let sig: Signature = keys.signing.sign_raw(&id, &aux).expect("our own key signs");
        e.sig = to_hex(&sig.to_bytes());
        e
    }

    /// The id is right and the signature is the author's.
    pub fn verify(&self) -> bool {
        if self.id.len() != 64 || self.sig.len() != 128 || self.pubkey.len() != 64 {
            return false;
        }
        if self.id != self.compute_id() {
            return false;
        }
        match from_hex(&self.id) {
            Some(id) => schnorr_verify(&self.pubkey, &id, &self.sig),
            None => false,
        }
    }

    /// The first value of tag `name`.
    pub fn tag(&self, name: &str) -> Option<&str> {
        self.tags.iter().find(|t| t.first().map(String::as_str) == Some(name)).and_then(|t| t.get(1)).map(String::as_str)
    }
}
