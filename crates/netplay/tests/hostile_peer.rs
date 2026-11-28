//! A hostile online opponent: a real GGRS session on each side over
//! loopback, and packets the other player was never meant to send, sent
//! from that player's own address with its session's magic number, so they
//! reach GGRS. The honest side must keep running: no panic, no abort.
//!
//! Each attack is one that crashed the honest side before `Link` checked
//! GGRS messages (see `GgrsGuard` in link.rs).

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ggrs::{GgrsError, GgrsRequest, NonBlockingSocket, P2PSession, PlayerType, SessionBuilder, SessionState};
use netplay::{bind_any, host, join, random_key, Hello, JoinCode, Link, Status, PROTOCOL};

struct Cfg;
impl ggrs::Config for Cfg {
    type Input = u8;
    type InputPredictor = ggrs::PredictRepeatLast;
    type State = u64;
    type Address = SocketAddr;
}

/// The other player's socket: sends what its GGRS session sends, but
/// rewritten when asked, and remembers its session's magic number.
struct Spy {
    link: Link,
    raw: UdpSocket,
    nowhere: SocketAddr,
    magic: Arc<AtomicU32>,
    /// Report this side's own last frame as -1 in every Input.
    lie_about_last_frame: bool,
    /// ...and mark this side disconnected in every Input.
    claim_disconnected: Arc<AtomicBool>,
}

impl NonBlockingSocket<SocketAddr> for Spy {
    fn send_to(&mut self, msg: &ggrs::Message, addr: &SocketAddr) {
        let mut b = bincode::serialize(msg).unwrap();
        self.magic.store(u16::from_le_bytes([b[0], b[1]]) as u32 | 1 << 16, Ordering::Relaxed);
        if self.lie_about_last_frame && u32::from_le_bytes(b[2..6].try_into().unwrap()) == 2 {
            let n = u64::from_le_bytes(b[6..14].try_into().unwrap()) as usize;
            assert_eq!(n, 2);
            // Entry 1 is this side's own status (it is player 2).
            let e = 14 + 5;
            b[e] = self.claim_disconnected.load(Ordering::Relaxed) as u8;
            b[e + 1..e + 5].copy_from_slice(&(-1i32).to_le_bytes());
        }
        let mut p = vec![0x10];
        p.extend_from_slice(&b);
        let _ = self.raw.send_to(&p, addr);
        // The link judges what arrives by the frames it has sent: let it
        // see this message too, sent where nothing listens.
        self.link.send_to(msg, &self.nowhere);
    }

    fn receive_all_messages(&mut self) -> Vec<(SocketAddr, ggrs::Message)> {
        self.link.receive_all_messages()
    }
}

struct Side<S: NonBlockingSocket<SocketAddr>> {
    sess: P2PSession<Cfg>,
    me: usize,
    state: u64,
    frames: u32,
    _s: std::marker::PhantomData<S>,
}

impl<S: NonBlockingSocket<SocketAddr>> Side<S> {
    fn step(&mut self) {
        self.sess.poll_remote_clients();
        for _ in self.sess.events() {}
        if self.sess.current_state() != SessionState::Running {
            return;
        }
        let f = self.sess.current_frame();
        self.sess.add_local_input(self.me, (f as u8).wrapping_mul(31) ^ self.me as u8).unwrap();
        match self.sess.advance_frame() {
            Ok(reqs) => {
                for r in reqs {
                    match r {
                        GgrsRequest::SaveGameState { cell, frame } => cell.save(frame, Some(self.state), Some(self.state as u128)),
                        GgrsRequest::LoadGameState { cell, .. } => self.state = cell.load().unwrap(),
                        GgrsRequest::AdvanceFrame { inputs } => {
                            self.state = self.state.wrapping_mul(0x100_0000_01B3) ^ inputs[0].0 as u64 ^ (inputs[1].0 as u64) << 8;
                            self.frames += 1;
                        }
                    }
                }
            }
            Err(GgrsError::PredictionThreshold) => {}
            Err(e) => panic!("player {}: {e}", self.me + 1),
        }
    }
}

fn hello(key: u32) -> Hello {
    Hello { protocol: PROTOCOL, build: "hostile".into(), rom: [9; 32], key, name: String::new() }
}

fn connect() -> (Link, Link) {
    let hs = bind_any().unwrap();
    let port = hs.local_addr().unwrap().port();
    let key = random_key();
    let mut h = host(hs, hello(key));
    let at = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
    let mut j = join(bind_any().unwrap(), &JoinCode { public: at, lan: at, key }, hello(0));
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let (a, b) = (h.poll(), j.poll());
        if a == Status::Connected && b == Status::Connected {
            break;
        }
        assert!(Instant::now() < end, "handshake: {a:?} {b:?}");
        std::thread::sleep(Duration::from_millis(2));
    }
    (h.into_link().unwrap(), j.into_link().unwrap())
}

