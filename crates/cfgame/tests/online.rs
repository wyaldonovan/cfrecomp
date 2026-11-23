//! Two whole games playing each other online over loopback, with latency,
//! jitter and loss. Needs CF_ROM.

use cfgame::online::{NetPad, Role, Session};
use cfgame::script::Script;
use n64rt::Machine;
use std::time::{Duration, Instant};

fn rom() -> n64rom::Rom {
    let path = std::env::var("CF_ROM").expect("set CF_ROM to your Clay Fighter ROM");
    n64rom::Rom::open(path.as_ref()).unwrap()
}

fn boot() -> (Machine, cfjit::Jit) {
    let mut m = Machine::boot(rom()).unwrap();
    let mut jit = cfjit::Jit::chained();
    jit.precompile(&mut m.bus, m.entry);
    (m, jit)
}

/// A host and a joiner connected over loopback.
fn connect() -> (netplay::Link, netplay::Link) {
    let hs = netplay::bind_any().unwrap();
    let port = hs.local_addr().unwrap().port();
    let key = netplay::random_key();
    let hello = |key| netplay::Hello { protocol: netplay::PROTOCOL, build: "test".into(), rom: rom().identity(), key };
    let mut h = netplay::host(hs, hello(key));
    let here = std::net::SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, port);
    let code = netplay::JoinCode { public: here, lan: here, key };
    let mut j = netplay::join(netplay::bind_any().unwrap(), &code, hello(0));
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let (a, b) = (h.poll(), j.poll());
        if a == netplay::Status::Connected && b == netplay::Status::Connected {
            break;
        }
        assert!(Instant::now() < end, "no connection: {a:?} {b:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
    (h.into_link().unwrap(), j.into_link().unwrap())
}

fn session(link: netplay::Link, role: Role, dir: &std::path::Path) -> Session {
    let peer = link.peer();
    // A poor connection and a short input delay: rollbacks all the time.
    let lossy = netplay::Lossy::new(link, Duration::from_millis(50), Duration::from_millis(20), 0.03, role.player() as u64 + 7);
    Session::new(lossy, peer, role, 1, dir.to_path_buf()).unwrap()
}

struct Side {
    m: Machine,
    jit: cfjit::Jit,
    s: Session,
    role: Role,
    ended: Option<cfgame::online::End>,
}

impl Side {
    fn tick(&mut self, script: &Script) {
        if self.ended.is_some() {
            return;
        }
        let p = script.pads(self.m.frame);
        let local: NetPad = p[self.role.player()].into();
        let t = self.s.tick(local, &mut self.m, &mut self.jit);
        if t.ended.is_some() {
            self.ended = t.ended;
        }
    }
}

fn sides(dir: &std::path::Path) -> (Side, Side) {
    let (hl, jl) = connect();
    let (hm, hj) = boot();
    let (jm, jj) = boot();
    let mut host = Side { m: hm, jit: hj, s: session(hl, Role::Host, dir), role: Role::Host, ended: None };
    let mut join = Side { m: jm, jit: jj, s: session(jl, Role::Join, dir), role: Role::Join, ended: None };
    host.s.trace = Some(Default::default());
    join.s.trace = Some(Default::default());
    (host, join)
}

fn temp_dir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("cfgame-online-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Through the menus, character select and into the fight over a bad
/// connection, the two games agree at every confirmed frame.
#[test]
#[ignore]
fn two_games_stay_identical_over_a_bad_connection() {
    let script = Script::parse(include_str!("scripts/vs_match.txt")).unwrap();
    let dir = temp_dir("match");
    let (mut host, mut join) = sides(&dir);
    let goal = 2760;
    let started = Instant::now();
    while host.m.frame < goal || join.m.frame < goal {
        host.tick(&script);
        join.tick(&script);
        assert!(host.ended.is_none() && join.ended.is_none(), "ended: {:?} {:?}", host.ended, join.ended);
        assert!(started.elapsed() < Duration::from_secs(500), "too slow: frames {} {}", host.m.frame, join.m.frame);
        std::thread::sleep(Duration::from_millis(1));
    }
    let (a, b) = (host.s.trace.as_ref().unwrap(), join.s.trace.as_ref().unwrap());
    // Frames well behind both are confirmed on both.
    let mut compared = 0;
    for f in (100..goal - 30).step_by(10) {
        assert!(a.contains_key(&f) && b.contains_key(&f), "frame {f} not run on both");
        assert_eq!(a.get(&f), b.get(&f), "frame {f} differs");
        compared += 1;
    }
    assert!(compared > 250);
    assert!(cfgame::online::fighting(&host.m), "the match reached the fight");
    // Rollback happens only on a wrong guess of the other side's input,
    // which this script, holding inputs steady, makes now and then; the
    // sync test covers rolling back every frame.
    assert!(host.s.resimulated + join.s.resimulated > 50, "rollbacks happened: {} and {}", host.s.resimulated, join.s.resimulated);
    println!("frames re-simulated: host {}, joiner {}", host.s.resimulated, join.s.resimulated);
    // A third game, offline, fed the inputs the two settled on, matches.
    let (mut m, mut jit) = boot();
    for k in 1..goal - 30 {
        let pads = host.s.inputs[&k];
        assert_eq!(Some(&pads), join.s.inputs.get(&k), "both settled on the same inputs at {k}");
        cfgame::online::step(&mut m, &mut jit, pads);
        assert_eq!(m.frame, k);
        if k % 50 == 0 {
            assert_eq!(Some(&cfgame::online::checksum(&m)), a.get(&k), "offline replay differs at {k}");
        }
    }
}

/// A game corrupted on one side is caught within a second, the session
/// ends for both, and a report is written.
#[test]
#[ignore]
fn a_desync_is_caught_and_reported() {
    let script = Script::parse(include_str!("scripts/vs_match.txt")).unwrap();
    let dir = temp_dir("desync");
    let (mut host, mut join) = sides(&dir);
    let started = Instant::now();
    let mut corrupted_at = None;
    while host.ended.is_none() || join.ended.is_none() {
        host.tick(&script);
        join.tick(&script);
        if corrupted_at.is_none() && host.m.frame >= 600 {
            host.m.bus.rdram[0x200000] ^= 0xFF;
            corrupted_at = Some(host.m.frame);
        }
        assert!(started.elapsed() < Duration::from_secs(300), "no desync noticed");
        std::thread::sleep(Duration::from_millis(1));
    }
    let at = corrupted_at.unwrap() as i32;
    for side in [&host, &join] {
        match &side.ended {
            Some(cfgame::online::End::Desync { frame, report }) => {
                assert!(*frame >= at - 30 && *frame <= at + 60, "caught at {frame}, corrupted at {at}");
                let text = std::fs::read_to_string(report.as_ref().expect("a report")).unwrap();
                assert!(text.contains("desync report") && text.contains(&format!("frame {frame}")), "{text}");
            }
            other => panic!("{:?}: {other:?}", side.role),
        }
    }
}
