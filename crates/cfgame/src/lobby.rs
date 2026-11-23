//! The online menu's state: hosting (mapping a port on the router or
//! learning the public address, then waiting with a join code), joining
//! (with a reply code for the host when routers need it), playing, and the
//! end of a session with its rematch. The window drives it once per frame
//! and draws its `View`; the session itself is run by the window (it needs
//! the machine).

use crate::online::{End, Role, Session};
use netplay::{Connecting, Hello, JoinCode, Mapping, Status};
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

/// A host ready to wait: its socket, the join code for it, a note for the
/// player (e.g. that only the same network will work), and the router's
/// port mapping if one was made.
pub struct Hosted {
    pub socket: UdpSocket,
    pub code: JoinCode,
    pub note: Option<String>,
    pub mapping: Option<Mapping>,
}

/// A joiner ready to connect: its socket, and the reply code the host can
/// paste when the routers need both sides to send (none if this machine's
/// public address could not be learned).
pub struct Joiner {
    pub socket: UdpSocket,
    pub reply: Option<JoinCode>,
}

/// How often the router's mapping is kept alive while waiting.
const KEEPALIVE: Duration = Duration::from_secs(15);

/// How to start the same session again after it ended.
enum Again {
    Host { socket: UdpSocket, code: JoinCode },
    Join { socket: UdpSocket, code: JoinCode },
}

impl Again {
    fn socket(&self) -> &UdpSocket {
        match self {
            Again::Host { socket, .. } | Again::Join { socket, .. } => socket,
        }
    }
}

enum State {
    Off,
    Preparing(Receiver<Result<Hosted, String>>),
    Hosting { conn: Connecting, code: JoinCode, note: Option<String>, status: String },
    PreparingJoin { rx: Receiver<Result<Joiner, String>>, code: JoinCode },
    Joining { conn: Connecting, code: JoinCode, status: String, reply: Option<JoinCode> },
    Playing { session: Box<Session>, code: JoinCode },
    Ended { end: End, again: Option<Again> },
    Failed(String),
}

/// What the Online page shows.
#[derive(Debug, Clone, PartialEq)]
pub enum View {
    Off,
    /// Finding this machine's public address (hosting or joining).
    Preparing,
    Hosting { code: String, note: Option<String>, status: String },
    /// `reply`: the code the host can paste if the connection does not come.
    Joining { status: String, reply: Option<String> },
    Playing { role: Role, ping: Option<u32> },
    Ended { message: String, can_rematch: bool },
    Failed { message: String },
}

pub struct Lobby {
    state: State,
    hello: Hello,
    /// Input delay in frames, or `None` to choose it from the ping.
    input_delay: Option<usize>,
    report_dir: PathBuf,
    /// The router's port mapping, kept for rematches until shutdown.
    mapping: Option<Mapping>,
    last_keepalive: Instant,
}

/// This machine's address on the local network, with `port`.
fn lan(port: u16) -> SocketAddrV4 {
    SocketAddrV4::new(netplay::lan_ipv4().unwrap_or(Ipv4Addr::LOCALHOST), port)
}

/// A port mapped on the router if it allows (then nobody's router needs
/// anything else), else the public address learned over STUN, else the LAN
/// address with a note.
fn prepare_host() -> Result<Hosted, String> {
    let socket = netplay::bind_any().map_err(|e| format!("Could not open a network port: {e}"))?;
    let port = socket.local_addr().map_err(|e| e.to_string())?.port();
    let lan = lan(port);
    let key = netplay::random_key();
    if let Ok(m) = netplay::map_udp(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port), 3600, Duration::from_secs(3)) {
        let code = JoinCode { public: m.external, lan, key };
        return Ok(Hosted { socket, code, note: None, mapping: Some(m) });
    }
    match netplay::public_addr(&socket, netplay::STUN_SERVERS, Duration::from_secs(2)) {
        Ok(public) => Ok(Hosted { socket, code: JoinCode { public, lan, key }, note: None, mapping: None }),
        Err(_) if !lan.ip().is_loopback() => Ok(Hosted {
            socket,
            code: JoinCode { public: lan, lan, key },
            note: Some("Your public address could not be found, so this code only works for a player on your own network.".into()),
            mapping: None,
        }),
        Err(_) => Err("This computer does not seem to be connected to a network.".into()),
    }
}

