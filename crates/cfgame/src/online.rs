//! Online play's game side: the one deterministic step both players'
//! machines run each frame, and the rollback requests GGRS makes of it
//! (save, load, advance). Everything here must come out bit-identical on
//! both machines given the same inputs.

use ggrs::{Config, GgrsRequest, PredictRepeatLast};
use n64rt::{Executor, FrameOut, Machine, PadState, Snapshot};
use n64types::buttons;
use serde::{Deserialize, Serialize};

/// GGRS's types for this game.
pub struct GgrsConfig;

impl Config for GgrsConfig {
    type Input = NetPad;
    type InputPredictor = PredictRepeatLast;
    /// The slot in our `Ring` holding the frame's snapshot (the snapshots
    /// themselves are reused, not handed to GGRS).
    type State = usize;
    type Address = std::net::SocketAddr;
}

/// One player's controller for one frame, as sent over the network.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct NetPad {
    pub buttons: u16,
    pub x: i8,
    pub y: i8,
}

impl From<PadState> for NetPad {
    fn from(p: PadState) -> NetPad {
        NetPad { buttons: p.buttons, x: p.x, y: p.y }
    }
}

impl NetPad {
    pub fn pad(self) -> PadState {
        PadState { buttons: self.buttons, x: self.x, y: self.y }
    }
}

/// How often (in frames) the machines compare checksums: a desync is
/// caught within half a second.
pub const CHECK_EVERY: i32 = 30;

/// Whether a fight is on (the combat scene, see `moves::in_combat`): the
/// game's own pause, Start, is refused online then. Back at character
/// select after a match it works again, to pick for the rematch.
pub fn fighting(m: &Machine) -> bool {
    crate::moves::in_combat(&m.bus.rdram)
}

/// One online frame: both controllers plugged in, every character unlocked
/// on both machines (a setting that differed would desync them), and Start
/// removed from both players during a fight so nobody can pause the match.
/// Decided from the synchronized state, so both machines agree.
pub fn step(m: &mut Machine, exec: &mut dyn Executor, pads: [NetPad; 2]) -> FrameOut {
    crate::game::apply(&mut m.bus.rdram, &crate::game::UNLOCK_ALL);
    m.bus.pif.present = [true, true, false, false];
    let no_start = fighting(m);
    let mut p = [PadState::default(); 4];
    for (i, pad) in pads.iter().enumerate() {
        p[i] = pad.pad();
        if no_start {
            p[i].buttons &= !buttons::START;
        }
    }
    m.run_frame_with(p, exec)
}

/// A fast 128-bit fold of everything the game can observe (RAM, CPU and
/// device state), for comparing two machines.
pub fn checksum(m: &Machine) -> u128 {
    let mut a: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut b: u64 = 0xC2B2_AE3D_27D4_EB4F;
    let mut fold = |bytes: &[u8]| {
        let mut chunks = bytes.chunks_exact(8);
        for c in &mut chunks {
            let w = u64::from_le_bytes(c.try_into().unwrap());
            a = (a ^ w).wrapping_mul(0x100_0000_01B3).rotate_left(29);
            b = b.wrapping_add(w ^ a).rotate_left(17).wrapping_mul(0x9E37_79B9);
        }
        for &x in chunks.remainder() {
            a = (a ^ x as u64).wrapping_mul(0x100_0000_01B3);
        }
    };
    fold(&m.bus.rdram[..n64rt::bus::RDRAM_SIZE]);
    fold(&m.cpu.state_bytes());
    fold(&m.bus.state_bytes());
    ((a as u128) << 64) | b as u128
}

/// Snapshots for rollback, reused frame after frame: GGRS keeps at most
/// the prediction window plus two, so a ring of 16 is never overrun.
pub struct Ring {
    slots: Vec<Option<Snapshot>>,
}

impl Default for Ring {
    fn default() -> Ring {
        Ring { slots: (0..16).map(|_| None).collect() }
    }
}

impl Ring {
    /// Saves the machine into frame `frame`'s slot; returns the slot.
    pub fn save(&mut self, frame: i32, m: &Machine) -> usize {
        let i = frame.rem_euclid(self.slots.len() as i32) as usize;
        match &mut self.slots[i] {
            Some(s) => m.snapshot_into(s),
            empty => *empty = Some(m.snapshot()),
        }
        i
    }

