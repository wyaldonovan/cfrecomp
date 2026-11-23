//! N64 runtime: the memory map and RCP devices the game's code runs against,
//! boot, and the frame loop.
//!
//! Every timing decision comes from the CPU's instruction count, never the
//! host clock: the same ROM and the same inputs give the same RAM.

mod ai;
mod boot;
pub mod bus;
mod dp;
pub mod idle;
mod mi;
mod pi;
mod pif;
pub mod rsp;
mod si;
mod sp;
mod vi;

pub use boot::BootError;
pub use bus::{BusSnapshot, N64Bus};
pub use n64types::{OsTask, PadState, Ucode, ViSnapshot};
pub use rsp_gfx::DrawList;

use bus::*;
use cfinterp::{Bus, Cpu};
pub use rsp::RspUnit;
use n64rom::Rom;
use sha2::{Digest, Sha256};

/// What one video field produced.
pub struct FrameOut {
    pub vi: ViSnapshot,
    /// What each graphics task of this field drew, in order.
    pub draws: Vec<DrawList>,
    /// The RDRAM framebuffer the VI scans out (320x240 at the VI's pixel
    /// size), for frames no draw list covers.
    pub fb: Vec<u8>,
    /// Interleaved L/R samples the game queued this field.
    pub samples: Vec<i16>,
    pub sample_rate: u32,
}

/// What one `run_block` call ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ran {
    /// Instructions run in all.
    pub insns: u64,
    /// Start address and length of the last block run (for idle loops).
    pub last_top: u32,
    pub last_insns: u32,
}

/// Runs the CPU block by block: the interpreter, or recompiled code.
/// A block ends after a delay slot, a skipped likely slot, an exception or
/// `eret`, or `cfinterp::BLOCK_MAX` instructions; `run_block` returns at a
/// block boundary (`cpu.block_pos == 0`). It may run several blocks, but
/// only across boundaries where the frame loop would have nothing to do,
/// and never past `limit` cycles.
pub trait Executor {
    fn run_block(&mut self, cpu: &mut Cpu, bus: &mut N64Bus, limit: u64) -> Ran;
}

/// The reference interpreter, one instruction at a time.
#[derive(Debug, Default, Clone, Copy)]
pub struct Interp;

impl Executor for Interp {
    fn run_block(&mut self, cpu: &mut Cpu, bus: &mut N64Bus, _limit: u64) -> Ran {
        let top = cpu.pc() as u32;
        let mut n = 0;
        loop {
            cpu.step(bus);
            n += 1;
            bus.now = cpu.cycles;
            if bus.next_event().is_some_and(|t| t <= bus.now) {
                bus.run_events();
            }
            if cpu.block_pos == 0 {
                return Ran { insns: n, last_top: top, last_insns: n as u32 };
            }
        }
    }
}

pub struct Machine {
    pub cpu: Cpu,
    pub bus: N64Bus,
    pub frame: u64,
    /// Skip idle loops (exact; off only to prove that).
    pub idle_skip: bool,
    /// Instructions skipped in idle loops so far.
    pub idle_skipped: u64,
    idle_cache: idle::IdleCache,
    /// The last idle-loop top reached, and when.
    idle_last: (u32, u64),
    /// The ROM header's entry point (where the game's code begins).
    pub entry: u32,
}

/// Everything the game can observe at a frame boundary, for rollback:
/// taken with `Machine::snapshot`, put back with `Machine::restore`.
#[derive(Clone)]
pub struct Snapshot {
    cpu: Cpu,
    bus: BusSnapshot,
    frame: u64,
    idle_skipped: u64,
    idle_cache: idle::IdleCache,
    idle_last: (u32, u64),
}

