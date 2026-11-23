//! Nostr events, BIP-340 signatures and NIP-44 v2 encryption checked
//! against published test vectors and an independent event id.

use netplay::nostr::{event, nip44, Event, Keys};

fn hex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

/// The id of a NIP-01 event, computed independently (Python's json.dumps
/// with ensure_ascii=False, separators (",", ":"), then SHA-256).
#[test]
fn event_ids_match_nip01_serialisation() {
    let e = Event {
        id: String::new(),
        pubkey: "79be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798".into(),
        created_at: 1_700_000_000,
        kind: 30078,
        tags: vec![
            vec!["d".into(), "clayfighter-sc-lobby".into()],
            vec!["t".into(), "0.1.0-abc".into()],
            vec!["expiration".into(), "1700000120".into()],
        ],
        content: "He said \"hi\"\nthen left\tback\\slash caf\u{e9} \u{6f22}\u{5b57}".into(),
        sig: String::new(),
    };
    assert_eq!(e.compute_id(), "5d7c1b4cd65db663a864ac235ac56477fe5b8676a0b2c917993125fe256ceb2f");
}

/// BIP-340's own vectors: signing with the given aux randomness gives the
/// listed signature, and verification gives the listed result.
#[test]
fn bip340_vectors() {
    let csv = include_str!("data/bip340-test-vectors.csv");
    let mut checked = 0;
    for line in csv.lines().skip(1) {
        let f: Vec<&str> = line.split(',').collect();
        let (sk, pk, aux, msg, sig, ok) = (f[1], f[2], f[3], f[4], f[5], f[6] == "TRUE");
        let msg = hex(msg);
        if !sk.is_empty() {
            let aux: [u8; 32] = hex(aux).try_into().unwrap();
            let got = event::schnorr_sign(&sk.to_lowercase(), &msg, &aux).unwrap();
            assert_eq!(got.to_uppercase(), sig, "signing row {}", f[0]);
        }
        assert_eq!(event::schnorr_verify(&pk.to_lowercase(), &msg, &sig.to_lowercase()), ok, "verify row {}", f[0]);
        checked += 1;
    }
    assert!(checked >= 15);
}

#[test]
fn signed_events_verify_and_tampering_breaks_them() {
    let k = Keys::generate();
    let e = Event::sign(&k, 30078, vec![vec!["d".into(), "x".into()]], "{\"name\":\"Bob\"}".into(), 1_700_000_000);
    assert!(e.verify());
    assert_eq!(e.pubkey, k.public_hex());
    assert_eq!(e.tag("d"), Some("x"));
    let mut t = e.clone();
    t.content.push('!');
    assert!(!t.verify(), "changed content");
    let mut t = e.clone();
    t.tags[0][1] = "y".into();
    assert!(!t.verify(), "changed tag");
    let mut t = e.clone();
    t.created_at += 1;
    assert!(!t.verify(), "changed time");
    let mut t = e.clone();
    t.pubkey = Keys::generate().public_hex();
    assert!(!t.verify(), "someone else's key");
    let back = Keys::from_secret_hex(&k.secret_hex()).unwrap();
    assert_eq!(back.public_hex(), k.public_hex());
}

fn vectors() -> serde_json::Value {
    serde_json::from_str(include_str!("data/nip44.vectors.json")).unwrap()
}