fn session<S: NonBlockingSocket<SocketAddr> + 'static>(socket: S, peer: SocketAddr, me: usize) -> Side<S> {
    let mut b = SessionBuilder::<Cfg>::new()
        .with_num_players(2)
        .unwrap()
        .with_input_delay(2)
        .with_max_prediction_window(8)
        .with_desync_detection_mode(ggrs::DesyncDetection::On { interval: 30 });
    for p in 0..2 {
        let kind = if p == me { PlayerType::Local } else { PlayerType::Remote(peer) };
        b = b.add_player(kind, p).unwrap();
    }
    Side { sess: b.start_p2p_session(socket).unwrap(), me, state: 0, frames: 0, _s: Default::default() }
}

/// The honest host (A), the hostile joiner (B), a socket that sends from
/// B's address, A's address, and B's magic number once known.
struct Match {
    a: Side<Link>,
    b: Side<Spy>,
    from_b: UdpSocket,
    to_a: SocketAddr,
    magic: Arc<AtomicU32>,
    claim: Arc<AtomicBool>,
}

fn start(lie: bool) -> Match {
    let (la, lb) = connect();
    let to_a = SocketAddr::from((Ipv4Addr::LOCALHOST, la.local_addr().unwrap().port()));
    let (pa, pb) = (la.peer(), lb.peer());
    let from_b = lb.bye_handle().unwrap().into_socket();
    let raw = lb.bye_handle().unwrap().into_socket();
    let magic = Arc::new(AtomicU32::new(0));
    let claim = Arc::new(AtomicBool::new(false));
    let nowhere = UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let spy = Spy { link: lb, raw, nowhere, magic: magic.clone(), lie_about_last_frame: lie, claim_disconnected: claim.clone() };
    Match { a: session(la, pa, 0), b: session(spy, pb, 1), from_b, to_a, magic, claim }
}