    pub fn get(&self, slot: usize) -> Option<&Snapshot> {
        self.slots.get(slot).and_then(Option::as_ref)
    }
}

/// Carries out GGRS's requests in order. Returns the output of the last
/// frame advanced (the one to show and hear); frames re-simulated before it
/// are not drawn and their sound is dropped. `check_every` frames get a
/// checksum (1 for a sync test).
pub fn handle(
    requests: Vec<GgrsRequest<GgrsConfig>>,
    m: &mut Machine,
    exec: &mut dyn Executor,
    ring: &mut Ring,
    check_every: i32,
) -> Option<FrameOut> {
    handle_with(requests, m, exec, ring, check_every, &mut |_, _| {})
}

/// `handle`, calling `after` with the machine and the inputs after every
/// frame it runs (re-simulated ones too).
pub fn handle_with(
    requests: Vec<GgrsRequest<GgrsConfig>>,
    m: &mut Machine,
    exec: &mut dyn Executor,
    ring: &mut Ring,
    check_every: i32,
    after: &mut dyn FnMut(&Machine, [NetPad; 2]),
) -> Option<FrameOut> {
    let mut out = None;
    for r in requests {
        match r {
            GgrsRequest::SaveGameState { cell, frame } => {
                let sum = (frame % check_every.max(1) == 0).then(|| checksum(m));
                let slot = ring.save(frame, m);
                cell.save(frame, Some(slot), sum);
            }
            GgrsRequest::LoadGameState { cell, .. } => {
                if let Some(s) = cell.load().and_then(|slot| ring.get(slot)) {
                    m.restore(s);
                }
            }
            GgrsRequest::AdvanceFrame { inputs } => {
                let pads = [inputs[0].0, inputs.get(1).map(|i| i.0).unwrap_or_default()];
                out = Some(step(m, exec, pads));
                after(m, pads);
            }
        }
    }
    out
}

/// Which side of the session this machine is: the host is player 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Host,
    Join,
}

impl Role {
    /// This machine's player number (0 or 1).
    pub fn player(self) -> usize {
        match self {
            Role::Host => 0,
            Role::Join => 1,
        }
    }
}

/// Why a session ended.
#[derive(Debug, Clone, PartialEq)]
pub enum End {
    /// This player chose to leave.
    Quit,
    /// The other player left.
    Left,
    /// Nothing heard from the other player for a while.
    Dropped,
    /// The two games drifted apart at `frame`; the report, if it could be
    /// written, is at `report`.
    Desync { frame: i32, report: Option<std::path::PathBuf> },
}

impl End {
    /// What the end screen says.
    pub fn message(&self) -> String {
        match self {
            End::Quit => "You left the match.".into(),
            End::Left => "The other player left the match.".into(),
            End::Dropped => "The connection to the other player was lost.".into(),
            End::Desync { frame, report } => {
                let mut m = format!("The two games stopped matching at frame {frame}, so the match was stopped.");
                if let Some(p) = report {
                    m.push_str(&format!(" A report for the developers was saved to {}.", p.display()));
                }
                m
            }
        }
    }
}

/// What one tick of a session did.
pub struct Tick {
    /// The frame to show and hear, if one was run.
    pub out: Option<FrameOut>,
    pub ended: Option<End>,
}

/// Input delay chosen from the round trip: about one frame per 33 ms, so
/// the other player's input usually arrives before it is needed and
/// rollbacks stay rare (2 when the ping is not known yet).
pub fn auto_delay(ping_ms: Option<u32>) -> usize {
    match ping_ms {
        None => 2,
        Some(p) => ((p as f32 / 33.4).round() as usize).clamp(1, 3),
    }
}

/// The most frames this machine waits in a row for the other to catch up,
/// whatever the other side claims.
pub const MAX_SKIP: u32 = 4;

/// Frames to wait after GGRS recommends waiting `add` more.
pub fn capped_skip(current: u32, add: u32) -> u32 {
    current.saturating_add(add).min(MAX_SKIP).max(current)
}

/// How long the two games may take to synchronise once connected.
pub const SYNC_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Inputs kept for a desync report.
const LOG_FRAMES: usize = 600;

