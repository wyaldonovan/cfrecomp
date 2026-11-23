//! The relay pool against fake relays on loopback: events merged once,
//! a dead or silent relay changes nothing, subscriptions come back after a
//! reconnect, forged and oversized events never come out.

use netplay::nostr::fake_relay::FakeRelay;
use netplay::nostr::pool::{Pool, RELAYS};
use netplay::nostr::{Event, Keys, MAX_EVENT_BYTES};
use serde_json::json;
use std::time::{Duration, Instant};

/// Waits up to `secs` for `f` to hold, checking every 20 ms.
fn wait(secs: u64, mut f: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    f()
}

fn signal(k: &Keys, to: &str, text: &str) -> Event {
    Event::sign(k, 21078, vec![vec!["p".into(), to.into()]], text.into(), 1_700_000_000)
}

fn presence(k: &Keys, text: &str) -> Event {
    Event::sign(k, 30078, vec![vec!["d".into(), "lobby".into()]], text.into(), 1_700_000_000)
}

fn urls(rs: &[&FakeRelay]) -> Vec<String> {
    rs.iter().map(|r| r.url()).collect()
}

/// Collects what `p` polls until `f` holds for the whole collection.
fn collect_until(p: &Pool, secs: u64, mut f: impl FnMut(&[Event]) -> bool) -> Vec<Event> {
    let mut got = Vec::new();
    wait(secs, || {
        got.extend(p.poll());
        f(&got)
    });
    got
}

#[test]
fn relays_are_the_four_that_passed_the_live_check() {
    assert_eq!(RELAYS, &["wss://nos.lol", "wss://relay.primal.net", "wss://offchain.pub", "wss://relay.nostr.net"]);
}

#[test]
fn events_from_two_relays_are_merged_once() {
    let (r1, r2) = (FakeRelay::start(), FakeRelay::start());
    let reader = Pool::connect(&urls(&[&r1, &r2]));
    reader.subscribe("lobby", json!({"kinds": [30078], "#d": ["lobby"]}));
    assert!(wait(10, || reader.connected() == 2), "both relays connect");
    let writer = Pool::connect(&urls(&[&r1, &r2]));
    let k = Keys::generate();
    let both = presence(&k, "on both relays");
    writer.publish(&both);
    assert!(wait(10, || r1.events().contains(&both) && r2.events().contains(&both)), "published to every relay");
    let only = presence(&Keys::generate(), "only on the second");
    let solo = Pool::connect(&[r2.url()]);
    solo.publish(&only);
    let got = collect_until(&reader, 10, |g| g.contains(&both) && g.contains(&only));
    // Both relays served `both`, and it may be served again on a resubscribe:
    // give stragglers a moment, then count.
    std::thread::sleep(Duration::from_millis(300));
    let mut got = got;
    got.extend(reader.poll());
    assert_eq!(got.iter().filter(|e| **e == both).count(), 1, "each id once: {got:?}");
    assert_eq!(got.iter().filter(|e| **e == only).count(), 1);

    // A second subscription returns stored events it matches, still once.
    reader.subscribe("again", json!([{"kinds": [30078]}, {"authors": [k.public_hex()]}]));
    std::thread::sleep(Duration::from_millis(500));
    assert!(reader.poll().is_empty(), "already seen ids are not handed out again");
    reader.shutdown();
    writer.shutdown();
    solo.shutdown();
}

#[test]
fn pool_survives_a_dead_relay() {
    let (r1, r2) = (FakeRelay::start(), FakeRelay::start());
    // A port nobody answers on, and one that takes the connection but
    // never says a word: neither may hold anything up.
    let refused = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        format!("ws://127.0.0.1:{}", l.local_addr().unwrap().port())
    };
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let silent_url = format!("ws://127.0.0.1:{}", silent.local_addr().unwrap().port());
    let me = Keys::generate();
    let pool = Pool::connect(&[r1.url(), r2.url(), refused, silent_url]);
    pool.subscribe("mine", json!({"kinds": [21078], "#p": [me.public_hex()]}));
    assert!(wait(10, || pool.connected() == 2), "the two live relays connect, the others do not count");

    r1.stop();
    assert!(wait(10, || pool.connected() == 1), "a relay that falls over stops counting");

    let other = Keys::generate();
    let sender = Pool::connect(&[r2.url()]);
    assert!(wait(10, || sender.connected() == 1));
    let e = signal(&other, &me.public_hex(), "through the live relay");
    sender.publish(&e);
    let got = collect_until(&pool, 10, |g| g.contains(&e));
    assert!(got.contains(&e), "poll still works through the other relay");

    let mine = signal(&me, &other.public_hex(), "and publishing too");
    pool.publish(&mine);
    assert!(wait(10, || r2.received().contains(&mine)));
    assert_eq!(pool.connected(), 1);

    let t = Instant::now();
    pool.shutdown();
    sender.shutdown();
    assert!(t.elapsed() < Duration::from_millis(100), "shutdown does not wait on the dead relays: {:?}", t.elapsed());
    drop(silent);
}

