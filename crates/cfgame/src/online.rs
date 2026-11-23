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
    type State = Snapshot;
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

/// Whether a fight is on (both fighters known, see `moves`): the game's
/// own pause, Start, is refused online then.
pub fn fighting(m: &Machine) -> bool {
    crate::moves::fighters_now(&m.bus.rdram).iter().all(Option::is_some)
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

/// Carries out GGRS's requests in order. Returns the output of the last
/// frame advanced (the one to show and hear); frames re-simulated before it
/// are not drawn and their sound is dropped. `check_every` frames get a
/// checksum (1 for a sync test).
pub fn handle(
    requests: Vec<GgrsRequest<GgrsConfig>>,
    m: &mut Machine,
    exec: &mut dyn Executor,
    check_every: i32,
) -> Option<FrameOut> {
    let mut out = None;
    for r in requests {
        match r {
            GgrsRequest::SaveGameState { cell, frame } => {
                let sum = (frame % check_every.max(1) == 0).then(|| checksum(m));
                cell.save(frame, Some(m.snapshot()), sum);
            }
            GgrsRequest::LoadGameState { cell, .. } => {
                if let Some(s) = cell.load() {
                    m.restore(&s);
                }
            }
            GgrsRequest::AdvanceFrame { inputs } => {
                let pads = [inputs[0].0, inputs.get(1).map(|i| i.0).unwrap_or_default()];
                out = Some(step(m, exec, pads));
            }
        }
    }
    out
}
