//! A Nostr relay on loopback for tests: plain `ws://127.0.0.1:<port>`, one
//! thread per connection. It speaks enough of NIP-01 for the lobby
//! (`EVENT` → `OK`, `REQ` → stored matches, `EOSE`, then live matches,
//! `CLOSE`), keeps parameterized replaceable events (kinds 30000–39999,
//! newest per author, kind and `d`), forwards ephemeral ones (20000–29999)
//! without keeping them, and honours NIP-40 expiration by the real clock.
//!
//! It does not check signatures, so tests can push forged events through it
//! to whoever is listening.

use super::Event;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::ErrorKind;
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tungstenite::{Message, WebSocket};

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn expired(e: &Event, now: u64) -> bool {
    e.tag("expiration").and_then(|x| x.parse::<u64>().ok()).is_some_and(|x| x <= now)
}

fn is_ephemeral(kind: u32) -> bool {
    (20000..30000).contains(&kind)
}

fn is_param_replaceable(kind: u32) -> bool {
    (30000..40000).contains(&kind)
}

/// Whether `e` matches one NIP-01 filter (`ids`, `kinds`, `authors`,
/// `#<letter>`, `since`, `until`; `limit` is applied by the caller).
fn matches(f: &Value, e: &Event) -> bool {
    let Some(f) = f.as_object() else { return false };
    for (k, v) in f {
        let ok = match k.as_str() {
            "ids" => v.as_array().is_some_and(|a| a.iter().any(|x| x.as_str() == Some(e.id.as_str()))),
            "authors" => v.as_array().is_some_and(|a| a.iter().any(|x| x.as_str() == Some(e.pubkey.as_str()))),
            "kinds" => v.as_array().is_some_and(|a| a.iter().any(|x| x.as_u64() == Some(e.kind as u64))),
            "since" => v.as_u64().is_some_and(|s| e.created_at >= s),
            "until" => v.as_u64().is_some_and(|u| e.created_at <= u),
            "limit" => true,
            t if t.len() == 2 && t.starts_with('#') => {
                let name = &t[1..];
                v.as_array().is_some_and(|a| {
                    e.tags.iter().any(|tag| {
                        tag.first().map(String::as_str) == Some(name)
                            && tag.get(1).is_some_and(|val| a.iter().any(|x| x.as_str() == Some(val.as_str())))
                    })
                })
            }
            _ => true,
        };
        if !ok {
            return false;
        }
    }
    true
}

#[derive(Default)]
struct Shared {
    stored: Vec<Event>,
    received: Vec<Event>,
    /// Events each live connection has still to match against its
    /// subscriptions.
    outboxes: HashMap<u64, Vec<Event>>,
    next_conn: u64,
}

/// A relay on loopback; stops when dropped.
pub struct FakeRelay {
    port: u16,
    shared: Arc<Mutex<Shared>>,
    stop: Arc<AtomicBool>,
    generation: Arc<AtomicU64>,
    accept: Option<JoinHandle<()>>,
    conns: Arc<Mutex<Vec<JoinHandle<()>>>>,
}

impl FakeRelay {
    /// Listens on a free loopback port.
    pub fn start() -> FakeRelay {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
        listener.set_nonblocking(true).expect("a non-blocking listener");
        let port = listener.local_addr().expect("the port").port();
        let shared = Arc::new(Mutex::new(Shared::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let generation = Arc::new(AtomicU64::new(0));
        let conns: Arc<Mutex<Vec<JoinHandle<()>>>> = Arc::new(Mutex::new(Vec::new()));
        let accept = {
            let (shared, stop, generation, conns) = (shared.clone(), stop.clone(), generation.clone(), conns.clone());
            std::thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((s, _)) => {
                            let (shared, stop, generation) = (shared.clone(), stop.clone(), generation.clone());
                            let h = std::thread::spawn(move || serve(s, shared, stop, generation));
                            let mut c = conns.lock().unwrap();
                            c.retain(|h| !h.is_finished());
                            c.push(h);
                        }
                        Err(e) if e.kind() == ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(5)),
                        Err(_) => std::thread::sleep(Duration::from_millis(5)),
                    }
                }
            })
        };
        FakeRelay { port, shared, stop, generation, accept: Some(accept), conns }
    }

    /// `ws://127.0.0.1:<port>`.
    pub fn url(&self) -> String {
        format!("ws://127.0.0.1:{}", self.port)
    }

    /// Stops listening and closes every connection.
    pub fn stop(self) {}

    /// Closes every open connection without a goodbye, as a relay falling
    /// over and coming back would; new connections are still accepted.
    pub fn drop_connections(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
    }

    /// The events it keeps now (replaceable and regular kinds, not
    /// ephemeral ones, expired ones included until replaced).
    pub fn events(&self) -> Vec<Event> {
        self.shared.lock().unwrap().stored.clone()
    }

    /// Every event it was sent, ephemeral ones included, in order.
    pub fn received(&self) -> Vec<Event> {
        self.shared.lock().unwrap().received.clone()
    }
}