#[test]
fn shutdown_returns_at_once_and_still_sends() {
    let r = FakeRelay::start();
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let silent_url = format!("ws://127.0.0.1:{}", silent.local_addr().unwrap().port());
    let pool = Pool::connect(&[r.url(), silent_url.clone()]);
    assert!(wait(10, || pool.connected() == 1));
    let k = Keys::generate();
    let last = presence(&k, "said on the way out");
    pool.publish(&last);
    let t = Instant::now();
    let closing = pool.shutdown();
    assert!(t.elapsed() < Duration::from_millis(100), "shutdown blocks: {:?}", t.elapsed());
    assert!(wait(5, || r.received().contains(&last)), "what was queued is still sent");
    // The relay thread stuck on the silent relay's handshake is left to
    // finish on its own: waiting is bounded.
    let t = Instant::now();
    let _ = closing.wait(Duration::from_millis(300));
    assert!(t.elapsed() < Duration::from_millis(600), "{:?}", t.elapsed());

    // Dropping does not block either.
    let pool = Pool::connect(&[silent_url]);
    std::thread::sleep(Duration::from_millis(50));
    let t = Instant::now();
    drop(pool);
    assert!(t.elapsed() < Duration::from_millis(100), "drop blocks: {:?}", t.elapsed());

    // With nothing in the way, waiting reports everything sent and stopped.
    let pool = Pool::connect(&[r.url()]);
    assert!(wait(10, || pool.connected() == 1));
    let bye = presence(&Keys::generate(), "bye");
    pool.publish(&bye);
    assert!(pool.shutdown().wait(Duration::from_secs(5)), "sent and stopped");
    assert!(r.received().contains(&bye));
    drop(silent);
}

#[test]
fn subscriptions_return_after_a_reconnect() {
    let r = FakeRelay::start();
    let me = Keys::generate();
    let pool = Pool::connect(&[r.url()]);
    pool.subscribe("mine", json!({"kinds": [21078], "#p": [me.public_hex()]}));
    let sender = Pool::connect(&[r.url()]);
    assert!(wait(10, || pool.connected() == 1 && sender.connected() == 1));
    let other = Keys::generate();
    let first = signal(&other, &me.public_hex(), "before");
    sender.publish(&first);
    assert!(collect_until(&pool, 10, |g| g.contains(&first)).contains(&first));

    r.drop_connections();
    assert!(wait(5, || pool.connected() == 0), "the drop is noticed (the retry waits a second)");
    // Ephemeral events reach only live subscriptions: keep sending fresh
    // ones until one arrives, which needs the reconnect and the REQ again.
    let mut sent = Vec::new();
    let mut got = Vec::new();
    let end = Instant::now() + Duration::from_secs(15);
    while Instant::now() < end && !got.iter().any(|e| sent.contains(e)) {
        let e = signal(&other, &me.public_hex(), &format!("after {}", sent.len()));
        sender.publish(&e);
        sent.push(e);
        std::thread::sleep(Duration::from_millis(200));
        got.extend(pool.poll());
    }
    assert!(got.iter().any(|e| sent.contains(e)), "a new event arrives after the relay dropped us");
    assert_eq!(pool.connected(), 1);
    pool.shutdown();
    sender.shutdown();
}

#[test]
fn unverifiable_events_are_dropped() {
    let r = FakeRelay::start();
    let me = Keys::generate();
    let pool = Pool::connect(&[r.url()]);
    pool.subscribe("mine", json!({"kinds": [21078], "#p": [me.public_hex()]}));
    let sender = Pool::connect(&[r.url()]);
    assert!(wait(10, || pool.connected() == 1 && sender.connected() == 1));
    let k = Keys::generate();
    let mut forged = signal(&k, &me.public_hex(), "genuine");
    forged.content = "changed after signing".into();
    let mut bad_sig = signal(&k, &me.public_hex(), "bad signature");
    bad_sig.sig = "00".repeat(64);
    let mut stolen = signal(&k, &me.public_hex(), "someone else's key");
    stolen.pubkey = Keys::generate().public_hex();
    let huge = signal(&k, &me.public_hex(), &"x".repeat(MAX_EVENT_BYTES + 10));
    let megabyte = signal(&k, &me.public_hex(), &"y".repeat(1 << 20));
    let good = signal(&k, &me.public_hex(), "the last one, fine");
    for e in [&forged, &bad_sig, &stolen, &huge, &megabyte, &good] {
        sender.publish(e);
    }
    assert!(wait(10, || r.received().contains(&good)), "the fake relay passes everything on");
    let got = collect_until(&pool, 10, |g| g.contains(&good));
    std::thread::sleep(Duration::from_millis(300));
    let mut got = got;
    got.extend(pool.poll());
    assert_eq!(got, vec![good], "only the genuine, small event");
    assert_eq!(pool.connected(), 1, "a hostile event does not cost the connection");
    pool.shutdown();
    sender.shutdown();
}
