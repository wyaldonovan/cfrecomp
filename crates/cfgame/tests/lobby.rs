//! The online menu's states: host, join, play, end, rematch. Over loopback,
//! no ROM needed.

use cfgame::lobby::{Lobby, View};
use cfgame::online::{End, Role};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::{Duration, Instant};

fn hello(rom: u8) -> netplay::Hello {
    netplay::Hello { protocol: netplay::PROTOCOL, build: "test".into(), rom: [rom; 32], key: 0, name: String::new() }
}

fn dir() -> std::path::PathBuf {
    std::env::temp_dir()
}

/// A lobby hosting on loopback (no STUN): returns the code to join with.
fn host_on_loopback(l: &mut Lobby) -> String {
    l.host_with(|| {
        let s = netplay::bind_any().map_err(|e| e.to_string())?;
        let here = SocketAddrV4::new(Ipv4Addr::LOCALHOST, s.local_addr().map_err(|e| e.to_string())?.port());
        let code = netplay::JoinCode { public: here, lan: here, key: netplay::random_key() };
        Ok(cfgame::lobby::Hosted { socket: s, code, note: None, mapping: None })
    });
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        l.poll();
        if let View::Hosting { code, .. } = l.view() {
            return code;
        }
        assert!(Instant::now() < end, "never hosted: {:?}", l.view());
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Joins on loopback (no STUN), with a loopback reply code.
fn join_on_loopback(l: &mut Lobby, code: &str) -> Result<(), String> {
    l.join_with(code, |key| {
        let s = netplay::bind_any().map_err(|e| e.to_string())?;
        let here = SocketAddrV4::new(Ipv4Addr::LOCALHOST, s.local_addr().map_err(|e| e.to_string())?.port());
        Ok(cfgame::lobby::Joiner { socket: s, reply: Some(netplay::JoinCode { public: here, lan: here, key }) })
    })
}

/// Polls both until each has started a session (or times out).
fn until_both_start(a: &mut Lobby, b: &mut Lobby) -> (Role, Role) {
    let (mut ra, mut rb) = (None, None);
    let end = Instant::now() + Duration::from_secs(10);
    while ra.is_none() || rb.is_none() {
        ra = ra.or(a.poll());
        rb = rb.or(b.poll());
        assert!(Instant::now() < end, "no session: {:?} / {:?}", a.view(), b.view());
        std::thread::sleep(Duration::from_millis(5));
    }
    (ra.unwrap(), rb.unwrap())
}

#[test]
fn host_join_end_and_rematch() {
    let (mut h, mut j) = (Lobby::new(hello(1), Some(2), dir()), Lobby::new(hello(1), Some(2), dir()));
    let code = host_on_loopback(&mut h);
    join_on_loopback(&mut j, &code).unwrap();
    assert_eq!(until_both_start(&mut h, &mut j), (Role::Host, Role::Join));
    assert!(h.session().is_some() && j.session().is_some());
    assert!(matches!(h.view(), View::Playing { role: Role::Host, .. }));

    // The joiner leaves through the menu; the host hears it (here: told
    // directly). Both can still rematch.
    j.leave();
    match j.view() {
        View::Ended { message, can_rematch } => {
            assert!(message.contains("You left"), "{message}");
            assert!(can_rematch, "the leaver can rematch too");
        }
        v => panic!("{v:?}"),
    }
    h.end(End::Left);
    match h.view() {
        View::Ended { message, can_rematch, .. } => {
            assert!(message.contains("other player left"), "{message}");
            assert!(can_rematch);
        }
        v => panic!("{v:?}"),
    }
    assert!(h.session().is_none());

    // Both ask for a rematch: the same code, a fresh session.
    h.rematch();
    j.rematch();
    assert_eq!(until_both_start(&mut h, &mut j), (Role::Host, Role::Join));
}

#[test]
fn a_bad_code_is_refused_with_a_reason() {
    let mut j = Lobby::new(hello(1), Some(2), dir());
    let e = j.join("ABCD-EFGH").unwrap_err();
    assert!(e.contains("not complete"), "{e}");
    assert!(matches!(j.view(), View::Off));
}

#[test]
fn a_different_rom_fails_both_sides_plainly() {
    let (mut h, mut j) = (Lobby::new(hello(1), None, dir()), Lobby::new(hello(2), None, dir()));
    let code = host_on_loopback(&mut h);
    join_on_loopback(&mut j, &code).unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        h.poll();
        j.poll();
        if let (View::Failed { message: a }, View::Failed { message: b }) = (h.view(), j.view()) {
            assert!(a.contains("different ROM") && b.contains("different ROM"), "{a} / {b}");
            break;
        }
        assert!(Instant::now() < end, "{:?} / {:?}", h.view(), j.view());
        std::thread::sleep(Duration::from_millis(5));
    }
    h.cancel();
    assert!(matches!(h.view(), View::Off));
}

