//! The online menu's state: hosting (mapping a port on the router or
//! learning the public address, then waiting with a join code), joining
//! (with a reply code for the host when routers need it), playing, and the
//! end of a session with its rematch. The window drives it once per frame
//! and draws its `View`; the session itself is run by the window (it needs
//! the machine).

use crate::online::{End, Role, Session};
use netplay::nostr::{LobbyNet, Note, Player, Signal, Status as Presence};
use netplay::{Connecting, Hello, JoinCode, Mapping, Status};
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

type HostPrep = Arc<dyn Fn() -> Result<Hosted, String> + Send + Sync>;
type JoinPrep = Arc<dyn Fn(u32) -> Result<Joiner, String> + Send + Sync>;

/// A challenge answered within this many seconds (the lobby protocol's).
const CHALLENGE_SECS: u64 = netplay::nostr::lobby::CHALLENGE_TIMEOUT;

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// A challenge from the Players list being answered and connected: the
/// challenger hosts (player 1), the challenged joins (player 2).
struct Challenge {
    id: String,
    peer: Player,
    role: Role,
    /// When it was sent or accepted (Unix seconds).
    at: u64,
    accepted: bool,
    /// The host's join code or the joiner's reply code has gone out.
    sent_code: bool,
}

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
    /// The lobby list: this player's name, the players online, challenges
    /// to answer (id, from, seconds left), this player's challenge waiting
    /// for an answer (to, seconds left), relays reached, and a line to show.
    Players {
        name: String,
        players: Vec<Player>,
        incoming: Vec<(String, Player, u64)>,
        outgoing: Option<(Player, u64)>,
        relays: usize,
        note: Option<String>,
        /// An accepted challenge is connecting (Cancel is offered).
        connecting: bool,
    },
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
    /// The Players list, while this player is in it.
    net: Option<LobbyNet>,
    /// The ROM is the known good USA dump (the only one the lobby takes).
    rom_ok: bool,
    host_prep: HostPrep,
    join_prep: JoinPrep,
    /// Challenges to answer: id, from, received (Unix seconds).
    incoming: Vec<(String, Player, u64)>,
    /// A challenge sent or accepted, until its session starts.
    challenge: Option<Challenge>,
    /// A line for the Players tab (why a challenge did not happen).
    lobby_note: Option<String>,
    /// When each player was last challenged (Unix seconds): the other side
    /// drops a second challenge within the protocol's gap as a flood.
    last_challenged: Vec<(String, u64)>,
    /// Seconds an accepted challenge may take to connect.
    connect_timeout: u64,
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
        Lobby {
            state: State::Off,
            hello,
            input_delay,
            report_dir,
            mapping: None,
            last_keepalive: Instant::now(),
            net: None,
            rom_ok: false,
            host_prep: Arc::new(prepare_host),
            join_prep: Arc::new(prepare_join),
            incoming: Vec::new(),
            challenge: None,
            lobby_note: None,
            last_challenged: Vec::new(),
            connect_timeout: 30,
        }
    }

    /// Seconds an accepted challenge may take to become a session before
    /// both players go back to the list (30 by default).
    pub fn set_connect_timeout(&mut self, secs: u64) {
        self.connect_timeout = secs;
    }

    /// How hosting and joining get their sockets and codes for challenges
    /// from the list (tests use loopback; the game the router and STUN).
    pub fn set_preparers(
        &mut self,
        host: impl Fn() -> Result<Hosted, String> + Send + Sync + 'static,
        join: impl Fn(u32) -> Result<Joiner, String> + Send + Sync + 'static,
    ) {
        self.host_prep = Arc::new(host);
        self.join_prep = Arc::new(join);
    }

    /// Whether the ROM is the known good USA dump.
    pub fn rom_ok(&mut self, known_good: bool) {
        self.rom_ok = known_good;
    }

    /// Joins the Players list (only with the known good ROM).
    pub fn enter_lobby(&mut self, net: LobbyNet) -> Result<(), String> {
        if !self.rom_ok {
            net.shutdown();
            return Err("The player list needs the standard USA ROM of Clay Fighter: Sculptor's Cut. Playing a friend with a code still works.".into());
        }
        if let Some(old) = self.net.replace(net) {
            old.shutdown();
        }
        self.lobby_note = None;
        Ok(())
    }

    /// Leaves the Players list (others see this player go at once). Does
    /// not wait: the goodbye goes out in the background.
    pub fn leave_lobby(&mut self) {
        let _ = self.leave_lobby_closing();
    }

    fn leave_lobby_closing(&mut self) -> Option<netplay::nostr::Closing> {
        self.cancel_challenge();
        for (id, _, _) in std::mem::take(&mut self.incoming) {
            if let Some(n) = self.net.as_mut() {
                n.decline(&id);
            }
        }
        self.net.take().map(|n| n.shutdown())
    }

    pub fn in_lobby(&self) -> bool {
        self.net.is_some()
    }

    /// Whether this ROM may join the player list (the known good dump).
    pub fn lobby_allowed(&self) -> bool {
        self.rom_ok
    }

    /// This player's name in the list (3 to 16 printable characters).
    pub fn set_name(&mut self, name: &str) -> Result<(), String> {
        self.net.as_mut().ok_or("Not in the player list.")?.set_name(name)
    }

    /// Never shows or hears from this player again.
    pub fn hide(&mut self, key: &str) {
        if let Some(n) = self.net.as_mut() {
            n.hide(key);
        }
        self.incoming.retain(|(_, p, _)| p.key != key);
    }

    /// The players online (not this one).
    pub fn players(&self) -> Vec<Player> {
        self.net.as_ref().map(|n| n.players()).unwrap_or_default()
    }

    pub fn relays_connected(&self) -> usize {
        self.net.as_ref().map(|n| n.relays_connected()).unwrap_or(0)
    }

    /// Challenges `key`; hosting is prepared at once so the match starts
    /// quickly when they accept.
    pub fn challenge(&mut self, key: &str) -> Result<(), String> {
        if !matches!(self.state, State::Off | State::Failed(_)) || self.challenge.is_some() {
            return Err("Finish what you are doing first.".into());
        }
        if !self.incoming.is_empty() {
            return Err("Answer the challenge waiting for you first.".into());
        }
        let net = self.net.as_mut().ok_or("Not in the player list.")?;
        let peer = net.players().into_iter().find(|p| p.key == key).ok_or("That player is not in the list any more.")?;
        let now = unix_now();
        let gap = netplay::nostr::lobby::CHALLENGE_GAP;
        if self.last_challenged.iter().any(|(k, at)| k == key && now.saturating_sub(*at) < gap) {
            return Err(format!("Wait a few seconds before challenging {} again.", peer.name));
        }
        let id = net.challenge(key)?;
        self.last_challenged.retain(|(k, at)| k != key && now.saturating_sub(*at) < gap);
        self.last_challenged.push((key.to_string(), now));
        let prep = self.host_prep.clone();
        self.host_with(move || prep());
        self.challenge = Some(Challenge { id, peer, role: Role::Host, at: unix_now(), accepted: false, sent_code: false });
        self.lobby_note = None;
        Ok(())
    }

    /// Withdraws this player's challenge, before or while connecting (the
    /// other player is told either way).
    pub fn cancel_challenge(&mut self) {
        if let Some(c) = self.challenge.take() {
            if let Some(n) = self.net.as_mut() {
                if c.accepted {
                    n.end_challenge(&c.id);
                } else {
                    n.cancel(&c.id);
                }
            }
            if !self.playing() {
                self.state = State::Off;
            }
        }
    }

    /// Accepts a challenge: this player joins as player 2 when the
    /// challenger's code arrives.
    pub fn accept(&mut self, id: &str) -> Result<(), String> {
        if !matches!(self.state, State::Off | State::Failed(_)) || self.challenge.is_some() {
            return Err("Finish what you are doing first.".into());
        }
        let at = self.incoming.iter().position(|(i, _, _)| i == id).ok_or("That challenge is over.")?;
        let (id, peer, _) = self.incoming.remove(at);
        let net = self.net.as_mut().ok_or("Not in the player list.")?;
        net.accept(&id)?;
        for (other, _, _) in std::mem::take(&mut self.incoming) {
            net.decline(&other);
        }
        self.state = State::Off;
        self.challenge = Some(Challenge { id, peer, role: Role::Join, at: unix_now(), accepted: true, sent_code: false });
        self.lobby_note = None;
        Ok(())
    }

    pub fn decline(&mut self, id: &str) {
        self.incoming.retain(|(i, _, _)| i != id);
        if let Some(n) = self.net.as_mut() {
            n.decline(id);
        }
    }

    /// Challenges to answer: id, from, seconds left.
    pub fn incoming(&self) -> Vec<(String, Player, u64)> {
        let now = unix_now();
        self.incoming.iter().map(|(i, p, at)| (i.clone(), p.clone(), CHALLENGE_SECS.saturating_sub(now.saturating_sub(*at)))).collect()
    }

    /// This player's challenge waiting for an answer: to, seconds left.
    pub fn outgoing(&self) -> Option<(Player, u64)> {
        self.challenge
            .as_ref()
            .filter(|c| c.role == Role::Host && !c.accepted)
            .map(|c| (c.peer.clone(), CHALLENGE_SECS.saturating_sub(unix_now().saturating_sub(c.at))))
    }

    /// The line shown over the game while a challenge waits for an answer.
    pub fn notice(&self) -> Option<String> {
        self.incoming().into_iter().next().map(|(_, p, left)| format!("{} {} challenges you: Esc, then Online, to answer ({left}s)", p.name, p.tag))
    }

    /// What the lobby protocol reported.
    fn on_note(&mut self, note: Note) {
        let mine = |c: &Option<Challenge>, id: &str| c.as_ref().is_some_and(|c| c.id == id);
        match note {
            Note::Challenged { id, from } => self.incoming.push((id, from, unix_now())),
            Note::ChallengeGone { id } | Note::Declined { id, .. } => {
                self.incoming.retain(|(i, _, _)| *i != id);
                if mine(&self.challenge, &id) && !self.playing() {
                    let c = self.challenge.take().expect("checked");
                    self.lobby_note = Some(format!("{} did not take the challenge.", c.peer.name));
                    self.state = State::Off;
                }
            }
            Note::Accepted { id, .. } => {
                if let Some(c) = self.challenge.as_mut().filter(|c| c.id == id) {
                    c.accepted = true;
                    c.at = unix_now();
                }
            }
            Note::HostCode { id, code } => {
                if mine(&self.challenge, &id) && matches!(self.state, State::Off) {
                    let prep = self.join_prep.clone();
                    if let Err(e) = self.join_with(&code, move |k| prep(k)) {
                        self.lobby_note = Some(e);
                    }
                }
            }
            Note::ReplyCode { id, code } => {
                if mine(&self.challenge, &id) {
                    let _ = self.add_reply(&code);
                }
            }
        }
    }

    /// Sends the codes a challenge's connection needs once they exist.
    fn drive_challenge(&mut self) {
        let Some(c) = self.challenge.as_mut() else { return };
        if c.sent_code || !c.accepted {
            return;
        }
        let code = match (&self.state, c.role) {
            (State::Hosting { code, .. }, Role::Host) => Some(Signal::HostCode { id: c.id.clone(), code: code.encode() }),
            (State::Joining { reply: Some(r), .. }, Role::Join) => Some(Signal::ReplyCode { id: c.id.clone(), code: r.encode() }),
            _ => None,
        };
        if let (Some(sig), Some(net)) = (code, self.net.as_mut()) {
            net.send(&c.peer.key, sig);
            c.sent_code = true;
        }
    }

    /// What the list shows about this player.
    fn presence(&self) -> Presence {
        match self.state {
            State::Playing { .. } => Presence::InMatch,
            State::Off if self.challenge.is_none() && self.incoming.is_empty() => Presence::Available,
            _ => Presence::Busy,
        }
    }

    /// This player's name, sent to the other player when connecting.
    pub fn set_player_name(&mut self, name: &str) {
        self.hello.name = name.to_string();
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
    pub fn host(&mut self) -> Result<(), String> {
        if self.challenge.is_some() {
            return Err("Finish or cancel the challenge first.".into());
        }
        self.host_with(prepare_host);
        Ok(())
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
        if self.challenge.is_some() {
            return Err("Finish or cancel the challenge first.".into());
        }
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

    /// Moves the lobby and the connection along. Returns this machine's
    /// role when a session has just started (the game must then restart
    /// from power-on).
    pub fn poll(&mut self) -> Option<Role> {
        let notes = self.net.as_mut().map(|n| n.tick(unix_now())).unwrap_or_default();
        for n in notes {
            self.on_note(n);
        }
        let started = self.poll_connection();
        if started.is_some() {
            self.challenge = None;
        }
        if let (Some(_), State::Failed(m)) = (&self.challenge, &self.state) {
            // A challenge's connection failed: back to the list, saying why.
            self.lobby_note = Some(m.clone());
            self.cancel_challenge();
            self.state = State::Off;
        }
        self.drive_challenge();
        let late = self
            .challenge
            .as_ref()
            .filter(|c| c.accepted && unix_now().saturating_sub(c.at) > self.connect_timeout)
            .map(|c| c.peer.name.clone());
        if let (Some(name), false) = (late, self.playing()) {
            self.cancel_challenge();
            self.state = State::Off;
            self.lobby_note = Some(format!("Could not connect to {name}. Try the challenge again, or play with a code."));
        }
        let presence = self.presence();
        if let Some(n) = self.net.as_mut() {
            n.set_status(presence);
        }
        started
    }

    fn poll_connection(&mut self) -> Option<Role> {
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
        let theirs = link.peer_name();
        match Session::from_link(link, role, delay, self.report_dir.clone()) {
            Ok(mut s) => {
                s.set_names(&self.hello.name, theirs);
                (State::Playing { session: Box::new(s), code }, Some(role))
            }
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

    /// On quitting: leaves the list and any match, and takes the port
    /// mapping off the router.
    pub fn shutdown(&mut self) {
        let closing = self.leave_lobby_closing();
        self.cancel();
        if let Some(m) = self.mapping.take() {
            m.remove();
        }
        // Quitting: give the list's goodbye a moment to reach the relays.
        if let Some(c) = closing {
            c.wait(Duration::from_millis(800));
        }
    }

    pub fn view(&self) -> View {
        if let Some(net) = &self.net {
            if self.challenge.is_some() || matches!(self.state, State::Off) {
                let note = match &self.challenge {
                    Some(c) if c.accepted => Some(format!("Connecting to {}...", c.peer.name)),
                    _ => self.lobby_note.clone(),
                };
                return View::Players {
                    name: net.name().to_string(),
                    players: net.players(),
                    incoming: self.incoming(),
                    outgoing: self.outgoing(),
                    relays: net.relays_connected(),
                    note,
                    connecting: self.challenge.as_ref().is_some_and(|c| c.accepted),
                };
            }
        }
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
