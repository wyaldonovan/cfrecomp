//! The session's UDP link. One socket carries the handshake first and then
//! GGRS traffic. Every packet starts with a tag byte:
//!
//! | tag    | packet          | body                                          |
//! |--------|-----------------|-----------------------------------------------|
//! | `0x01` | Hello           | see below                                     |
//! | `0x02` | HelloAck        | same as Hello; `echo` is the Hello's `stamp`   |
//! | `0x03` | Bye             | session key (u32)                             |
//! | `0x04` | WrongSession    | nothing: "your key is not this session's"     |
//! | `0x10` | GGRS            | a `ggrs::Message` in bincode                  |
//!
//! Hello body, big-endian: protocol (u16), key (u32), stamp (u32, sender's
//! milliseconds), echo (u32), ROM hash (32 bytes), build length (u8), build
//! (UTF-8). Protocol and key stay at these offsets in every version, so a
//! newer game can still say "different version".
//!
//! Handshake: the joiner sends Hello to the code's public and LAN addresses
//! every 100 ms. The host answers each Hello with a HelloAck to whatever
//! address it came from (that is the hole punch), and starts sending its own
//! Hellos there. The joiner keeps the first host address that answers. A
//! side is connected once it has a HelloAck from the other, which also gives
//! the round-trip time. Late Hellos are still answered by [`Link`], so a lost
//! HelloAck is made up for.

use std::io::ErrorKind;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use crate::code::JoinCode;

/// Handshake and packet format version. Bump when either changes.
pub const PROTOCOL: u16 = 1;

const TAG_HELLO: u8 = 0x01;
const TAG_HELLO_ACK: u8 = 0x02;
const TAG_BYE: u8 = 0x03;
const TAG_WRONG_SESSION: u8 = 0x04;
const TAG_GGRS: u8 = 0x10;

const HELLO_FIXED: usize = 1 + 2 + 4 + 4 + 4 + 32 + 1;
const RECV_BUFFER: usize = 4096;
const RESEND: Duration = Duration::from_millis(100);
/// How long a handshake may take before giving up.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);
/// The host sends its own Hellos to at most this many joiner addresses.
const MAX_CANDIDATES: usize = 4;

const MSG_VERSION: &str = "The other player has a different version of the game";
const MSG_ROM: &str = "The other player has a different ROM";
const MSG_WRONG_SESSION: &str = "That code is for a different session";

/// What each side tells the other before playing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hello {
    /// Always [`PROTOCOL`] for this build.
    pub protocol: u16,
    /// The game's build version; both sides must match exactly. At most 255
    /// bytes are sent.
    pub build: String,
    /// A hash of the ROM; both sides must match.
    pub rom: [u8; 32],
    /// The session key from the join code.
    pub key: u32,
}

/// Where the handshake is, for the menu to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// Still trying; the text says what for.
    Waiting(String),
    /// Done: call [`Connecting::into_link`].
    Connected,
    /// Gave up; the text is for the player.
    Failed(String),
}

/// A Hello or HelloAck as read off the wire.
struct Wire {
    ack: bool,
    protocol: u16,
    key: u32,
    stamp: u32,
    echo: u32,
    rom: [u8; 32],
    build: Vec<u8>,
}

fn encode_hello(me: &Hello, ack: bool, stamp: u32, echo: u32) -> Vec<u8> {
    let build = me.build.as_bytes();
    let build = &build[..build.len().min(255)];
    let mut b = Vec::with_capacity(HELLO_FIXED + build.len());
    b.push(if ack { TAG_HELLO_ACK } else { TAG_HELLO });
    b.extend_from_slice(&me.protocol.to_be_bytes());
    b.extend_from_slice(&me.key.to_be_bytes());
    b.extend_from_slice(&stamp.to_be_bytes());
    b.extend_from_slice(&echo.to_be_bytes());
    b.extend_from_slice(&me.rom);
    b.push(build.len() as u8);
    b.extend_from_slice(build);
    b
}

