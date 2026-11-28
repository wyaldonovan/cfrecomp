//! The Players list: lobbies meeting over a (fake, loopback) Nostr relay,
//! challenges, and the automatic connection into a session. No ROM.

use cfgame::lobby::{Hosted, Joiner, Lobby, View};
use cfgame::online::Role;
use netplay::nostr::fake_relay::FakeRelay;
use netplay::nostr::{Keys, LobbyNet, Pool, Status};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::{Duration, Instant};

fn hello() -> netplay::Hello {
    netplay::Hello { protocol: netplay::PROTOCOL, build: "test".into(), rom: [1; 32], key: 0, name: String::new() }
}

/// A lobby on loopback (no router, no STUN), in the list as `name`.
fn player(relay: &FakeRelay, name: &str) -> Lobby {
    let mut l = Lobby::new(hello(), Some(2), std::env::temp_dir());
    l.set_preparers(
        || {
            let s = netplay::bind_any().map_err(|e| e.to_string())?;
            let here = SocketAddrV4::new(Ipv4Addr::LOCALHOST, s.local_addr().map_err(|e| e.to_string())?.port());
            Ok(Hosted { socket: s, code: netplay::JoinCode { public: here, lan: here, key: netplay::random_key() }, note: None, mapping: None })
        },
        |key| {
            let s = netplay::bind_any().map_err(|e| e.to_string())?;
            let here = SocketAddrV4::new(Ipv4Addr::LOCALHOST, s.local_addr().map_err(|e| e.to_string())?.port());
            Ok(Joiner { socket: s, reply: Some(netplay::JoinCode { public: here, lan: here, key }) })
        },
    );
    l.rom_ok(true);
    let mut net = LobbyNet::new(Keys::generate(), "test-build".into(), Pool::connect(&[relay.url()]));
    net.set_name(name).unwrap();
    l.enter_lobby(net).unwrap();
    l
}

