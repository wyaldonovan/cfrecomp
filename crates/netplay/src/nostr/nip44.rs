//! NIP-44 version 2: messages only the two players can read (secp256k1
//! ECDH, HKDF-SHA256, ChaCha20, HMAC-SHA256, padded lengths).

use super::event::{from_hex, Keys};
use base64::Engine;
use chacha20::cipher::{KeyIvInit, StreamCipher};
use hmac::{Hmac, Mac};
use sha2::Sha256;

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

/// The key two players share: HKDF-extract (salt "nip44-v2") of the x
/// coordinate of their ECDH point.
pub fn conversation_key(me: &Keys, their_pub_hex: &str) -> Result<[u8; 32], String> {
    let x: [u8; 32] = from_hex(their_pub_hex).and_then(|v| v.try_into().ok()).ok_or("a public key is 64 hex digits")?;
    let mut sec1 = [0u8; 33];
    sec1[0] = 2;
    sec1[1..].copy_from_slice(&x);
    let theirs = k256::PublicKey::from_sec1_bytes(&sec1).map_err(|_| "not a valid public key".to_string())?;
    let mine = k256::SecretKey::from_slice(me.secret_bytes()).map_err(|_| "not a valid secret key".to_string())?;
    let shared = k256::ecdh::diffie_hellman(mine.to_nonzero_scalar(), theirs.as_affine());
    let (prk, _) = hkdf::Hkdf::<Sha256>::extract(Some(b"nip44-v2"), shared.raw_secret_bytes().as_slice());
    Ok(prk.into())
}

/// The ChaCha20 key and nonce and the HMAC key for one message.
pub fn message_keys(conv: &[u8; 32], nonce: &[u8; 32]) -> ([u8; 32], [u8; 12], [u8; 32]) {
    let hk = hkdf::Hkdf::<Sha256>::from_prk(conv).expect("32 bytes is a valid PRK");
    let mut okm = [0u8; 76];
    hk.expand(nonce, &mut okm).expect("76 bytes is a valid length");
    let mut ck = [0u8; 32];
    let mut cn = [0u8; 12];
    let mut mk = [0u8; 32];
    ck.copy_from_slice(&okm[..32]);
    cn.copy_from_slice(&okm[32..44]);
    mk.copy_from_slice(&okm[44..76]);
    (ck, cn, mk)
}

/// The length a message of `len` bytes is padded to.
pub fn padded_len(len: usize) -> usize {
    if len <= 32 {
        return 32;
    }
    let next_power = 1usize << (usize::BITS - (len - 1).leading_zeros());
    let chunk = if next_power <= 256 { 32 } else { next_power / 8 };
    chunk * ((len - 1) / chunk + 1)
}

fn mac(key: &[u8; 32], nonce: &[u8], ciphertext: &[u8]) -> Hmac<Sha256> {
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("any key length");
    m.update(nonce);
    m.update(ciphertext);
    m
}

/// Encrypts with a given conversation key and nonce (tests use fixed ones).
pub fn encrypt_with(conv: &[u8; 32], plaintext: &str, nonce: &[u8; 32]) -> Result<String, String> {
    let p = plaintext.as_bytes();
    if p.is_empty() || p.len() > 65535 {
        return Err("a message is 1 to 65535 bytes".into());
    }
    let (ck, cn, mk) = message_keys(conv, nonce);
    let mut buf = Vec::with_capacity(2 + padded_len(p.len()));
    buf.extend_from_slice(&(p.len() as u16).to_be_bytes());
    buf.extend_from_slice(p);
    buf.resize(2 + padded_len(p.len()), 0);
    chacha20::ChaCha20::new(&ck.into(), &cn.into()).apply_keystream(&mut buf);
    let tag = mac(&mk, nonce, &buf).finalize().into_bytes();
    let mut out = Vec::with_capacity(1 + 32 + buf.len() + 32);
    out.push(2);
    out.extend_from_slice(nonce);
    out.extend_from_slice(&buf);
    out.extend_from_slice(&tag);
    Ok(B64.encode(out))
}

/// Decrypts with a given conversation key; anything malformed, tampered
/// with or of another version is refused.
pub fn decrypt_with(conv: &[u8; 32], payload: &str) -> Result<String, String> {
    if payload.is_empty() || payload.starts_with('#') {
        return Err("unknown encryption version".into());
    }
    if payload.len() < 132 || payload.len() > 87472 {
        return Err("message of the wrong size".into());
    }
    let data = B64.decode(payload).map_err(|_| "not base64".to_string())?;
    if data.len() < 99 || data.len() > 65603 {
        return Err("message of the wrong size".into());
    }
    if data[0] != 2 {
        return Err("unknown encryption version".into());
    }
    let nonce: [u8; 32] = data[1..33].try_into().expect("checked length");
    let (ciphertext, tag) = data[33..].split_at(data.len() - 33 - 32);
    let (ck, cn, mk) = message_keys(conv, &nonce);
    mac(&mk, &nonce, ciphertext).verify_slice(tag).map_err(|_| "message altered or not for this key".to_string())?;
    let mut buf = ciphertext.to_vec();
    chacha20::ChaCha20::new(&ck.into(), &cn.into()).apply_keystream(&mut buf);
    let len = u16::from_be_bytes([buf[0], buf[1]]) as usize;
    if len == 0 || buf.len() != 2 + padded_len(len) {
        return Err("bad padding".into());
    }
    String::from_utf8(buf[2..2 + len].to_vec()).map_err(|_| "not text".to_string())
}

/// Encrypts `plaintext` from `sender` to the holder of `recipient_pub_hex`.
pub fn encrypt(sender: &Keys, recipient_pub_hex: &str, plaintext: &str) -> Result<String, String> {
    let conv = conversation_key(sender, recipient_pub_hex)?;
    let mut nonce = [0u8; 32];
    getrandom::getrandom(&mut nonce).map_err(|e| e.to_string())?;
    encrypt_with(&conv, plaintext, &nonce)
}

/// Decrypts a message to `recipient` from `sender_pub_hex`.
pub fn decrypt(recipient: &Keys, sender_pub_hex: &str, payload: &str) -> Result<String, String> {
    let conv = conversation_key(recipient, sender_pub_hex)?;
    decrypt_with(&conv, payload)
}
