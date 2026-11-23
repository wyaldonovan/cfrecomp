//! The online menu's states: host, join, play, end, rematch. Over loopback,
//! no ROM needed.

use cfgame::lobby::{Lobby, View};
use cfgame::online::{End, Role};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::{Duration, Instant};

fn hello(rom: u8) -> netplay::Hello {
    netplay::Hello { protocol: netplay::PROTOCOL, build: "test".into(), rom: [rom; 32], key: 0 }
}

fn dir() -> std::path::PathBuf {
    std::env::temp_dir()
}

/// A lobby hosting on loopback (no STUN): returns the code to join with.
fn host_on_loopback(l: &mut Lobby) -> String {
    l.host_with(|| {
        let s = netplay::bind_any().map_err(|e| e.to_string())?;
        let here = SocketAddrV4::new(Ipv4Addr::LOCALHOST, s.local_addr().map_err(|e| e.to_string())?.port());
        Ok((s, netplay::JoinCode { public: here, lan: here, key: netplay::random_key() }, None))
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
    let (mut h, mut j) = (Lobby::new(hello(1), 2, dir()), Lobby::new(hello(1), 2, dir()));
    let code = host_on_loopback(&mut h);
    j.join(&code).unwrap();
    assert_eq!(until_both_start(&mut h, &mut j), (Role::Host, Role::Join));
    assert!(h.session().is_some() && j.session().is_some());
    assert!(matches!(h.view(), View::Playing { role: Role::Host, .. }));

    // The joiner leaves; the host hears it (here: told directly).
    j.end(End::Quit);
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
    let mut j = Lobby::new(hello(1), 2, dir());
    let e = j.join("ABCD-EFGH").unwrap_err();
    assert!(e.contains("not complete"), "{e}");
    assert!(matches!(j.view(), View::Off));
}

#[test]
fn a_different_rom_fails_both_sides_plainly() {
    let (mut h, mut j) = (Lobby::new(hello(1), 2, dir()), Lobby::new(hello(2), 2, dir()));
    let code = host_on_loopback(&mut h);
    j.join(&code).unwrap();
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