/// A session whose other side vanishes before the games synchronise does
/// not wait forever: it ends as a lost connection.
#[test]
fn a_session_that_never_synchronises_ends() {
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    socket.set_nonblocking(true).unwrap();
    let silent = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let peer = silent.local_addr().unwrap();
    let mut s = cfgame::online::Session::new(Link(socket), peer, Role::Host, 2, dir()).unwrap();
    s.set_sync_timeout(Duration::from_millis(300));
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(e) = s.poll() {
            assert_eq!(e, End::Dropped);
            break;
        }
        assert!(Instant::now() < end, "still waiting");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A bare UDP socket speaking GGRS's messages, for the test above.
struct Link(std::net::UdpSocket);

impl ggrs::NonBlockingSocket<std::net::SocketAddr> for Link {
    fn send_to(&mut self, _msg: &ggrs::Message, addr: &std::net::SocketAddr) {
        let _ = self.0.send_to(&[0], addr);
    }
    fn receive_all_messages(&mut self) -> Vec<(std::net::SocketAddr, ggrs::Message)> {
        Vec::new()
    }
}

/// Auto input delay: about one frame per 33 ms of round trip, 1 to 3.
#[test]
fn auto_input_delay_follows_ping() {
    use cfgame::online::auto_delay;
    assert_eq!(auto_delay(None), 2);
    assert_eq!(auto_delay(Some(5)), 1);
    assert_eq!(auto_delay(Some(40)), 1);
    assert_eq!(auto_delay(Some(70)), 2);
    assert_eq!(auto_delay(Some(100)), 3);
    assert_eq!(auto_delay(Some(400)), 3);
}

/// GGRS's advice to wait is followed, but never for more than a few
/// frames at a time, whatever the other side claims.
#[test]
fn waiting_is_capped() {
    use cfgame::online::capped_skip;
    assert_eq!(capped_skip(0, 2), 2);
    assert_eq!(capped_skip(2, 100), 4);
    assert_eq!(capped_skip(4, 1), 4);
}

/// When routers need both sides to send, the joiner shows a reply code and
/// the host pastes it: a code for another session is refused, the right
/// one taken, and the two connect.
#[test]
fn the_host_takes_the_joiners_reply_code() {
    let (mut h, mut j) = (Lobby::new(hello(1), Some(2), dir()), Lobby::new(hello(1), Some(2), dir()));
    let code = host_on_loopback(&mut h);
    join_on_loopback(&mut j, &code).unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    let reply = loop {
        j.poll();
        if let View::Joining { reply: Some(r), .. } = j.view() {
            break r;
        }
        assert!(Instant::now() < end, "{:?}", j.view());
        std::thread::sleep(Duration::from_millis(5));
    };
    let other = netplay::JoinCode { key: 12345, ..netplay::JoinCode::decode(&reply).unwrap() }.encode();
    assert!(h.add_reply(&other).is_err(), "a reply for another session is refused");
    h.add_reply(&reply).unwrap();
    assert!(j.add_reply(&reply).is_err(), "only the host takes reply codes");
    assert_eq!(until_both_start(&mut h, &mut j), (Role::Host, Role::Join));
}

/// The session knows both players' names, in player order (host first),
/// for the move list headings; a player with no name is "Player N".
#[test]
fn names_reach_the_session() {
    let named = |name: &str| netplay::Hello { protocol: netplay::PROTOCOL, build: "test".into(), rom: [1; 32], key: 0, name: name.into() };
    let (mut h, mut j) = (Lobby::new(named("Alice"), Some(2), dir()), Lobby::new(named("Bob"), Some(2), dir()));
    let code = host_on_loopback(&mut h);
    join_on_loopback(&mut j, &code).unwrap();
    until_both_start(&mut h, &mut j);
    assert_eq!(h.session().unwrap().names(), ["Alice".to_string(), "Bob".to_string()]);
    assert_eq!(j.session().unwrap().names(), ["Alice".to_string(), "Bob".to_string()]);
    let (mut h, mut j) = (Lobby::new(named(""), Some(2), dir()), Lobby::new(named("Bob"), Some(2), dir()));
    let code = host_on_loopback(&mut h);
    join_on_loopback(&mut j, &code).unwrap();
    until_both_start(&mut h, &mut j);
    assert_eq!(j.session().unwrap().names(), ["Player 1".to_string(), "Bob".to_string()]);
}