impl Drop for FakeRelay {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.accept.take() {
            let _ = h.join();
        }
        let hs: Vec<JoinHandle<()>> = std::mem::take(&mut *self.conns.lock().unwrap());
        for h in hs {
            let _ = h.join();
        }
    }
}

fn is_timeout(e: &tungstenite::Error) -> bool {
    matches!(e, tungstenite::Error::Io(io) if io.kind() == ErrorKind::WouldBlock || io.kind() == ErrorKind::TimedOut)
}

/// A send went out or waits in the WebSocket's buffer (flushed later).
fn sent(r: Result<(), tungstenite::Error>) -> bool {
    match r {
        Ok(()) => true,
        Err(e) => is_timeout(&e),
    }
}

fn serve(s: TcpStream, shared: Arc<Mutex<Shared>>, stop: Arc<AtomicBool>, generation: Arc<AtomicU64>) {
    let gen0 = generation.load(Ordering::SeqCst);
    if s.set_nonblocking(false).is_err() || s.set_read_timeout(Some(Duration::from_secs(2))).is_err() {
        return;
    }
    let Ok(mut ws) = tungstenite::accept(s) else { return };
    if ws.get_mut().set_nonblocking(true).is_err() {
        return;
    }
    let id = {
        let mut sh = shared.lock().unwrap();
        sh.next_conn += 1;
        let id = sh.next_conn;
        sh.outboxes.insert(id, Vec::new());
        id
    };
    let mut subs: Vec<(String, Vec<Value>)> = Vec::new();
    while !stop.load(Ordering::SeqCst) && generation.load(Ordering::SeqCst) == gen0 {
        let alive = match ws.read() {
            Ok(Message::Text(t)) => handle(&mut ws, t.as_str(), &shared, &mut subs),
            Ok(Message::Close(_)) => false,
            Ok(_) => true,
            Err(e) if is_timeout(&e) => {
                std::thread::sleep(Duration::from_millis(2));
                true
            }
            Err(_) => false,
        };
        if !alive || !sent(ws.flush()) {
            break;
        }
        // Like a real relay, a CLOSE (or REQ) not read yet does not apply to
        // these: a client that needs it applied first waits for an answer
        // sent after it (a REQ's EOSE).
        let live = shared.lock().unwrap().outboxes.get_mut(&id).map(std::mem::take).unwrap_or_default();
        let mut ok = true;
        for e in &live {
            for (sid, filters) in &subs {
                if filters.iter().any(|f| matches(f, e)) && !sent(ws.send(Message::text(json!(["EVENT", sid, e]).to_string()))) {
                    ok = false;
                }
            }
        }
        if !ok {
            break;
        }
    }
    shared.lock().unwrap().outboxes.remove(&id);
    // Dropped without a close frame: the client sees the connection fail.
}