/// Polls every lobby until `done` holds (or fails after 10 s).
fn until(ls: &mut [&mut Lobby], what: &str, mut done: impl FnMut(&mut [&mut Lobby]) -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !done(ls) {
        for l in ls.iter_mut() {
            l.poll();
        }
        assert!(Instant::now() < end, "{what}: {:?}", ls.iter().map(|l| l.view()).collect::<Vec<_>>());
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn key_of(l: &Lobby, name: &str) -> String {
    l.players().into_iter().find(|p| p.name == name).map(|p| p.key).unwrap_or_default()
}

fn sees(l: &Lobby, name: &str, status: Status) -> bool {
    l.players().iter().any(|p| p.name == name && p.status == status)
}

#[test]
fn a_challenge_accepted_starts_a_session_with_the_challenger_as_host() {
    let relay = FakeRelay::start();
    let (mut a, mut b) = (player(&relay, "Alice"), player(&relay, "Bob"));
    until(&mut [&mut a, &mut b], "listed", |l| sees(l[0], "Bob", Status::Available) && sees(l[1], "Alice", Status::Available));
    let bob = key_of(&a, "Bob");
    a.challenge(&bob).unwrap();
    until(&mut [&mut a, &mut b], "challenged", |l| !l[1].incoming().is_empty());
    let (id, from, left) = b.incoming()[0].clone();
    assert_eq!(from.name, "Alice");
    assert!((25..=30).contains(&left), "{left}");
    assert!(matches!(a.outgoing(), Some((ref p, _)) if p.name == "Bob"));
    b.accept(&id).unwrap();
    let (mut ra, mut rb) = (None, None);
    let end = Instant::now() + Duration::from_secs(15);
    while ra.is_none() || rb.is_none() {
        ra = ra.or(a.poll());
        rb = rb.or(b.poll());
        assert!(Instant::now() < end, "no session: {:?} / {:?}", a.view(), b.view());
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!((ra.unwrap(), rb.unwrap()), (Role::Host, Role::Join), "the challenger is player 1, the challenged player 2");
    assert!(a.session().is_some() && b.session().is_some());
}

#[test]
fn declined_and_cancelled_challenges_leave_both_available() {
    let relay = FakeRelay::start();
    let (mut a, mut b, mut c) = (player(&relay, "Alice"), player(&relay, "Bob"), player(&relay, "Carol"));
    until(&mut [&mut a, &mut b, &mut c], "listed", |l| sees(l[0], "Bob", Status::Available) && sees(l[2], "Alice", Status::Available));
    let bob = key_of(&a, "Bob");
    a.challenge(&bob).unwrap();
    until(&mut [&mut a, &mut b, &mut c], "challenged", |l| !l[1].incoming().is_empty());
    let id = b.incoming()[0].0.clone();
    b.decline(&id);
    until(&mut [&mut a, &mut b, &mut c], "declined", |l| l[0].outgoing().is_none() && l[1].incoming().is_empty());
    until(&mut [&mut a, &mut b, &mut c], "available again", |l| sees(l[2], "Alice", Status::Available) && sees(l[2], "Bob", Status::Available));
    assert!(matches!(a.view(), View::Players { .. }), "{:?}", a.view());
    // Challenging the same player again at once would be dropped as a
    // flood on their side: it is refused here, with the reason.
    let e = a.challenge(&bob).unwrap_err();
    assert!(e.contains("again"), "{e}");
    // A challenge cancelled before an answer vanishes on the other side.
    let bob_for_carol = key_of(&c, "Bob");
    c.challenge(&bob_for_carol).unwrap();
    until(&mut [&mut a, &mut b, &mut c], "challenged by Carol", |l| !l[1].incoming().is_empty());
    c.cancel_challenge();
    until(&mut [&mut a, &mut b, &mut c], "cancelled", |l| l[1].incoming().is_empty() && l[2].outgoing().is_none());
    until(&mut [&mut a, &mut b, &mut c], "available after cancel", |l| sees(l[0], "Carol", Status::Available));
}

#[test]
fn in_a_match_shows_in_a_match_and_cannot_be_challenged() {
    let relay = FakeRelay::start();
    let (mut a, mut b, mut c) = (player(&relay, "Alice"), player(&relay, "Bob"), player(&relay, "Carol"));
    until(&mut [&mut a, &mut b, &mut c], "listed", |l| sees(l[0], "Bob", Status::Available) && sees(l[2], "Alice", Status::Available) && sees(l[2], "Bob", Status::Available));
    let bob = key_of(&a, "Bob");
    a.challenge(&bob).unwrap();
    until(&mut [&mut a, &mut b, &mut c], "challenged", |l| !l[1].incoming().is_empty());
    let id = b.incoming()[0].0.clone();
    b.accept(&id).unwrap();
    until(&mut [&mut a, &mut b, &mut c], "both playing", |l| l[0].playing() && l[1].playing());
    until(&mut [&mut a, &mut b, &mut c], "listed as in a match", |l| sees(l[2], "Alice", Status::InMatch) && sees(l[2], "Bob", Status::InMatch));
    let alice = key_of(&c, "Alice");
    assert!(c.challenge(&alice).is_err(), "someone in a match cannot be challenged");
}

#[test]
fn notice_counts_down_and_clears_on_answer() {
    let relay = FakeRelay::start();
    let (mut a, mut b) = (player(&relay, "Alice"), player(&relay, "Bob"));
    until(&mut [&mut a, &mut b], "listed", |l| sees(l[0], "Bob", Status::Available));
    assert_eq!(b.notice(), None);
    let bob = key_of(&a, "Bob");
    a.challenge(&bob).unwrap();
    until(&mut [&mut a, &mut b], "challenged", |l| l[1].notice().is_some());
    let n = b.notice().unwrap();
    assert!(n.starts_with("Alice #") && n.contains("challenges you") && n.contains("Esc, then Online"), "{n}");
    assert!(n.ends_with("s)"), "a countdown: {n}");
    let id = b.incoming()[0].0.clone();
    b.decline(&id);
    assert_eq!(b.notice(), None, "answered: no notice");
}

#[test]
fn only_the_known_good_rom_enters_the_lobby() {
    let relay = FakeRelay::start();
    let mut l = Lobby::new(hello(), Some(2), std::env::temp_dir());
    l.rom_ok(false);
    let net = LobbyNet::new(Keys::generate(), "test-build".into(), Pool::connect(&[relay.url()]));
    let e = l.enter_lobby(net).unwrap_err();
    assert!(e.contains("USA"), "{e}");
    assert!(!matches!(l.view(), View::Players { .. }));
}

/// An accepted challenge that does not connect in time (here the host is
/// still preparing) returns both players to the list, saying why, instead
/// of leaving them "Connecting" for ever.
#[test]
fn an_accepted_challenge_that_never_connects_returns_both_to_the_list() {
    let relay = FakeRelay::start();
    let (mut a, mut b) = (player(&relay, "Alice"), player(&relay, "Bob"));
    a.set_preparers(
        || {
            std::thread::sleep(Duration::from_secs(4));
            Err("too slow".into())
        },
        |_| Err("unused".into()),
    );
    b.set_connect_timeout(1);
    until(&mut [&mut a, &mut b], "listed", |l| sees(l[0], "Bob", Status::Available));
    let bob = key_of(&a, "Bob");
    a.challenge(&bob).unwrap();
    until(&mut [&mut a, &mut b], "challenged", |l| !l[1].incoming().is_empty());
    let id = b.incoming()[0].0.clone();
    b.accept(&id).unwrap();
    until(&mut [&mut a, &mut b], "both back in the list", |l| {
        matches!(l[1].view(), View::Players { note: Some(ref n), .. } if n.contains("connect"))
            && matches!(l[0].view(), View::Players { outgoing: None, note: Some(_), .. })
    });
    until(&mut [&mut a, &mut b], "available again", |l| sees(l[0], "Bob", Status::Available) && sees(l[1], "Alice", Status::Available));
}

/// While a challenge is under way, playing a friend with a code is refused
/// (it would take over the connection the challenge is using), and so is
/// challenging while a challenge waits for this player's answer.
#[test]
fn one_thing_at_a_time() {
    let relay = FakeRelay::start();
    let (mut a, mut b, mut c) = (player(&relay, "Alice"), player(&relay, "Bob"), player(&relay, "Carol"));
    until(&mut [&mut a, &mut b, &mut c], "listed", |l| sees(l[0], "Bob", Status::Available) && sees(l[1], "Carol", Status::Available));
    let bob = key_of(&a, "Bob");
    a.challenge(&bob).unwrap();
    assert!(a.join("AAAA-AAAA-AAAA-AAAA-AAAA-AAAA-AAAA").is_err(), "no code play during a challenge");
    until(&mut [&mut a, &mut b, &mut c], "challenged", |l| !l[1].incoming().is_empty());
    let carol = key_of(&b, "Carol");
    let e = b.challenge(&carol).unwrap_err();
    assert!(e.to_lowercase().contains("answer"), "{e}");
}