/// The joiner's socket and its reply code (its public address over STUN).
fn prepare_join(key: u32) -> Result<Joiner, String> {
    let socket = netplay::bind_any().map_err(|e| format!("Could not open a network port: {e}"))?;
    let port = socket.local_addr().map_err(|e| e.to_string())?.port();
    let reply = netplay::public_addr(&socket, netplay::STUN_SERVERS, Duration::from_secs(2))
        .ok()
        .map(|public| JoinCode { public, lan: lan(port), key });
    Ok(Joiner { socket, reply })
}

impl Lobby {
    /// `hello` is this game's build and ROM (its key is set per session);
    /// `input_delay` in frames, `None` to choose it from the ping.
    pub fn new(hello: Hello, input_delay: Option<usize>, report_dir: PathBuf) -> Lobby {
        Lobby { state: State::Off, hello, input_delay, report_dir, mapping: None, last_keepalive: Instant::now() }
    }

    /// The ROM this game runs (checked against the other player's).
    pub fn set_rom(&mut self, rom: [u8; 32]) {
        self.hello.rom = rom;
    }

    pub fn set_input_delay(&mut self, frames: Option<usize>) {
        self.input_delay = frames;
    }

    /// Starts hosting: maps a port or finds the public address in the
    /// background, then shows a join code and waits.
    pub fn host(&mut self) {
        self.host_with(prepare_host);
    }