impl Machine {
    /// A copy of the game's whole state (the ROM is shared, not copied).
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            cpu: self.cpu.clone(),
            bus: self.bus.snapshot(),
            frame: self.frame,
            idle_skipped: self.idle_skipped,
            idle_cache: self.idle_cache.clone(),
            idle_last: self.idle_last,
        }
    }

    /// `snapshot` into an existing one, reusing its buffers.
    pub fn snapshot_into(&self, s: &mut Snapshot) {
        s.cpu.clone_from(&self.cpu);
        self.bus.snapshot_into(&mut s.bus);
        s.frame = self.frame;
        s.idle_skipped = self.idle_skipped;
        s.idle_cache.clone_from(&self.idle_cache);
        s.idle_last = self.idle_last;
    }

    /// Puts back a snapshot (see `N64Bus::restore_from` for compiled code).
    pub fn restore(&mut self, s: &Snapshot) {
        self.bus.restore_from(&s.bus);
        self.cpu.clone_from(&s.cpu);
        self.frame = s.frame;
        self.idle_skipped = s.idle_skipped;
        self.idle_cache.clone_from(&s.idle_cache);
        self.idle_last = s.idle_last;
    }

    pub fn boot(rom: Rom) -> Result<Machine, BootError> {
        let mut cpu = Cpu::new();
        let mut bus = N64Bus::new(Rom::from_bytes(rom.bytes().to_vec()).expect("already a valid ROM"));
        boot::boot(&rom, &mut cpu, &mut bus)?;
        // Interrupts at block boundaries: the rule the recompiler shares.
        cpu.block_irq = true;
        Ok(Machine {
            cpu,
            bus,
            frame: 0,
            idle_skip: true,
            idle_skipped: 0,
            idle_cache: Default::default(),
            idle_last: (0, 0),
            entry: rom.header().entry,
        })
    }

    /// One video field under the interpreter.
    pub fn run_frame(&mut self, pads: [PadState; 4]) -> FrameOut {
        self.run_frame_with(pads, &mut Interp)
    }

    /// Runs exactly one video field (`CYCLES_PER_FIELD` instructions) with
    /// `exec`, block by block. Between blocks: due events, interrupts, and
    /// idle-loop skipping.
    pub fn run_frame_with(&mut self, pads: [PadState; 4], exec: &mut dyn Executor) -> FrameOut {
        self.bus.pif.pads = pads;
        self.bus.rsp.frame = self.frame;
        let start = self.cpu.cycles;
        let end = start + CYCLES_PER_FIELD;
        self.bus.vi.field_start = start;
        self.bus.vi.field ^= 1;
        let vi_offset = self.bus.vi.intr_offset();
        self.bus.schedule(vi_offset, Event::Vi);
        while self.cpu.cycles < end {
            self.bus.now = self.cpu.cycles;
            if self.bus.next_event().is_some_and(|t| t <= self.bus.now) {
                self.bus.run_events();
            }
            if self.cpu.take_interrupt(&mut self.bus) {
                continue;
            }
            let ran = exec.run_block(&mut self.cpu, &mut self.bus, end);
            let (top, n) = (ran.last_top, ran.last_insns);
            self.bus.now = self.cpu.cycles;
            if self.bus.next_event().is_some_and(|t| t <= self.bus.now) {
                self.bus.run_events();
            }
            // The last instruction of a straight-line block; a jump back up
            // to at most 64 bytes before it may be an idle loop.
            let slot = top.wrapping_add(4 * n.saturating_sub(1));
            let after = self.cpu.pc() as u32;
            if self.idle_skip && after <= slot && slot - after < 64 {
                self.skip_idle(after, slot, end);
            }
        }
        self.frame += 1;
        let r = &self.bus.vi.regs;
        let origin = (r[1] & 0x00FF_FFFF) as usize;
        let width = (r[2] & 0xFFF).max(1) as usize;
        let bpp = if r[0] & 3 == 3 { 4 } else { 2 };
        let fb_end = (origin + width * 240 * bpp).min(RDRAM_SIZE);
        let fb = if r[0] & 3 != 0 && origin < fb_end { self.bus.rdram[origin..fb_end].to_vec() } else { Vec::new() };
        FrameOut {
            fb,
            vi: ViSnapshot {
                origin: r[1] & 0x00FF_FFFF,
                width: r[2] & 0xFFF,
                format: (r[0] & 3) as u8,
                x_scale: r[12] & 0xFFF,
                y_scale: r[13] & 0xFFF,
                h_start: r[9],
                v_start: r[10],
            },
            draws: std::mem::take(&mut self.bus.rsp.draws),
            samples: self.bus.ai.take_samples(),
            sample_rate: self.bus.ai.sample_rate(),
        }
    }

    /// The delay slot at `slot` just jumped back to `top`. If that loop is
    /// idle, move time on by whole passes, stopping short of anything that
    /// could change what it reads: the next event, the VI interrupt, the
    /// Count/Compare interrupt, or `limit`.
    fn skip_idle(&mut self, top: u32, slot: u32, limit: u64) {
        let words: Vec<u32> = (top..=slot)
            .step_by(4)
            .map(|va| match va {
                0x8000_0000..=0xBFFF_FFFF => {
                    let pa = (va & 0x1FFF_FFFF) as usize;
                    self.bus.rdram.get(pa..pa + 4).map_or(0, |b| u32::from_be_bytes(b.try_into().unwrap()))
                }
                _ => 0x7C00_0000, // not RAM we can read safely: never idle
            })
            .collect();
        // Checked against the words on every lookup: code can be overwritten.
        let Some(l) = self.idle_cache.get(top, slot, &words).cloned() else { return };
        // Only after one whole uninterrupted pass with the RAM as it is now:
        // an interrupt may have changed it mid-pass, and the pass that saw
        // the old values says nothing about the next one.
        let now = self.cpu.cycles;
        let (last_top, last_at) = std::mem::replace(&mut self.idle_last, (top, now));
        if last_top != top || now - last_at != l.len {
            return;
        }
        // An interrupt raised by this very instruction is taken by the next
        // one: never skip past it.
        let st = self.cpu.cop0.status;
        let ip2 = if self.bus.interrupt_pending() { 1 << 10 } else { 0 };
        if st & 1 != 0 && st & 6 == 0 && (self.cpu.cop0.cause | ip2) & st & 0xFF00 != 0 {
            return;
        }
        // Every load must read RDRAM (not a device register that changes).
        for &(base, imm) in &l.loads {
            let va = (self.cpu.gpr[base as usize] as u32).wrapping_add(imm as i32 as u32);
            if !(0x8000_0000..=0xBFFF_FFFF).contains(&va) || (va & 0x1FFF_FFFF) as usize >= RDRAM_SIZE {
                return;
            }
        }
        let mut stop = limit.min(now + self.cpu.cycles_until_compare());
        if let Some(t) = self.bus.next_event() {
            stop = stop.min(t);
        }
        if stop <= now + 1 {
            return;
        }
        let passes = (stop - 1 - now) / l.len;
        if passes == 0 {
            return;
        }
        let n = passes * l.len;
        self.cpu.advance(n);
        self.bus.now = self.cpu.cycles;
        self.idle_skipped += n;
    }

    /// SHA-256 of everything the game can observe: RAM, every CPU, COP0 and
    /// FPU register, and the device state (registers, queues, pending events).
    pub fn state_hash(&self) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(&self.bus.rdram[..RDRAM_SIZE]);
        h.update(self.cpu.state_bytes());
        h.update(self.bus.state_bytes());
        h.finalize().into()
    }
}