#[test]
fn nip44_valid_vectors() {
    let v = &vectors()["v2"]["valid"];
    for c in v["get_conversation_key"].as_array().unwrap() {
        let k = Keys::from_secret_hex(c["sec1"].as_str().unwrap()).unwrap();
        let got = nip44::conversation_key(&k, c["pub2"].as_str().unwrap()).unwrap();
        assert_eq!(got.to_vec(), hex(c["conversation_key"].as_str().unwrap()));
    }
    let mk = &v["get_message_keys"];
    let conv: [u8; 32] = hex(mk["conversation_key"].as_str().unwrap()).try_into().unwrap();
    for k in mk["keys"].as_array().unwrap() {
        let nonce: [u8; 32] = hex(k["nonce"].as_str().unwrap()).try_into().unwrap();
        let (ck, cn, hk) = nip44::message_keys(&conv, &nonce);
        assert_eq!(ck.to_vec(), hex(k["chacha_key"].as_str().unwrap()));
        assert_eq!(cn.to_vec(), hex(k["chacha_nonce"].as_str().unwrap()));
        assert_eq!(hk.to_vec(), hex(k["hmac_key"].as_str().unwrap()));
    }
    for c in v["calc_padded_len"].as_array().unwrap() {
        let p = c.as_array().unwrap();
        assert_eq!(nip44::padded_len(p[0].as_u64().unwrap() as usize), p[1].as_u64().unwrap() as usize);
    }
    for c in v["encrypt_decrypt"].as_array().unwrap() {
        let s1 = Keys::from_secret_hex(c["sec1"].as_str().unwrap()).unwrap();
        let s2 = Keys::from_secret_hex(c["sec2"].as_str().unwrap()).unwrap();
        let conv = nip44::conversation_key(&s1, &s2.public_hex()).unwrap();
        assert_eq!(conv.to_vec(), hex(c["conversation_key"].as_str().unwrap()));
        let nonce: [u8; 32] = hex(c["nonce"].as_str().unwrap()).try_into().unwrap();
        let plain = c["plaintext"].as_str().unwrap();
        let payload = nip44::encrypt_with(&conv, plain, &nonce).unwrap();
        assert_eq!(payload, c["payload"].as_str().unwrap());
        assert_eq!(nip44::decrypt_with(&conv, &payload).unwrap(), plain);
        // And the key-to-key form, both ways.
        assert_eq!(nip44::decrypt(&s2, &s1.public_hex(), &payload).unwrap(), plain);
        let fresh = nip44::encrypt(&s2, &s1.public_hex(), plain).unwrap();
        assert_eq!(nip44::decrypt(&s1, &s2.public_hex(), &fresh).unwrap(), plain);
    }
}

#[test]
fn nip44_invalid_vectors_are_refused() {
    let v = &vectors()["v2"]["invalid"];
    for c in v["get_conversation_key"].as_array().unwrap() {
        let r = Keys::from_secret_hex(c["sec1"].as_str().unwrap()).and_then(|k| nip44::conversation_key(&k, c["pub2"].as_str().unwrap()).map(|_| ()));
        assert!(r.is_err(), "{c}");
    }
    for c in v["decrypt"].as_array().unwrap() {
        let conv: [u8; 32] = hex(c["conversation_key"].as_str().unwrap()).try_into().unwrap();
        assert!(nip44::decrypt_with(&conv, c["payload"].as_str().unwrap()).is_err(), "{}", c["note"]);
    }
    let k = Keys::generate();
    assert!(nip44::encrypt(&k, &Keys::generate().public_hex(), "").is_err(), "empty message");
    assert!(nip44::encrypt(&k, &Keys::generate().public_hex(), &"x".repeat(65536)).is_err(), "too long");
}

/// Random and mangled JSON, and random NIP-44 payloads: refused, never a panic.
#[test]
fn hostile_events_and_payloads_never_panic() {
    let mut r: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = move || {
        r ^= r << 13;
        r ^= r >> 7;
        r ^= r << 17;
        r
    };
    let k = Keys::generate();
    let good = serde_json::to_string(&Event::sign(&k, 1, vec![vec!["p".into(), k.public_hex()]], "hello".into(), 1)).unwrap();
    let conv = [7u8; 32];
    for i in 0..60_000 {
        let mut b = good.clone().into_bytes();
        for _ in 0..(next() % 6) {
            let at = (next() as usize) % b.len();
            match next() % 3 {
                0 => b[at] = next() as u8,
                1 => {
                    b.remove(at);
                }
                _ => b.insert(at, next() as u8),
            }
        }
        if let Ok(s) = String::from_utf8(b) {
            if let Ok(e) = serde_json::from_str::<Event>(&s) {
                let _ = e.verify();
            }
            let _ = nip44::decrypt_with(&conv, &s);
        }
        if i % 4 == 0 {
            let len = (next() % 300) as usize;
            let s: String = (0..len).map(|_| (b'!' + (next() % 90) as u8) as char).collect();
            let _ = nip44::decrypt_with(&conv, &s);
            let _ = nip44::decrypt_with(&conv, &format!("A{s}"));
        }
    }
}
