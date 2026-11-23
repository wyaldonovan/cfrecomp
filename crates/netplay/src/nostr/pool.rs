//! A pool of Nostr relays, each on its own thread: what is published goes
//! to every relay, what any relay sends comes out once, checked. A relay
//! that is down, slow or hostile costs only its own thread.

use super::event::MAX_EVENT_BYTES;
use super::Event;
use serde_json::{json, Value};
use std::collections::{HashSet, VecDeque};
use std::io::ErrorKind;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tungstenite::client::IntoClientRequest;
use tungstenite::protocol::WebSocketConfig;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

/// The lobby's relays: the four that took presence and ephemeral signals
/// with the lobby's filters in the live check (relay_probe).
pub const RELAYS: &[&str] = &["wss://nos.lol", "wss://relay.primal.net", "wss://offchain.pub", "wss://relay.nostr.net"];

/// How long to wait for a TCP connection, a TLS handshake or a WebSocket
/// upgrade before giving up on this try.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// How long the thread rests when there is nothing to read.
const IDLE: Duration = Duration::from_millis(10);
const BACKOFF_FIRST: Duration = Duration::from_secs(1);
const BACKOFF_MAX: Duration = Duration::from_secs(30);
/// A connection that lasted this long resets the backoff.
const STABLE: Duration = Duration::from_secs(10);
const PING_EVERY: Duration = Duration::from_secs(30);
/// Messages kept for a relay that is not connected (oldest dropped).
const OUTBOX_MAX: usize = 100;
/// Events waiting for `poll` (oldest dropped).
const INBOX_MAX: usize = 5000;
/// Ids remembered to hand each event out once.
const SEEN_MAX: usize = 20000;
/// Larger WebSocket messages close the connection; below this, an event
/// over MAX_EVENT_BYTES is just dropped.
const MESSAGE_MAX: usize = 2 << 20;

struct Relay {
    url: String,
    connected: AtomicBool,
    outbox: Mutex<VecDeque<String>>,
}

#[derive(Default)]
struct Subs {
    version: u64,
    list: Vec<(String, Vec<Value>)>,
}

#[derive(Default)]
struct Inbox {
    events: VecDeque<Event>,
    seen: HashSet<String>,
    order: VecDeque<String>,
}

struct Shared {
    stop: AtomicBool,
    relays: Vec<Relay>,
    subs: Mutex<Subs>,
    inbox: Mutex<Inbox>,
}

/// Relays on background threads. Dropping it (or `shutdown`) returns at
/// once: a closing thread sends what is queued (a second at most) and then
/// stops them.
pub struct Pool {
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
}

impl Pool {
    /// Starts one thread per relay URL (`ws://` or `wss://`). Each connects,
    /// sends every subscription again after a reconnect, and retries after
    /// 1 s, doubling to 30 s, while it cannot connect.
    pub fn connect(urls: &[String]) -> Pool {
        let shared = Arc::new(Shared {
            stop: AtomicBool::new(false),
            relays: urls
                .iter()
                .map(|u| Relay { url: u.clone(), connected: AtomicBool::new(false), outbox: Mutex::new(VecDeque::new()) })
                .collect(),
            subs: Mutex::new(Subs::default()),
            inbox: Mutex::new(Inbox::default()),
        });
        let threads = (0..urls.len())
            .map(|i| {
                let shared = shared.clone();
                std::thread::Builder::new()
                    .name(format!("nostr relay {}", urls[i]))
                    .spawn(move || relay_thread(&shared, i))
                    .expect("a relay thread")
            })
            .collect();
        Pool { shared, threads }
    }

    /// Sends `e` to every relay (queued while one is not connected).
    pub fn publish(&self, e: &Event) {
        let msg = json!(["EVENT", e]).to_string();
        for r in &self.shared.relays {
            let mut q = r.outbox.lock().unwrap();
            if q.len() >= OUTBOX_MAX {
                q.pop_front();
            }
            q.push_back(msg.clone());
        }
    }

    /// Subscribes (or replaces subscription `id`) on every relay, now and
    /// after every reconnect. `filters` is one NIP-01 filter object or an
    /// array of them.
    pub fn subscribe(&self, id: &str, filters: Value) {
        let filters = match filters {
            Value::Array(a) => a,
            f => vec![f],
        };
        let mut s = self.shared.subs.lock().unwrap();
        s.list.retain(|(i, _)| i != id);
        s.list.push((id.to_string(), filters));
        s.version += 1;
    }