impl Match {
    fn run(&mut self, steps: u32) {
        for _ in 0..steps {
            self.a.step();
            self.b.step();
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Runs until A has advanced `frames` frames.
    fn run_to(&mut self, frames: u32) {
        let end = Instant::now() + Duration::from_secs(20);
        while self.a.frames < frames {
            assert!(Instant::now() < end, "stuck at {} frames", self.a.frames);
            self.run(1);
        }
    }

    fn magic(&self) -> u16 {
        let m = self.magic.load(Ordering::Relaxed);
        assert!(m >> 16 == 1, "no magic seen yet");
        m as u16
    }

    fn send(&self, packet: &[u8]) {
        self.from_b.send_to(packet, self.to_a).unwrap();
    }
}

// ------------------------------------------------- GGRS messages by hand

/// A `ggrs::Message` as bincode 1 (fixed-width little-endian) writes it,
/// behind the link's GGRS tag.
fn message(magic: u16, variant: u32, body: &[u8]) -> Vec<u8> {
    let mut b = vec![0x10];
    b.extend_from_slice(&magic.to_le_bytes());
    b.extend_from_slice(&variant.to_le_bytes());
    b.extend_from_slice(body);
    b
}

fn input(magic: u16, statuses: &[(bool, i32)], disconnect: bool, start: i32, ack: i32, bytes: &[u8]) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(&(statuses.len() as u64).to_le_bytes());
    for &(d, f) in statuses {
        b.push(d as u8);
        b.extend_from_slice(&f.to_le_bytes());
    }
    b.push(disconnect as u8);
    b.extend_from_slice(&start.to_le_bytes());
    b.extend_from_slice(&ack.to_le_bytes());
    b.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
    b.extend_from_slice(bytes);
    message(magic, 2, &b)
}

fn varint(mut v: u64, out: &mut Vec<u8>) {
    while v > 127 {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

/// GGRS's input encoding for `n` one-byte inputs: each a 2-byte length and
/// the byte, delta-coded, then run-length coded as one literal run.
fn inputs_rle(n: usize) -> Vec<u8> {
    let mut raw = Vec::new();
    for i in 0..n {
        raw.extend_from_slice(&1u16.to_le_bytes());
        raw.push((i as u8) | 1);
    }
    let mut out = Vec::new();
    varint((raw.len() as u64) << 1, &mut out);
    out.extend_from_slice(&raw);
    out
}

const OK: [(bool, i32); 2] = [(false, -1), (false, -1)];

/// A start frame near A's newest input from B, so A decodes the packet
/// (it only decodes against an input it still has).
fn near(m: &Match) -> std::ops::RangeInclusive<i32> {
    let c = m.a.sess.confirmed_frame();
    c - 4..=c + 12
}

#[test]
fn honest_pair_runs() {
    let mut m = start(false);
    m.run_to(120);
    assert!(m.b.frames > 60);
}

/// A run-length varint that never ends: GGRS's decoder read past the end
/// of the packet (index out of range).
#[test]
fn unterminated_varint_in_inputs() {
    let mut m = start(false);
    m.run_to(60);
    let magic = m.magic();
    for s in near(&m) {
        m.send(&input(magic, &OK, false, s, -1, &[0x80]));
        m.send(&input(magic, &OK, false, s, -1, &[0xFF; 11]));
    }
    m.run(100);
    m.run_to(m.a.frames + 30);
}

/// A run of 2^60 zero bytes in five bytes: GGRS allocated it whole.
#[test]
fn run_length_bomb_in_inputs() {
    let mut m = start(false);
    m.run_to(60);
    let magic = m.magic();
    let mut bomb = Vec::new();
    varint(((1u64 << 60) << 2) | 1, &mut bomb);
    for s in near(&m) {
        m.send(&input(magic, &OK, false, s, -1, &bomb));
    }
    m.run(100);
    m.run_to(m.a.frames + 30);
}

/// 200 inputs at once, far beyond what the honest side has played: GGRS's
/// input queue (128 frames) overflowed its assert.
#[test]
fn inputs_far_ahead() {
    let mut m = start(false);
    m.run_to(60);
    let magic = m.magic();
    let rle = inputs_rle(200);
    for s in near(&m) {
        m.send(&input(magic, &OK, false, s, -1, &rle));
    }
    m.run(100);
}

/// A first input for frame i32::MAX: frame arithmetic overflowed (debug)
/// and the input queue filled a gap of two billion frames.
#[test]
fn input_at_the_end_of_time() {
    let mut m = start(false);
    // Before A has heard any input from B: any start frame is accepted.
    for _ in 0..200 {
        m.run(1);
        if m.magic.load(Ordering::Relaxed) >> 16 == 1 {
            break;
        }
    }
    let magic = m.magic();
    m.send(&input(magic, &OK, false, i32::MAX, -1, &inputs_rle(2)));
    m.send(&input(magic, &OK, false, 1000, -1, &inputs_rle(1)));
    m.run(100);
}

/// The other side reports its own last frame as -1 all along, then says
/// it disconnected: GGRS rolled back to frame 0, far outside its
/// prediction window, and failed its assert.
#[test]
fn disconnect_claimed_from_frame_zero() {
    let mut m = start(true);
    m.run_to(60);
    m.claim.store(true, Ordering::Relaxed);
    m.run(100);
}

/// Checksum reports for ever-older frames, which GGRS keeps every one of.
/// The link drops reports far from the frames being played.
#[test]
fn checksum_reports_far_from_now() {
    let mut m = start(false);
    m.run_to(60);
    let magic = m.magic();
    for f in [i32::MIN, -5, 1_000_000, i32::MAX] {
        let mut body = 7u128.to_le_bytes().to_vec();
        body.extend_from_slice(&f.to_le_bytes());
        m.send(&message(magic, 6, &body));
    }
    m.run(50);
    m.run_to(m.a.frames + 30);
}

/// Every message kind, with random bodies and random lengths, from the
/// other player's address: nothing may stop the honest side.
#[test]
fn random_ggrs_messages() {
    let mut m = start(false);
    m.run_to(40);
    let magic = m.magic();
    let mut rng = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        rng
    };
    let t = Instant::now();
    for round in 0..40 {
        for _ in 0..50 {
            let variant = (next() % 9) as u32;
            let len = (next() % 64) as usize;
            let mut body: Vec<u8> = (0..len).map(|_| next() as u8).collect();
            if variant == 2 && next() % 2 == 0 {
                // A well-formed Input with random frames and random RLE.
                let st: Vec<(bool, i32)> = (0..next() % 4).map(|_| (next() % 3 == 0, next() as i32 >> (next() % 32))).collect();
                let s = if next() % 2 == 0 { *near(&m).start() + (next() % 16) as i32 } else { next() as i32 };
                let p = input(magic, &st, next() % 5 == 0, s, next() as i32 >> 8, &body);
                m.send(&p);
                continue;
            }
            if next() % 4 == 0 {
                body = inputs_rle((next() % 40) as usize);
            }
            m.send(&message(if next() % 8 == 0 { next() as u16 } else { magic }, variant, &body));
        }
        m.run(2);
        if round % 10 == 9 {
            m.run(10);
        }
    }
    m.run(50);
    println!("{} packets in {:.2} s", 40 * 50, t.elapsed().as_secs_f32());
}