/// Answers one client message; false when the connection should close.
fn handle(ws: &mut WebSocket<TcpStream>, text: &str, shared: &Mutex<Shared>, subs: &mut Vec<(String, Vec<Value>)>) -> bool {
    let Ok(Value::Array(msg)) = serde_json::from_str::<Value>(text) else {
        return sent(ws.send(Message::text(json!(["NOTICE", "not a JSON array"]).to_string())));
    };
    let reply = match msg.first().and_then(Value::as_str) {
        Some("EVENT") => {
            let Some(e) = msg.get(1).and_then(|v| serde_json::from_value::<Event>(v.clone()).ok()) else {
                return sent(ws.send(Message::text(json!(["NOTICE", "invalid: not an event"]).to_string())));
            };
            let mut sh = shared.lock().unwrap();
            sh.received.push(e.clone());
            if expired(&e, now()) {
                vec![json!(["OK", e.id, false, "invalid: event has expired"])]
            } else {
                if is_param_replaceable(e.kind) {
                    let d = e.tag("d").unwrap_or("").to_string();
                    let same = |o: &Event| o.pubkey == e.pubkey && o.kind == e.kind && o.tag("d").unwrap_or("") == d;
                    let newer = sh.stored.iter().any(|o| same(o) && (o.created_at > e.created_at || (o.created_at == e.created_at && o.id < e.id)));
                    if !newer {
                        sh.stored.retain(|o| !same(o));
                        sh.stored.push(e.clone());
                    }
                } else if !is_ephemeral(e.kind) {
                    sh.stored.push(e.clone());
                }
                for o in sh.outboxes.values_mut() {
                    o.push(e.clone());
                }
                vec![json!(["OK", e.id, true, ""])]
            }
        }
        Some("REQ") => {
            let Some(sid) = msg.get(1).and_then(Value::as_str).map(str::to_string) else {
                return sent(ws.send(Message::text(json!(["NOTICE", "invalid: REQ without id"]).to_string())));
            };
            let filters: Vec<Value> = msg[2..].to_vec();
            let t = now();
            let sh = shared.lock().unwrap();
            let mut found: Vec<&Event> = Vec::new();
            for f in &filters {
                let mut m: Vec<&Event> = sh.stored.iter().filter(|e| !expired(e, t) && matches(f, e)).collect();
                m.sort_by(|a, b| b.created_at.cmp(&a.created_at));
                if let Some(l) = f.get("limit").and_then(Value::as_u64) {
                    m.truncate(l as usize);
                }
                for e in m {
                    if !found.iter().any(|x| x.id == e.id) {
                        found.push(e);
                    }
                }
            }
            let mut out: Vec<Value> = found.iter().map(|e| json!(["EVENT", sid, e])).collect();
            drop(sh);
            out.push(json!(["EOSE", sid]));
            subs.retain(|(s, _)| *s != sid);
            subs.push((sid, filters));
            out
        }
        Some("CLOSE") => {
            if let Some(sid) = msg.get(1).and_then(Value::as_str) {
                subs.retain(|(s, _)| s != sid);
            }
            Vec::new()
        }
        _ => vec![json!(["NOTICE", "unknown message"])],
    };
    reply.into_iter().all(|r| sent(ws.send(Message::text(r.to_string()))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nostr::Keys;
    use std::time::Instant;
    use tungstenite::stream::MaybeTlsStream;

    type Client = WebSocket<MaybeTlsStream<TcpStream>>;

    fn client(r: &FakeRelay) -> Client {
        let (mut ws, _) = tungstenite::connect(r.url()).expect("the fake relay answers");
        if let MaybeTlsStream::Plain(s) = ws.get_mut() {
            s.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
        }
        ws
    }

    fn send(ws: &mut Client, v: Value) {
        ws.send(Message::text(v.to_string())).unwrap();
    }

    /// Messages read until `stop` says so or 5 s pass.
    fn read_until(ws: &mut Client, mut stop: impl FnMut(&Value) -> bool) -> Vec<Value> {
        let end = Instant::now() + Duration::from_secs(5);
        let mut out = Vec::new();
        while Instant::now() < end {
            match ws.read() {
                Ok(Message::Text(t)) => {
                    let v: Value = serde_json::from_str(t.as_str()).unwrap();
                    let done = stop(&v);
                    out.push(v);
                    if done {
                        return out;
                    }
                }
                Ok(_) => {}
                Err(e) if is_timeout(&e) => {}
                Err(e) => panic!("read: {e}"),
            }
        }
        panic!("timed out; got {out:?}");
    }

    /// The events a REQ returns before its EOSE.
    fn req(ws: &mut Client, sid: &str, filter: Value) -> Vec<Event> {
        send(ws, json!(["REQ", sid, filter]));
        read_until(ws, |v| v[0] == "EOSE" && v[1] == sid)
            .into_iter()
            .filter(|v| v[0] == "EVENT" && v[1] == sid)
            .map(|v| serde_json::from_value(v[2].clone()).unwrap())
            .collect()
    }

    fn publish(ws: &mut Client, e: &Event) {
        send(ws, json!(["EVENT", e]));
        let got = read_until(ws, |v| v[0] == "OK" && v[1] == e.id.as_str());
        assert!(got.last().unwrap()[2].is_boolean());
    }

    fn tags(t: &[(&str, &str)]) -> Vec<Vec<String>> {
        t.iter().map(|(a, b)| vec![a.to_string(), b.to_string()]).collect()
    }

    #[test]
    fn stores_replaceable_and_forwards_ephemeral() {
        let r = FakeRelay::start();
        let k = Keys::generate();
        let mut listener = client(&r);
        assert!(req(&mut listener, "live", json!({"kinds": [21078]})).is_empty());
        let mut a = client(&r);
        let old = Event::sign(&k, 30078, tags(&[("d", "lobby")]), "old".into(), 100);
        let new = Event::sign(&k, 30078, tags(&[("d", "lobby")]), "new".into(), 200);
        let other_d = Event::sign(&k, 30078, tags(&[("d", "elsewhere")]), "x".into(), 150);
        let eph = Event::sign(&k, 21078, tags(&[("p", "ab")]), "hi".into(), 300);
        publish(&mut a, &old);
        publish(&mut a, &new);
        publish(&mut a, &old); // an older copy does not replace the newer one
        publish(&mut a, &other_d);
        publish(&mut a, &eph);

        let stored = r.events();
        assert_eq!(stored.len(), 2, "{stored:?}");
        assert!(stored.contains(&new) && stored.contains(&other_d));
        assert!(!stored.iter().any(|e| e.kind == 21078), "ephemeral events are not kept");
        assert!(r.received().contains(&eph));

        let live = read_until(&mut listener, |v| v[0] == "EVENT");
        assert_eq!(live.last().unwrap()[2]["id"], eph.id.as_str());

        let got = req(&mut a, "p", json!({"kinds": [30078], "#d": ["lobby"]}));
        assert_eq!(got, vec![new]);
        assert!(req(&mut a, "e", json!({"kinds": [21078]})).is_empty(), "ephemeral events are not served later");
    }

    #[test]
    fn filters_by_tags() {
        let r = FakeRelay::start();
        let (k1, k2) = (Keys::generate(), Keys::generate());
        let mut c = client(&r);
        let e1 = Event::sign(&k1, 30078, tags(&[("d", "lobby"), ("t", "build-a")]), "1".into(), 1000);
        let e2 = Event::sign(&k2, 30078, tags(&[("d", "lobby"), ("t", "build-b")]), "2".into(), 2000);
        let e3 = Event::sign(&k2, 1, tags(&[("p", "cafe")]), "3".into(), 3000);
        for e in [&e1, &e2, &e3] {
            publish(&mut c, e);
        }
        assert_eq!(req(&mut c, "t", json!({"kinds": [30078], "#d": ["lobby"], "#t": ["build-a"]})), vec![e1.clone()]);
        assert_eq!(req(&mut c, "p", json!({"#p": ["cafe"]})), vec![e3.clone()]);
        assert!(req(&mut c, "p2", json!({"#p": ["beef"]})).is_empty());
        assert_eq!(req(&mut c, "a", json!({"authors": [k1.public_hex()]})), vec![e1.clone()]);
        assert_eq!(req(&mut c, "s", json!({"since": 1500, "kinds": [30078]})), vec![e2.clone()]);
        assert_eq!(req(&mut c, "l", json!({"limit": 2})), vec![e3.clone(), e2.clone()], "newest first, cut to the limit");
        assert_eq!(req(&mut c, "k", json!({"kinds": [1, 30078], "#t": ["build-b"]})), vec![e2.clone()]);

        // Live events are matched against the subscription's filters too.
        let mut l = client(&r);
        assert!(req(&mut l, "live", json!({"kinds": [21078], "#p": ["me"]})).is_empty());
        let not_me = Event::sign(&k1, 21078, tags(&[("p", "someone")]), "no".into(), 4000);
        let me = Event::sign(&k1, 21078, tags(&[("p", "me")]), "yes".into(), 4001);
        publish(&mut c, &not_me);
        publish(&mut c, &me);
        let live = read_until(&mut l, |v| v[0] == "EVENT");
        assert_eq!(live.last().unwrap()[2]["id"], me.id.as_str());
        send(&mut l, json!(["CLOSE", "live"]));
        // The relay reads messages in order, so this REQ's EOSE means the
        // CLOSE is applied (as with a real relay, an event published before
        // the CLOSE is read may still go out).
        assert!(req(&mut l, "sync", json!({"kinds": [99]})).is_empty());
        let after = Event::sign(&k1, 21078, tags(&[("p", "me")]), "closed".into(), 4002);
        publish(&mut c, &after);
        // Nothing for a closed subscription: the next thing read is this EOSE.
        send(&mut l, json!(["REQ", "x", {"kinds": [99]}]));
        let next = read_until(&mut l, |v| v[0] == "EOSE" && v[1] == "x");
        assert!(next.iter().all(|v| v[0] != "EVENT"), "{next:?}");
    }

    #[test]
    fn expired_events_are_not_served() {
        let r = FakeRelay::start();
        let k = Keys::generate();
        let mut c = client(&r);
        let t = now();
        let gone = Event::sign(&k, 30078, tags(&[("d", "a"), ("expiration", &(t - 10).to_string())]), "".into(), t - 20);
        // Two seconds ahead: one second could pass before the REQ below.
        let soon = Event::sign(&k, 30078, tags(&[("d", "b"), ("expiration", &(t + 2).to_string())]), "".into(), t);
        let later = Event::sign(&k, 30078, tags(&[("d", "c"), ("expiration", &(t + 600).to_string())]), "".into(), t);
        for e in [&gone, &soon, &later] {
            publish(&mut c, e);
        }
        let got = req(&mut c, "1", json!({"kinds": [30078]}));
        assert!(!got.contains(&gone), "already expired when sent");
        assert!(got.contains(&soon) && got.contains(&later));
        std::thread::sleep(Duration::from_millis(2100));
        let got = req(&mut c, "2", json!({"kinds": [30078]}));
        assert_eq!(got, vec![later], "expired while kept");
    }
}