/// Reads a Hello or HelloAck. A packet with a different protocol only needs
/// the protocol and key to be readable.
fn decode_hello(p: &[u8]) -> Option<Wire> {
    let ack = match *p.first()? {
        TAG_HELLO => false,
        TAG_HELLO_ACK => true,
        _ => return None,
    };
    if p.len() < 7 {
        return None;
    }
    let protocol = u16::from_be_bytes([p[1], p[2]]);
    let key = u32::from_be_bytes([p[3], p[4], p[5], p[6]]);
    let mut w = Wire {
        ack,
        protocol,
        key,
        stamp: 0,
        echo: 0,
        rom: [0; 32],
        build: Vec::new(),
    };
    if protocol != PROTOCOL {
        return Some(w);
    }
    if p.len() < HELLO_FIXED {
        return None;
    }
    w.stamp = u32::from_be_bytes([p[7], p[8], p[9], p[10]]);
    w.echo = u32::from_be_bytes([p[11], p[12], p[13], p[14]]);
    w.rom.copy_from_slice(&p[15..47]);
    let n = p[47] as usize;
    w.build = p.get(HELLO_FIXED..HELLO_FIXED + n)?.to_vec();
    Some(w)
}

/// Why `theirs` cannot play with `me`, if it cannot.
fn mismatch(me: &Hello, theirs: &Wire) -> Option<&'static str> {
    let my_build = me.build.as_bytes();
    let my_build = &my_build[..my_build.len().min(255)];
    if theirs.protocol != me.protocol || theirs.build != my_build {
        Some(MSG_VERSION)
    } else if theirs.rom != me.rom {
        Some(MSG_ROM)
    } else {
        None
    }
}

/// Reads one packet; `None` when nothing is waiting. Errors caused by an
/// earlier send to a closed port are skipped.
fn recv(socket: &UdpSocket, buf: &mut [u8]) -> Option<(usize, SocketAddr)> {
    loop {
        match socket.recv_from(buf) {
            Ok(r) => return Some(r),
            Err(e) if e.kind() == ErrorKind::ConnectionReset => continue,
            Err(_) => return None,
        }
    }
}

enum Role {
    Host,
    Join {
        targets: Vec<SocketAddr>,
        host_port: u16,
    },
}

/// A handshake in progress. Call [`poll`](Self::poll) once per frame.
pub struct Connecting {
    socket: UdpSocket,
    me: Hello,
    role: Role,
    start: Instant,
    /// When the 15 seconds started: at once for the joiner, at the first
    /// Hello from the joiner for the host (so the host can wait while the
    /// code is passed on).
    clock: Option<Instant>,
    timeout: Duration,
    /// The joiner's chosen host address, or the host's confirmed joiner.
    peer: Option<SocketAddr>,
    /// Host only: joiner addresses that sent a good Hello.
    candidates: Vec<SocketAddr>,
    ping: Option<u32>,
    next_send: Instant,
    connected: bool,
    failed: Option<String>,
    buf: Vec<u8>,
}

/// Starts hosting on `socket`; `me.key` is the session key put in the join
/// code. The host waits for a joiner as long as it is polled, then has 15
/// seconds to finish the handshake.
pub fn host(socket: UdpSocket, me: Hello) -> Connecting {
    Connecting::new(socket, me, Role::Host, None)
}

/// Starts joining the host named in `code`. `me.key` is replaced by the
/// code's key.
pub fn join(socket: UdpSocket, code: &JoinCode, mut me: Hello) -> Connecting {
    me.key = code.key;
    let mut targets = Vec::new();
    for a in [code.lan, code.public] {
        let a = SocketAddr::V4(a);
        if !a.ip().is_unspecified() && a.port() != 0 && !targets.contains(&a) {
            targets.push(a);
        }
    }
    let role = Role::Join {
        targets,
        host_port: code.lan.port(),
    };
    Connecting::new(socket, me, role, Some(Instant::now()))
}