/// A running online session: the GGRS session and what the game needs from
/// it each frame.
pub struct Session {
    p2p: ggrs::P2PSession<GgrsConfig>,
    role: Role,
    bye: Option<netplay::ByeHandle>,
    left: std::sync::Arc<std::sync::atomic::AtomicBool>,
    skip: u32,
    log: std::collections::VecDeque<(u64, [NetPad; 2])>,
    report_dir: std::path::PathBuf,
    ping: Option<u32>,
    ring: Ring,
    /// Both players' names, player 1 first.
    names: [String; 2],
    started: std::time::Instant,
    sync_timeout: std::time::Duration,
    /// When set, the checksum after every frame run, by frame (for tests).
    pub trace: Option<std::collections::BTreeMap<u64, u128>>,
    /// With `trace`: the inputs each frame ran with, by the same frame.
    pub inputs: std::collections::BTreeMap<u64, [NetPad; 2]>,
    /// Frames run again after a rollback.
    pub resimulated: u64,
    newest: u64,
}

impl Session {
    /// A session over `socket` with the other player at `peer`.
    pub fn new<S: ggrs::NonBlockingSocket<std::net::SocketAddr> + 'static>(
        socket: S,
        peer: std::net::SocketAddr,
        role: Role,
        input_delay: usize,
        report_dir: std::path::PathBuf,
    ) -> Result<Session, String> {
        let me = role.player();
        let mut b = ggrs::SessionBuilder::<GgrsConfig>::new()
            .with_num_players(2)
            .map_err(|e| e.to_string())?
            .with_input_delay(input_delay)
            .with_max_prediction_window(8)
            .with_desync_detection_mode(ggrs::DesyncDetection::On { interval: CHECK_EVERY as u32 });
        for p in 0..2 {
            let kind = if p == me { ggrs::PlayerType::Local } else { ggrs::PlayerType::Remote(peer) };
            b = b.add_player(kind, p).map_err(|e| e.to_string())?;
        }
        let p2p = b.start_p2p_session(socket).map_err(|e| e.to_string())?;
        Ok(Session {
            p2p,
            role,
            bye: None,
            left: Default::default(),
            skip: 0,
            log: Default::default(),
            report_dir,
            ping: None,
            inputs: Default::default(),
            resimulated: 0,
            newest: 0,
            ring: Ring::default(),
            names: ["Player 1".into(), "Player 2".into()],
            started: std::time::Instant::now(),
            sync_timeout: SYNC_TIMEOUT,
            trace: None,
        })
    }

    /// A session over a connected link (Bye and leaving work through it).
    pub fn from_link(link: netplay::Link, role: Role, input_delay: usize, report_dir: std::path::PathBuf) -> Result<Session, String> {
        let (peer, bye, left, ping) = (link.peer(), link.bye_handle().ok(), link.left_flag(), link.ping_ms());
        let mut s = Session::new(link, peer, role, input_delay, report_dir)?;
        s.bye = bye;
        s.left = left;
        s.ping = ping;
        Ok(s)
    }

    pub fn role(&self) -> Role {
        self.role
    }

    /// Both players' names, player 1 (the host) first.
    pub fn names(&self) -> [String; 2] {
        self.names.clone()
    }

    /// This player's name and the other's (from the handshake); an empty
    /// or missing one is "Player N".
    pub fn set_names(&mut self, mine: &str, theirs: Option<String>) {
        let me = self.role.player();
        let pick = |n: Option<&str>, p: usize| match n.map(str::trim) {
            Some(n) if !n.is_empty() => n.to_string(),
            _ => format!("Player {}", p + 1),
        };
        self.names[me] = pick(Some(mine), me);
        self.names[1 - me] = pick(theirs.as_deref(), 1 - me);
    }

    /// The round trip to the other player, in milliseconds.
    pub fn ping_ms(&self) -> Option<u32> {
        let remote = 1 - self.role.player();
        self.p2p.network_stats(remote).ok().map(|s| s.ping as u32).filter(|p| *p > 0).or(self.ping)
    }

    /// Still connecting the GGRS layer (the first second or so).
    pub fn synchronizing(&self) -> bool {
        self.p2p.current_state() != ggrs::SessionState::Running
    }

    /// The session's socket, kept for a rematch on the same port.
    pub fn into_socket(self) -> Option<std::net::UdpSocket> {
        self.bye.map(|b| b.into_socket())
    }

    /// How long synchronising may take before the session counts as lost.
    pub fn set_sync_timeout(&mut self, t: std::time::Duration) {
        self.sync_timeout = t;
    }

    /// The network side of a tick: messages, events, the other player
    /// leaving, synchronising taking too long. Returns why the session
    /// ended, if it did.
    pub fn poll(&mut self) -> Option<End> {
        self.p2p.poll_remote_clients();
        let mut ended = None;
        let events: Vec<_> = self.p2p.events().collect();
        for e in events {
            match e {
                ggrs::GgrsEvent::Disconnected { .. } => ended = ended.or(Some(End::Dropped)),
                ggrs::GgrsEvent::DesyncDetected { frame, local_checksum, remote_checksum, .. } => {
                    let report = self.write_report(frame, local_checksum, remote_checksum);
                    ended = Some(End::Desync { frame, report });
                }
                ggrs::GgrsEvent::WaitRecommendation { skip_frames } => self.skip = capped_skip(self.skip, skip_frames),
                _ => {}
            }
        }
        if self.left.load(std::sync::atomic::Ordering::Relaxed) {
            ended = ended.or(Some(End::Left));
        }
        if self.synchronizing() && self.started.elapsed() > self.sync_timeout {
            ended = ended.or(Some(End::Dropped));
        }
        ended
    }

    /// Tells the other player this one is leaving.
    pub fn leave(&mut self) {
        if let Some(b) = &self.bye {
            b.say_bye();
        }
    }

    /// One frame's work: network, events, this player's input, and the
    /// frames GGRS asks for. Call once per display frame.
    pub fn tick(&mut self, local: NetPad, m: &mut Machine, exec: &mut dyn Executor) -> Tick {
        let ended = self.poll();
        if ended.is_some() || self.synchronizing() {
            return Tick { out: None, ended };
        }
        if self.skip > 0 {
            self.skip -= 1;
            return Tick { out: None, ended: None };
        }
        if self.p2p.add_local_input(self.role.player(), local).is_err() {
            return Tick { out: None, ended: None };
        }
        let requests = match self.p2p.advance_frame() {
            Ok(r) => r,
            Err(ggrs::GgrsError::PredictionThreshold) => return Tick { out: None, ended: None },
            Err(_) => return Tick { out: None, ended: Some(End::Dropped) },
        };
        let (log, trace, inputs, resim, newest) = (&mut self.log, &mut self.trace, &mut self.inputs, &mut self.resimulated, &mut self.newest);
        let out = handle_with(requests, m, exec, &mut self.ring, CHECK_EVERY, &mut |m, pads| {
            let f = m.frame;
            if f <= *newest {
                *resim += 1;
            }
            *newest = (*newest).max(f);
            while log.back().is_some_and(|(g, _)| *g >= f) {
                log.pop_back();
            }
            log.push_back((f, pads));
            if log.len() > LOG_FRAMES {
                log.pop_front();
            }
            if let Some(t) = trace.as_mut() {
                t.insert(f, checksum(m));
                inputs.insert(f, pads);
            }
        });
        Tick { out, ended: None }
    }

    /// Writes `desync-<seconds>.txt` in the report folder: the frame, both
    /// checksums, this side's role and the last inputs.
    fn write_report(&self, frame: i32, local: u128, remote: u128) -> Option<std::path::PathBuf> {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let path = self.report_dir.join(format!("desync-{secs}-{}.txt", self.role.player() + 1));
        let mut t = format!(
            "Clay Fighter online desync report\nbuild {}\nrole {:?}\nframe {frame}\nlocal checksum  {local:032x}\nremote checksum {remote:032x}\n\nframe: p1 buttons x y | p2 buttons x y\n",
            env!("CFGAME_BUILD"),
            self.role
        );
        for (f, p) in &self.log {
            t.push_str(&format!("{f}: {:04x} {} {} | {:04x} {} {}\n", p[0].buttons, p[0].x, p[0].y, p[1].buttons, p[1].x, p[1].y));
        }
        std::fs::write(&path, t).ok().map(|_| path)
    }
}