    /// Events received since the last poll, from any relay: each id once,
    /// signatures checked, none larger than MAX_EVENT_BYTES.
    pub fn poll(&self) -> Vec<Event> {
        self.shared.inbox.lock().unwrap().events.drain(..).collect()
    }

    /// As `poll`, the oldest `max` at most; the rest stay for the next call
    /// (the inbox keeps INBOX_MAX, dropping the oldest beyond that).
    pub fn poll_max(&self, max: usize) -> Vec<Event> {
        let mut inbox = self.shared.inbox.lock().unwrap();
        let n = max.min(inbox.events.len());
        inbox.events.drain(..n).collect()
    }

    /// How many relays are connected now.
    pub fn connected(&self) -> usize {
        self.shared.relays.iter().filter(|r| r.connected.load(Ordering::SeqCst)).count()
    }

    /// Returns at once; what is queued is sent to the connected relays
    /// (a second at most) and every thread stopped in the background.
    /// `Closing::wait` waits for that, for a caller about to exit.
    pub fn shutdown(mut self) -> Closing {
        self.close()
    }

    fn close(&mut self) -> Closing {
        let threads = std::mem::take(&mut self.threads);
        if threads.is_empty() {
            return Closing { closer: None };
        }
        let shared = self.shared.clone();
        let closer = std::thread::Builder::new().name("nostr pool closing".into()).spawn({
            let shared = shared.clone();
            move || finish(&shared, threads)
        });
        match closer {
            Ok(h) => Closing { closer: Some(h) },
            Err(_) => {
                // No thread for the goodbye: stop at once instead.
                shared.stop.store(true, Ordering::SeqCst);
                Closing { closer: None }
            }
        }
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

/// The pool's relay threads finishing after `Pool::shutdown`.
pub struct Closing {
    closer: Option<JoinHandle<bool>>,
}

impl Closing {
    /// Waits up to `max` for the queued messages to go out and the threads
    /// to stop; true when they did (in time).
    pub fn wait(mut self, max: Duration) -> bool {
        let Some(h) = self.closer.take() else { return true };
        let end = Instant::now() + max;
        while !h.is_finished() {
            if Instant::now() >= end {
                return false;
            }
            std::thread::sleep(Duration::from_millis(2).min(end.saturating_duration_since(Instant::now())));
        }
        h.join().unwrap_or(false)
    }
}

/// On the closing thread: sends what is queued (a second at most), stops
/// the relay threads and joins those that end within a second; true when
/// everything went and every thread ended.
fn finish(shared: &Shared, threads: Vec<JoinHandle<()>>) -> bool {
    let pending = || shared.relays.iter().any(|r| r.connected.load(Ordering::SeqCst) && !r.outbox.lock().unwrap().is_empty());
    let end = Instant::now() + Duration::from_secs(1);
    while Instant::now() < end && pending() {
        std::thread::sleep(Duration::from_millis(5));
    }
    let sent = !pending();
    shared.stop.store(true, Ordering::SeqCst);
    // Threads notice within a read tick, but one may be stuck in a DNS
    // lookup or a handshake: wait a little, then leave it to finish on its
    // own.
    let end = Instant::now() + Duration::from_secs(1);
    while Instant::now() < end && threads.iter().any(|t| !t.is_finished()) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut all = true;
    for t in threads {
        if t.is_finished() {
            let _ = t.join();
        } else {
            all = false;
        }
    }
    sent && all
}

type Ws = WebSocket<MaybeTlsStream<TcpStream>>;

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

/// Sleeps `d` in short steps; false when the pool stops meanwhile.
fn nap(shared: &Shared, d: Duration) -> bool {
    let end = Instant::now() + d;
    while Instant::now() < end {
        if shared.stop.load(Ordering::SeqCst) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20).min(end.saturating_duration_since(Instant::now())));
    }
    !shared.stop.load(Ordering::SeqCst)
}

fn relay_thread(shared: &Shared, i: usize) {
    let relay = &shared.relays[i];
    let mut backoff = BACKOFF_FIRST;
    while !shared.stop.load(Ordering::SeqCst) {
        if let Ok(ws) = open(&relay.url) {
            relay.connected.store(true, Ordering::SeqCst);
            let began = Instant::now();
            run(shared, relay, ws);
            relay.connected.store(false, Ordering::SeqCst);
            if began.elapsed() >= STABLE {
                backoff = BACKOFF_FIRST;
            }
        }
        if !nap(shared, backoff) {
            break;
        }
        backoff = (backoff * 2).min(BACKOFF_MAX);
    }
}