impl Connecting {
    fn new(socket: UdpSocket, me: Hello, role: Role, clock: Option<Instant>) -> Connecting {
        let _ = socket.set_nonblocking(true);
        let now = Instant::now();
        Connecting {
            socket,
            me,
            role,
            start: now,
            clock,
            timeout: HANDSHAKE_TIMEOUT,
            peer: None,
            candidates: Vec::new(),
            ping: None,
            next_send: now,
            connected: false,
            failed: None,
            buf: vec![0; RECV_BUFFER],
        }
    }

    /// Changes the 15-second handshake timeout (for tests).
    pub fn with_timeout(mut self, timeout: Duration) -> Connecting {
        self.timeout = timeout;
        self
    }

    /// Reads what has arrived, sends what is due, and says where things
    /// stand. Never blocks.
    pub fn poll(&mut self) -> Status {
        let mut buf = std::mem::take(&mut self.buf);
        while let Some((n, src)) = recv(&self.socket, &mut buf) {
            self.handle(&buf[..n], src);
        }
        self.buf = buf;

        if let Some(msg) = &self.failed {
            return Status::Failed(msg.clone());
        }
        if self.connected {
            return Status::Connected;
        }
        let now = Instant::now();
        if let Some(clock) = self.clock {
            if now.duration_since(clock) >= self.timeout {
                let msg = format!(
                    "Could not reach the other player. If both of you are behind strict \
                     routers, one of you needs to forward UDP port {}.",
                    self.host_port()
                );
                self.failed = Some(msg.clone());
                return Status::Failed(msg);
            }
        }
        if now >= self.next_send {
            self.next_send = now + RESEND;
            let hello = encode_hello(&self.me, false, self.stamp(), 0);
            let to: Vec<SocketAddr> = match (&self.role, self.peer) {
                (Role::Join { .. }, Some(p)) => vec![p],
                (Role::Join { targets, .. }, None) => targets.clone(),
                (Role::Host, _) => self.candidates.clone(),
            };
            for a in to {
                let _ = self.socket.send_to(&hello, a);
            }
        }
        Status::Waiting(self.waiting_text().into())
    }

    fn waiting_text(&self) -> &'static str {
        match self.role {
            Role::Host if self.candidates.is_empty() => "Waiting for the other player to join",
            Role::Host => "Connecting to the other player",
            Role::Join { .. } => "Reaching the other player",
        }
    }

    fn host_port(&self) -> u16 {
        match &self.role {
            Role::Host => self.socket.local_addr().map(|a| a.port()).unwrap_or(0),
            Role::Join { host_port, .. } => *host_port,
        }
    }

    fn stamp(&self) -> u32 {
        self.start.elapsed().as_millis() as u32
    }

    fn handle(&mut self, p: &[u8], src: SocketAddr) {
        let is_host = matches!(self.role, Role::Host);
        let from_host_address = match &self.role {
            Role::Host => false,
            Role::Join { targets, .. } => targets.contains(&src) || self.peer == Some(src),
        };
        if p.first() == Some(&TAG_WRONG_SESSION) {
            if from_host_address && !self.connected && self.failed.is_none() {
                self.failed = Some(MSG_WRONG_SESSION.into());
            }
            return;
        }
        let Some(w) = decode_hello(p) else { return };

        if is_host {
            if w.key != self.me.key {
                // A stray, or an old code. Say so without giving anything away.
                if !w.ack {
                    let _ = self.socket.send_to(&[TAG_WRONG_SESSION], src);
                }
                return;
            }
        } else {
            if !from_host_address {
                return;
            }
            if w.key != self.me.key {
                if self.failed.is_none() && !self.connected {
                    self.failed = Some(MSG_WRONG_SESSION.into());
                }
                return;
            }
            if self.peer.is_some_and(|peer| peer != src) {
                return;
            }
        }

        // From here the packet is from the other player of this session.
        if let Some(why) = mismatch(&self.me, &w) {
            // Answer anyway so the other side learns the reason too.
            let ack = encode_hello(&self.me, true, self.stamp(), w.stamp);
            for _ in 0..3 {
                let _ = self.socket.send_to(&ack, src);
            }
            if self.failed.is_none() && !self.connected {
                self.failed = Some(why.into());
            }
            return;
        }
        if self.failed.is_some() {
            return;
        }

        if is_host {
            if self.clock.is_none() {
                self.clock = Some(Instant::now());
            }
            if !self.candidates.contains(&src) && self.candidates.len() < MAX_CANDIDATES {
                self.candidates.push(src);
                // Punch back at once rather than waiting for the next resend.
                self.next_send = Instant::now();
            }
        } else if self.peer.is_none() {
            self.peer = Some(src);
        }

        if !w.ack {
            let ack = encode_hello(&self.me, true, self.stamp(), w.stamp);
            let _ = self.socket.send_to(&ack, src);
        } else if !self.connected {
            let rtt = self.stamp().wrapping_sub(w.echo);
            self.ping = Some(self.ping.map_or(rtt, |p| p.min(rtt)));
            self.peer = Some(src);
            self.connected = true;
        }
    }

    /// Round-trip time measured during the handshake, once known.
    pub fn ping_ms(&self) -> Option<u32> {
        self.ping
    }

    /// The finished link, once [`poll`](Self::poll) has said `Connected`.
    pub fn into_link(self) -> Option<Link> {
        if !self.connected || self.failed.is_some() {
            return None;
        }
        Some(Link {
            peer: self.peer?,
            socket: self.socket,
            me: self.me,
            start: self.start,
            ping: self.ping,
            peer_left: Default::default(),
            buf: self.buf,
        })
    }
}

