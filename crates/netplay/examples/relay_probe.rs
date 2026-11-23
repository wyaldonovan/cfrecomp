//! Checks that public relays take what the lobby sends: with a throwaway
//! key, publishes one presence (kind 30078, tags d and t, expiring in a
//! minute, status "gone") and one encrypted ephemeral message to itself
//! (kind 21078, tag p), subscribed with the lobby's own filters first, and
//! reports what each relay accepted and sent back.
//!
//!     cargo run -p netplay --example relay_probe [wss://relay ...]

use netplay::nostr::{nip44, Event, Keys};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tungstenite::Message;

const DEFAULT: &[&str] = &["wss://nos.lol", "wss://relay.primal.net", "wss://offchain.pub", "wss://relay.nostr.net"];

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

fn probe(url: &str) -> Result<String, String> {
    let (mut ws, _) = tungstenite::connect(url).map_err(|e| format!("connect: {e}"))?;
    if let tungstenite::stream::MaybeTlsStream::NativeTls(s) = ws.get_mut() {
        s.get_mut().set_read_timeout(Some(Duration::from_millis(500))).ok();
    }
    let keys = Keys::generate();
    let tag = format!("probe-{}", &keys.public_hex()[..8]);
    let t = now();
    let sub_presence = serde_json::json!(["REQ", "p1", {"kinds": [30078], "#d": ["clayfighter-sc-lobby"], "#t": [tag], "since": t - 180}]);
    let sub_signal = serde_json::json!(["REQ", "s1", {"kinds": [21078], "#p": [keys.public_hex()], "since": t - 60}]);
    for s in [sub_presence, sub_signal] {
        ws.send(Message::text(s.to_string())).map_err(|e| e.to_string())?;
    }
    std::thread::sleep(Duration::from_millis(500));
    let presence = Event::sign(
        &keys,
        30078,
        vec![
            vec!["d".into(), "clayfighter-sc-lobby".into()],
            vec!["t".into(), tag.clone()],
            vec!["expiration".into(), (t + 60).to_string()],
        ],
        r#"{"name":"probe","status":"gone"}"#.into(),
        t,
    );
    let secret = nip44::encrypt(&keys, &keys.public_hex(), r#"{"type":"probe"}"#)?;
    let signal = Event::sign(&keys, 21078, vec![vec!["p".into(), keys.public_hex()]], secret, t);
    for e in [&presence, &signal] {
        ws.send(Message::text(serde_json::json!(["EVENT", e]).to_string())).map_err(|e| e.to_string())?;
    }
    let (mut ok_p, mut ok_s, mut got_p, mut got_s) = (None, None, false, false);
    let end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end && !(ok_p.is_some() && ok_s.is_some() && got_p && got_s) {
        let msg = match ws.read() {
            Ok(Message::Text(t)) => t.to_string(),
            Ok(_) => continue,
            Err(tungstenite::Error::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::TimedOut => continue,
            Err(e) => return Err(format!("read: {e}")),
        };
        let v: serde_json::Value = serde_json::from_str(&msg).unwrap_or_default();
        match v[0].as_str() {
            Some("OK") if v[1] == presence.id.as_str() => ok_p = Some((v[2].as_bool().unwrap_or(false), v[3].as_str().unwrap_or("").to_string())),
            Some("OK") if v[1] == signal.id.as_str() => ok_s = Some((v[2].as_bool().unwrap_or(false), v[3].as_str().unwrap_or("").to_string())),
            Some("EVENT") if v[2]["id"] == presence.id.as_str() => got_p = true,
            Some("EVENT") if v[2]["id"] == signal.id.as_str() => got_s = true,
            Some("NOTICE") => println!("  {url} notice: {}", v[1]),
            Some("CLOSED") => println!("  {url} closed {}: {}", v[1], v[2]),
            _ => {}
        }
    }
    let _ = ws.close(None);
    Ok(format!("presence accepted {ok_p:?} echoed {got_p}; signal accepted {ok_s:?} echoed {got_s}"))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let relays: Vec<String> = if args.is_empty() { DEFAULT.iter().map(|s| s.to_string()).collect() } else { args };
    for r in &relays {
        match probe(r) {
            Ok(s) => println!("{r}: {s}"),
            Err(e) => println!("{r}: FAILED {e}"),
        }
    }
}