/// Connects with timeouts on every step (tungstenite::connect has none on
/// the TCP connect), TLS for `wss://` through the system's own.
fn open(url: &str) -> Result<Ws, String> {
    let req = url.into_client_request().map_err(|e| e.to_string())?;
    let uri = req.uri();
    let host = uri.host().ok_or("no host")?.trim_start_matches('[').trim_end_matches(']').to_string();
    let port = uri.port_u16().unwrap_or(if uri.scheme_str() == Some("wss") { 443 } else { 80 });
    let addrs: Vec<_> = (host.as_str(), port).to_socket_addrs().map_err(|e| e.to_string())?.collect();
    let stream = addrs
        .iter()
        .find_map(|a| TcpStream::connect_timeout(a, CONNECT_TIMEOUT).ok())
        .ok_or("could not connect")?;
    stream.set_read_timeout(Some(CONNECT_TIMEOUT)).map_err(|e| e.to_string())?;
    stream.set_write_timeout(Some(CONNECT_TIMEOUT)).map_err(|e| e.to_string())?;
    let _ = stream.set_nodelay(true);
    let config = WebSocketConfig::default().max_message_size(Some(MESSAGE_MAX)).max_frame_size(Some(MESSAGE_MAX));
    let (mut ws, _) = tungstenite::client_tls_with_config(req, stream, Some(config), None).map_err(|e| e.to_string())?;
    // Non-blocking from here on, so the thread keeps sending and can stop
    // (a timed-out blocking read leaves a Windows socket undefined).
    let tcp = match ws.get_mut() {
        MaybeTlsStream::Plain(s) => s,
        MaybeTlsStream::NativeTls(s) => s.get_mut(),
        _ => return Err("an unknown stream".into()),
    };
    tcp.set_nonblocking(true).map_err(|e| e.to_string())?;
    Ok(ws)
}

/// Talks to one connected relay until it fails or the pool stops.
fn run(shared: &Shared, relay: &Relay, mut ws: Ws) {
    let mut sent_version: Option<u64> = None;
    let mut last_ping = Instant::now();
    loop {
        if shared.stop.load(Ordering::SeqCst) {
            let _ = ws.close(None);
            let _ = ws.flush();
            return;
        }
        let subs = {
            let s = shared.subs.lock().unwrap();
            (sent_version != Some(s.version)).then(|| (s.version, s.list.clone()))
        };
        if let Some((v, list)) = subs {
            for (id, filters) in list {
                let mut req = vec![json!("REQ"), json!(id)];
                req.extend(filters);
                if !sent(ws.send(Message::text(Value::Array(req).to_string()))) {
                    return;
                }
            }
            sent_version = Some(v);
        }
        loop {
            let Some(m) = relay.outbox.lock().unwrap().pop_front() else { break };
            if !sent(ws.send(Message::text(m.clone()))) {
                relay.outbox.lock().unwrap().push_front(m);
                return;
            }
        }
        if last_ping.elapsed() >= PING_EVERY {
            if !sent(ws.send(Message::Ping(Vec::new().into()))) {
                return;
            }
            last_ping = Instant::now();
        }
        if !sent(ws.flush()) {
            return;
        }
        match ws.read() {
            Ok(Message::Text(t)) => receive(shared, t.as_str()),
            Ok(Message::Close(_)) => return,
            Ok(_) => {}
            Err(e) if is_timeout(&e) => std::thread::sleep(IDLE),
            Err(_) => return,
        }
    }
}

/// Takes in one relay message: new, small, verified events only.
fn receive(shared: &Shared, text: &str) {
    if text.len() > MAX_EVENT_BYTES + 512 {
        return;
    }
    let Ok(Value::Array(mut msg)) = serde_json::from_str::<Value>(text) else { return };
    if msg.len() != 3 {
        return;
    }
    let Ok(e) = serde_json::from_value::<Event>(msg.pop().unwrap_or_default()) else { return };
    if serde_json::to_string(&e).map_or(true, |s| s.len() > MAX_EVENT_BYTES) {
        return;
    }
    if shared.inbox.lock().unwrap().seen.contains(&e.id) || !e.verify() {
        return;
    }
    let mut inbox = shared.inbox.lock().unwrap();
    if !inbox.seen.insert(e.id.clone()) {
        return;
    }
    inbox.order.push_back(e.id.clone());
    if inbox.order.len() > SEEN_MAX {
        if let Some(old) = inbox.order.pop_front() {
            inbox.seen.remove(&old);
        }
    }
    if inbox.events.len() >= INBOX_MAX {
        inbox.events.pop_front();
    }
    inbox.events.push_back(e);
}