/// A connected session's socket, ready for GGRS. Pass it (or a wrapper) to
/// `SessionBuilder::start_p2p_session` with the remote player at
/// [`peer`](Self::peer).
pub struct Link {
    socket: UdpSocket,
    peer: SocketAddr,
    me: Hello,
    start: Instant,
    ping: Option<u32>,
    peer_left: std::sync::Arc<std::sync::atomic::AtomicBool>,
    buf: Vec<u8>,
}

/// Says Bye to the other player after the link has gone into a GGRS
/// session (a clone of the link's socket).
pub struct ByeHandle {
    socket: UdpSocket,
    peer: SocketAddr,
    key: u32,
}

impl ByeHandle {
    /// Tells the other player this one left (sent 3 times).
    pub fn say_bye(&self) {
        let mut b = vec![TAG_BYE];
        b.extend_from_slice(&self.key.to_be_bytes());
        for _ in 0..3 {
            let _ = self.socket.send_to(&b, self.peer);
        }
    }

    /// The session's socket, for a rematch on the same port (so the
    /// router's mapping, and the join code, still hold).
    pub fn into_socket(self) -> UdpSocket {
        self.socket
    }
}

impl Link {
    /// A handle that can say Bye once the link is inside a session.
    pub fn bye_handle(&self) -> std::io::Result<ByeHandle> {
        Ok(ByeHandle { socket: self.socket.try_clone()?, peer: self.peer, key: self.me.key })
    }

    /// Set when the other player says Bye; readable once the link is inside
    /// a session.
    pub fn left_flag(&self) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
        self.peer_left.clone()
    }

    /// The other player's address, as GGRS should know it.
    pub fn peer(&self) -> SocketAddr {
        self.peer
    }

    /// True once the other player has said Bye.
    pub fn peer_left(&self) -> bool {
        self.peer_left.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Tells the other player we are leaving. Sent a few times since UDP
    /// may drop one.
    pub fn say_bye(&mut self) {
        let mut b = vec![TAG_BYE];
        b.extend_from_slice(&self.me.key.to_be_bytes());
        for _ in 0..3 {
            let _ = self.socket.send_to(&b, self.peer);
        }
    }

    /// Round-trip time measured during the handshake.
    pub fn ping_ms(&self) -> Option<u32> {
        self.ping
    }

    /// The local address of the socket.
    pub fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.socket.local_addr()
    }
}