    /// `host`, with a chosen way to get the socket and code (tests use
    /// loopback).
    pub fn host_with(&mut self, prepare: impl FnOnce() -> Result<Hosted, String> + Send + 'static) {
        self.cancel();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(prepare());
        });
        self.state = State::Preparing(rx);
    }

    /// Joins with a pasted code; a code that cannot be read is refused at
    /// once with the reason.
    pub fn join(&mut self, text: &str) -> Result<(), String> {
        self.join_with(text, prepare_join)
    }

    /// `join`, with a chosen way to get the socket and reply code.
    pub fn join_with(&mut self, text: &str, prepare: impl FnOnce(u32) -> Result<Joiner, String> + Send + 'static) -> Result<(), String> {
        let code = JoinCode::decode(text).map_err(|e| e.to_string())?;
        self.cancel();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(prepare(code.key));
        });
        self.state = State::PreparingJoin { rx, code };
        Ok(())
    }

    /// The host pastes the joiner's reply code: both sides then send to each
    /// other at once, which gets through most routers.
    pub fn add_reply(&mut self, text: &str) -> Result<(), String> {
        let reply = JoinCode::decode(text).map_err(|e| e.to_string())?;
        match &mut self.state {
            State::Hosting { conn, .. } => conn.add_candidates(&reply),
            _ => Err("A reply code is for the host, while waiting for the other player.".into()),
        }
    }

    fn start_join(&mut self, socket: UdpSocket, code: JoinCode, reply: Option<JoinCode>, patient: bool) {
        let mut conn = netplay::join(socket, &code, self.hello.clone());
        if patient {
            conn = conn.patient();
        }
        let status = if patient { "Waiting for the host to press Rematch..." } else { "Connecting to the host..." };
        self.state = State::Joining { conn, code, status: status.into(), reply };
    }

    fn start_host(&mut self, socket: UdpSocket, code: JoinCode, note: Option<String>) {
        let mut hello = self.hello.clone();
        hello.key = code.key;
        let conn = netplay::host(socket, hello);
        self.state = State::Hosting { conn, code, note, status: "Waiting for the other player to join...".into() };
    }

    /// Moves the connection along. Returns this machine's role when a
    /// session has just started (the game must then restart from power-on).
    pub fn poll(&mut self) -> Option<Role> {
        self.keep_alive();
        let state = std::mem::replace(&mut self.state, State::Off);
        let (next, started) = match state {
            State::Preparing(rx) => match rx.try_recv() {
                Ok(Ok(h)) => {
                    if h.mapping.is_some() {
                        self.mapping = h.mapping;
                    }
                    self.start_host(h.socket, h.code, h.note);
                    return None;
                }
                Ok(Err(e)) => (State::Failed(e), None),
                Err(std::sync::mpsc::TryRecvError::Empty) => (State::Preparing(rx), None),
                Err(_) => (State::Failed("Hosting stopped unexpectedly.".into()), None),
            },
            State::PreparingJoin { rx, code } => match rx.try_recv() {
                Ok(Ok(j)) => {
                    self.start_join(j.socket, code, j.reply, false);
                    return None;
                }
                Ok(Err(e)) => (State::Failed(e), None),
                Err(std::sync::mpsc::TryRecvError::Empty) => (State::PreparingJoin { rx, code }, None),
                Err(_) => (State::Failed("Joining stopped unexpectedly.".into()), None),
            },
            State::Hosting { mut conn, code, note, .. } => match conn.poll() {
                Status::Connected => self.begin(conn, code, Role::Host),
                Status::Failed(e) => (State::Failed(e), None),
                Status::Waiting(w) => (State::Hosting { conn, code, note, status: w }, None),
            },
            State::Joining { mut conn, code, reply, status } => match conn.poll() {
                Status::Connected => self.begin(conn, code, Role::Join),
                Status::Failed(e) => (State::Failed(e), None),
                Status::Waiting(w) => {
                    // A patient rematch keeps its own words.
                    let status = if status.starts_with("Waiting for the host") { status } else { w };
                    (State::Joining { conn, code, status, reply }, None)
                }
            },
            other => (other, None),
        };
        self.state = next;
        started
    }

    /// Keeps the router's mapping open while waiting (it lapses after a
    /// minute or two of silence).
    fn keep_alive(&mut self) {
        if self.last_keepalive.elapsed() < KEEPALIVE {
            return;
        }
        self.last_keepalive = Instant::now();
        match &self.state {
            State::Hosting { conn, .. } => netplay::keepalive(conn.socket()),
            State::Ended { again: Some(a), .. } => netplay::keepalive(a.socket()),
            _ => {}
        }
    }

    fn begin(&self, conn: Connecting, code: JoinCode, role: Role) -> (State, Option<Role>) {
        let delay = self.input_delay.unwrap_or_else(|| crate::online::auto_delay(conn.ping_ms()));
        let Some(link) = conn.into_link() else {
            return (State::Failed("The connection was lost while starting.".into()), None);
        };
        match Session::from_link(link, role, delay, self.report_dir.clone()) {
            Ok(s) => (State::Playing { session: Box::new(s), code }, Some(role)),
            Err(e) => (State::Failed(format!("Could not start the match: {e}")), None),
        }
    }

    /// The running session, if any.
    pub fn session(&mut self) -> Option<&mut Session> {
        match &mut self.state {
            State::Playing { session, .. } => Some(session),
            _ => None,
        }
    }

    pub fn playing(&self) -> bool {
        matches!(self.state, State::Playing { .. })
    }

    /// Ends the session (a `Quit` tells the other player), keeping what a
    /// rematch needs.
    pub fn end(&mut self, end: End) {
        let state = std::mem::replace(&mut self.state, State::Off);
        self.state = match state {
            State::Playing { mut session, code } => {
                if end == End::Quit {
                    session.leave();
                }
                let role = session.role();
                let again = session.into_socket().map(|socket| match role {
                    Role::Host => Again::Host { socket, code },
                    Role::Join => Again::Join { socket, code },
                });
                State::Ended { end, again }
            }
            other => other,
        };
    }

    /// The same two players again: the host waits on the same code, the
    /// joiner joins it and waits however long the host takes to press
    /// Rematch too.
    pub fn rematch(&mut self) {
        let state = std::mem::replace(&mut self.state, State::Off);
        match state {
            State::Ended { again: Some(Again::Host { socket, code }), .. } => self.start_host(socket, code, None),
            State::Ended { again: Some(Again::Join { socket, code }), .. } => self.start_join(socket, code, None, true),
            other => self.state = other,
        }
    }

    /// Leaves from the menu: a running session ends (telling the other
    /// player) with Rematch still offered; anything else goes offline.
    pub fn leave(&mut self) {
        if self.playing() {
            self.end(End::Quit);
        } else {
            self.cancel();
        }
    }

    /// Back to offline from anything (a running session is left, telling
    /// the other player).
    pub fn cancel(&mut self) {
        if self.playing() {
            self.end(End::Quit);
        }
        self.state = State::Off;
    }

    /// On quitting: leaves, and takes the port mapping off the router.
    pub fn shutdown(&mut self) {
        self.cancel();
        if let Some(m) = self.mapping.take() {
            m.remove();
        }
    }

    pub fn view(&self) -> View {
        match &self.state {
            State::Off => View::Off,
            State::Preparing(_) | State::PreparingJoin { .. } => View::Preparing,
            State::Hosting { code, note, status, .. } => View::Hosting { code: code.encode(), note: note.clone(), status: status.clone() },
            State::Joining { status, reply, .. } => View::Joining { status: status.clone(), reply: reply.map(|r| r.encode()) },
            State::Playing { session, .. } => View::Playing { role: session.role(), ping: session.ping_ms() },
            State::Ended { end, again } => View::Ended { message: end.message(), can_rematch: again.is_some() },
            State::Failed(m) => View::Failed { message: m.clone() },
        }
    }
}
