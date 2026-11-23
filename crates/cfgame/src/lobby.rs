//! The online menu's state: hosting (learning the public address, then
//! waiting with a join code), joining, playing, and the end of a session
//! with its rematch. The window drives it once per frame and draws its
//! `View`; the session itself is run by the window (it needs the machine).

use crate::online::{End, Role, Session};
use netplay::{Connecting, Hello, JoinCode, Status};
use std::net::UdpSocket;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};

/// What hosting needs before it can wait: a socket, the join code for it,
/// and a note for the player (e.g. that only the same network will work).
type Prepared = Result<(UdpSocket, JoinCode, Option<String>), String>;

/// How to start the same session again after it ended.
enum Again {
    Host { socket: UdpSocket, code: JoinCode },
    Join { socket: UdpSocket, code: JoinCode },
}

enum State {
    Off,
    Preparing(Receiver<Prepared>),
    Hosting { conn: Connecting, code: JoinCode, note: Option<String>, status: String },
    Joining { conn: Connecting, code: JoinCode, status: String },
    Playing { session: Box<Session>, code: JoinCode },
    Ended { end: End, again: Option<Again> },
    Failed(String),
}

/// What the Online page shows.
#[derive(Debug, Clone, PartialEq)]
pub enum View {
    Off,
    /// Finding this machine's public address.
    Preparing,
    Hosting { code: String, note: Option<String>, status: String },
    Joining { status: String },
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
}

/// The public address learned over STUN, or the LAN one with a note when
/// that fails.
fn prepare_host() -> Prepared {
    let socket = netplay::bind_any().map_err(|e| format!("Could not open a network port: {e}"))?;
    let port = socket.local_addr().map_err(|e| e.to_string())?.port();
    let lan = std::net::SocketAddrV4::new(netplay::lan_ipv4().unwrap_or(std::net::Ipv4Addr::LOCALHOST), port);
    let key = netplay::random_key();
    match netplay::public_addr(&socket, netplay::STUN_SERVERS, std::time::Duration::from_secs(2)) {
        Ok(public) => Ok((socket, JoinCode { public, lan, key }, None)),
        Err(_) if !lan.ip().is_loopback() => Ok((
            socket,
            JoinCode { public: lan, lan, key },
            Some("Your public address could not be found, so this code only works for a player on your own network.".into()),
        )),
        Err(_) => Err("This computer does not seem to be connected to a network.".into()),
    }
}

impl Lobby {
    /// `hello` is this game's build and ROM (its key is set per session);
    /// `input_delay` in frames, `None` to choose it from the ping.
    pub fn new(hello: Hello, input_delay: Option<usize>, report_dir: PathBuf) -> Lobby {
        Lobby { state: State::Off, hello, input_delay, report_dir }
    }

    /// The ROM this game runs (checked against the other player's).
    pub fn set_rom(&mut self, rom: [u8; 32]) {
        self.hello.rom = rom;
    }

    pub fn set_input_delay(&mut self, frames: Option<usize>) {
        self.input_delay = frames;
    }

    /// Starts hosting: finds the public address in the background, then
    /// shows a join code and waits.
    pub fn host(&mut self) {
        self.host_with(prepare_host);
    }

    /// `host`, with a chosen way to get the socket and code (tests use
    /// loopback).
    pub fn host_with(&mut self, prepare: impl FnOnce() -> Prepared + Send + 'static) {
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
        let code = JoinCode::decode(text).map_err(|e| e.to_string())?;
        let socket = netplay::bind_any().map_err(|e| format!("Could not open a network port: {e}"))?;
        self.cancel();
        self.start_join(socket, code);
        Ok(())
    }

    fn start_join(&mut self, socket: UdpSocket, code: JoinCode) {
        let conn = netplay::join(socket, &code, self.hello.clone());
        self.state = State::Joining { conn, code, status: "Connecting to the host...".into() };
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
        let state = std::mem::replace(&mut self.state, State::Off);
        let (next, started) = match state {
            State::Preparing(rx) => match rx.try_recv() {
                Ok(Ok((socket, code, note))) => {
                    self.start_host(socket, code, note);
                    return None;
                }
                Ok(Err(e)) => (State::Failed(e), None),
                Err(std::sync::mpsc::TryRecvError::Empty) => (State::Preparing(rx), None),
                Err(_) => (State::Failed("Hosting stopped unexpectedly.".into()), None),
            },
            State::Hosting { mut conn, code, note, .. } => match conn.poll() {
                Status::Connected => self.begin(conn, code, Role::Host),
                Status::Failed(e) => (State::Failed(e), None),
                Status::Waiting(w) => (State::Hosting { conn, code, note, status: w }, None),
            },
            State::Joining { mut conn, code, .. } => match conn.poll() {
                Status::Connected => self.begin(conn, code, Role::Join),
                Status::Failed(e) => (State::Failed(e), None),
                Status::Waiting(w) => (State::Joining { conn, code, status: w }, None),
            },
            other => (other, None),
        };
        self.state = next;
        started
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
    /// joiner joins it.
    pub fn rematch(&mut self) {
        let state = std::mem::replace(&mut self.state, State::Off);
        match state {
            State::Ended { again: Some(Again::Host { socket, code }), .. } => self.start_host(socket, code, None),
            State::Ended { again: Some(Again::Join { socket, code }), .. } => self.start_join(socket, code),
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

    pub fn view(&self) -> View {
        match &self.state {
            State::Off => View::Off,
            State::Preparing(_) => View::Preparing,
            State::Hosting { code, note, status, .. } => View::Hosting { code: code.encode(), note: note.clone(), status: status.clone() },
            State::Joining { status, .. } => View::Joining { status: status.clone() },
            State::Playing { session, .. } => View::Playing { role: session.role(), ping: session.ping_ms() },
            State::Ended { end, again } => View::Ended { message: end.message(), can_rematch: again.is_some() },
            State::Failed(m) => View::Failed { message: m.clone() },
        }
    }
}