impl ggrs::NonBlockingSocket<SocketAddr> for Link {
    fn send_to(&mut self, msg: &ggrs::Message, addr: &SocketAddr) {
        let mut b = vec![TAG_GGRS];
        if bincode::serialize_into(&mut b, msg).is_ok() {
            let _ = self.socket.send_to(&b, addr);
        }
    }

    fn receive_all_messages(&mut self) -> Vec<(SocketAddr, ggrs::Message)> {
        let mut out = Vec::new();
        let mut buf = std::mem::take(&mut self.buf);
        while let Some((n, src)) = recv(&self.socket, &mut buf) {
            if src != self.peer {
                continue;
            }
            let p = &buf[..n];
            match p.first() {
                Some(&TAG_GGRS) => {
                    if let Ok(m) = bincode::deserialize(&p[1..]) {
                        out.push((src, m));
                    }
                }
                Some(&TAG_BYE) => {
                    if p.get(1..5) == Some(&self.me.key.to_be_bytes()[..]) {
                        self.peer_left.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                }
                Some(&TAG_HELLO) => {
                    // The other side missed our HelloAck; answer again.
                    if let Some(w) = decode_hello(p) {
                        if w.key == self.me.key {
                            let stamp = self.start.elapsed().as_millis() as u32;
                            let ack = encode_hello(&self.me, true, stamp, w.stamp);
                            let _ = self.socket.send_to(&ack, src);
                        }
                    }
                }
                _ => {}
            }
        }
        self.buf = buf;
        out
    }
}

/// A UDP socket on all interfaces, any free port, non-blocking.
pub fn bind_any() -> std::io::Result<UdpSocket> {
    let s = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    s.set_nonblocking(true)?;
    Ok(s)
}

/// The address the OS would use to reach the internet, for the join code's
/// LAN part. Nothing is sent.
pub fn lan_ipv4() -> Option<Ipv4Addr> {
    let s = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    s.connect((Ipv4Addr::new(8, 8, 8, 8), 80)).ok()?;
    match s.local_addr().ok()? {
        SocketAddr::V4(a) if !a.ip().is_unspecified() => Some(*a.ip()),
        _ => None,
    }
}

/// A fresh random session key.
pub fn random_key() -> u32 {
    let mut b = [0u8; 4];
    getrandom::getrandom(&mut b).expect("the OS random source failed");
    u32::from_be_bytes(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::SocketAddrV4;

    fn hello(key: u32) -> Hello {
        Hello {
            protocol: PROTOCOL,
            build: "test-build-1".into(),
            rom: [7; 32],
            key,
        }
    }

    fn port_of(s: &UdpSocket) -> u16 {
        s.local_addr().unwrap().port()
    }

    /// A loopback port nothing listens on.
    fn closed_port() -> u16 {
        let s = UdpSocket::bind("127.0.0.1:0").unwrap();
        port_of(&s)
    }

    fn code_for(host_port: u16, key: u32) -> JoinCode {
        JoinCode {
            // The "public" address goes nowhere, as from a router that
            // drops it; the LAN one is the host.
            public: SocketAddrV4::new(Ipv4Addr::LOCALHOST, closed_port()),
            lan: SocketAddrV4::new(Ipv4Addr::LOCALHOST, host_port),
            key,
        }
    }

    /// Polls both until neither is waiting, or `limit` passes.
    fn drive(a: &mut Connecting, b: &mut Connecting, limit: Duration) -> (Status, Status) {
        let end = Instant::now() + limit;
        loop {
            let (sa, sb) = (a.poll(), b.poll());
            let waiting = |s: &Status| matches!(s, Status::Waiting(_));
            if (!waiting(&sa) && !waiting(&sb)) || Instant::now() >= end {
                return (sa, sb);
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn hello_wire_round_trip() {
        let me = hello(0x1234_5678);
        let w = decode_hello(&encode_hello(&me, true, 99, 42)).unwrap();
        assert!(w.ack);
        assert_eq!(
            (w.protocol, w.key, w.stamp, w.echo),
            (PROTOCOL, 0x1234_5678, 99, 42)
        );
        assert_eq!(w.rom, me.rom);
        assert_eq!(w.build, me.build.as_bytes());
        assert!(mismatch(&me, &w).is_none());
    }

    #[test]
    fn host_and_join_connect() {
        let hs = bind_any().unwrap();
        let hp = port_of(&hs);
        let key = random_key();
        let mut h = host(hs, hello(key));
        let js = bind_any().unwrap();
        let jp = port_of(&js);
        assert_eq!(
            h.poll(),
            Status::Waiting("Waiting for the other player to join".into())
        );
        let mut j = join(js, &code_for(hp, key), hello(0));
        let (sh, sj) = drive(&mut h, &mut j, Duration::from_secs(5));
        assert_eq!((sh, sj), (Status::Connected, Status::Connected));
        assert!(h.ping_ms().is_some() && j.ping_ms().is_some());
        assert!(j.ping_ms().unwrap() < 1000);
        let hl = h.into_link().unwrap();
        let jl = j.into_link().unwrap();
        assert_eq!(jl.peer(), SocketAddr::from((Ipv4Addr::LOCALHOST, hp)));
        assert_eq!(hl.peer().port(), jp);
        assert!(hl.ping_ms().is_some());
    }

    #[test]
    fn rom_mismatch_fails_both() {
        let hs = bind_any().unwrap();
        let hp = port_of(&hs);
        let mut h = host(hs, hello(5));
        let mut other = hello(5);
        other.rom[0] ^= 1;
        let mut j = join(bind_any().unwrap(), &code_for(hp, 5), other);
        let (sh, sj) = drive(&mut h, &mut j, Duration::from_secs(5));
        let want = Status::Failed("The other player has a different ROM".into());
        assert_eq!((sh, sj), (want.clone(), want));
        assert!(h.into_link().is_none());
    }

    #[test]
    fn build_mismatch_fails_both() {
        let hs = bind_any().unwrap();
        let hp = port_of(&hs);
        let mut h = host(hs, hello(5));
        let mut other = hello(5);
        other.build = "test-build-2".into();
        let mut j = join(bind_any().unwrap(), &code_for(hp, 5), other);
        let (sh, sj) = drive(&mut h, &mut j, Duration::from_secs(5));
        let want = Status::Failed("The other player has a different version of the game".into());
        assert_eq!((sh, sj), (want.clone(), want));
    }

    #[test]
    fn protocol_mismatch_fails_both() {
        let hs = bind_any().unwrap();
        let hp = port_of(&hs);
        let mut h = host(hs, hello(5));
        let mut other = hello(5);
        other.protocol = PROTOCOL + 1;
        let mut j = join(bind_any().unwrap(), &code_for(hp, 5), other);
        let (sh, sj) = drive(&mut h, &mut j, Duration::from_secs(5));
        let want = Status::Failed("The other player has a different version of the game".into());
        assert_eq!((sh, sj), (want.clone(), want));
    }

    #[test]
    fn wrong_key_fails_the_joiner_only() {
        let hs = bind_any().unwrap();
        let hp = port_of(&hs);
        let mut h = host(hs, hello(5));
        let mut j = join(bind_any().unwrap(), &code_for(hp, 6), hello(0));
        let end = Instant::now() + Duration::from_secs(5);
        let sj = loop {
            h.poll();
            let s = j.poll();
            if !matches!(s, Status::Waiting(_)) || Instant::now() >= end {
                break s;
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        assert_eq!(
            sj,
            Status::Failed("That code is for a different session".into())
        );
        assert_eq!(
            h.poll(),
            Status::Waiting("Waiting for the other player to join".into())
        );
    }

    #[test]
    fn timeout_names_the_port() {
        let code = JoinCode {
            public: SocketAddrV4::new(Ipv4Addr::LOCALHOST, closed_port()),
            lan: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 50123),
            key: 1,
        };
        let mut j =
            join(bind_any().unwrap(), &code, hello(0)).with_timeout(Duration::from_millis(300));
        let end = Instant::now() + Duration::from_secs(5);
        let s = loop {
            let s = j.poll();
            if !matches!(s, Status::Waiting(_)) || Instant::now() >= end {
                break s;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        match s {
            Status::Failed(m) => {
                assert!(m.starts_with("Could not reach the other player."), "{m}");
                assert!(m.contains("forward UDP port 50123"), "{m}");
            }
            s => panic!("{s:?}"),
        }
    }

    fn connected_pair() -> (Link, Link) {
        let hs = bind_any().unwrap();
        let hp = port_of(&hs);
        let mut h = host(hs, hello(9));
        let mut j = join(bind_any().unwrap(), &code_for(hp, 9), hello(0));
        let (sh, sj) = drive(&mut h, &mut j, Duration::from_secs(5));
        assert_eq!((sh, sj), (Status::Connected, Status::Connected));
        (h.into_link().unwrap(), j.into_link().unwrap())
    }

    #[test]
    fn bye_is_noticed() {
        use ggrs::NonBlockingSocket;
        let (mut hl, mut jl) = connected_pair();
        assert!(!hl.peer_left());
        jl.say_bye();
        let end = Instant::now() + Duration::from_secs(2);
        while !hl.peer_left() && Instant::now() < end {
            hl.receive_all_messages();
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(hl.peer_left());
        assert!(!jl.peer_left());
    }

    /// Once the links are inside GGRS sessions, the game still says Bye
    /// through a handle and sees the other side leave through a flag.
    #[test]
    fn bye_and_leaving_work_after_handover() {
        use ggrs::NonBlockingSocket;
        let (mut hl, jl) = connected_pair();
        let left = hl.left_flag();
        let bye = jl.bye_handle().unwrap();
        drop(jl);
        assert!(!left.load(std::sync::atomic::Ordering::Relaxed));
        bye.say_bye();
        let end = Instant::now() + Duration::from_secs(2);
        while !left.load(std::sync::atomic::Ordering::Relaxed) && Instant::now() < end {
            hl.receive_all_messages();
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(left.load(std::sync::atomic::Ordering::Relaxed));
    }

    #[test]
    fn bye_from_a_stranger_is_ignored() {
        use ggrs::NonBlockingSocket;
        let (mut hl, _jl) = connected_pair();
        let stranger = UdpSocket::bind("127.0.0.1:0").unwrap();
        let mut b = vec![TAG_BYE];
        b.extend_from_slice(&9u32.to_be_bytes());
        stranger
            .send_to(&b, ("127.0.0.1", hl.local_addr().unwrap().port()))
            .unwrap();
        std::thread::sleep(Duration::from_millis(50));
        assert!(hl.receive_all_messages().is_empty());
        assert!(!hl.peer_left());
    }

    #[test]
    fn link_answers_a_late_hello() {
        use ggrs::NonBlockingSocket;
        let (mut hl, jl) = connected_pair();
        // Pretend the joiner missed the HelloAck and says Hello again.
        let js = jl.socket.try_clone().unwrap();
        let to = ("127.0.0.1", hl.local_addr().unwrap().port());
        js.send_to(&encode_hello(&hello(9), false, 1234, 0), to)
            .unwrap();
        let mut seen = false;
        let end = Instant::now() + Duration::from_secs(2);
        let mut buf = [0u8; 512];
        while !seen && Instant::now() < end {
            hl.receive_all_messages();
            while let Some((n, _)) = recv(&js, &mut buf) {
                if let Some(w) = decode_hello(&buf[..n]) {
                    seen |= w.ack && w.echo == 1234;
                }
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(seen);
    }

    #[test]
    fn lan_ipv4_is_not_loopback() {
        // May be None on a machine with no network; never loopback.
        if let Some(ip) = lan_ipv4() {
            assert!(!ip.is_loopback() && !ip.is_unspecified(), "{ip}");
        }
    }
}
