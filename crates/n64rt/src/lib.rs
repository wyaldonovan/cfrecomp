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
pub use bus::N64Bus;
pub use n64types::{OsTask, PadState, Ucode, ViSnapshot};
pub use rsp_gfx::DrawList;

use bus::*;
use cfinterp::{Bus, Cpu};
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

pub struct Machine {
    pub cpu: Cpu,
    pub bus: N64Bus,
    pub frame: u64,
    pub gfx_tasks: u64,
    pub audio_tasks: u64,
    pub other_tasks: u64,
    /// Each distinct microcode the game ran, with the frame it first ran in.
    pub ucodes_seen: Vec<(Ucode, u64)>,
    gfx: rsp_gfx::GfxState,
    audio: rsp_audio::AudioState,
    draws: Vec<DrawList>,
    /// Skip idle loops (exact; off only to prove that).
    pub idle_skip: bool,
    /// Instructions skipped in idle loops so far.
    pub idle_skipped: u64,
    idle_cache: std::collections::HashMap<(u32, u32), Option<idle::IdleLoop>>,
    /// The last idle-loop top reached, and when.
    idle_last: (u32, u64),
}

impl Machine {
    pub fn boot(rom: Rom) -> Result<Machine, BootError> {
        let mut cpu = Cpu::new();
        let mut bus = N64Bus::new(Rom::from_bytes(rom.bytes().to_vec()).expect("already a valid ROM"));
        boot::boot(&rom, &mut cpu, &mut bus)?;
        Ok(Machine {
            cpu,
            bus,
            frame: 0,
            gfx_tasks: 0,
            audio_tasks: 0,
            other_tasks: 0,
            ucodes_seen: Vec::new(),
            gfx: Default::default(),
            audio: Default::default(),
            draws: Vec::new(),
            idle_skip: true,
            idle_skipped: 0,
            idle_cache: Default::default(),
            idle_last: (0, 0),
        })
    }

    /// Runs exactly one video field: `CYCLES_PER_FIELD` instructions, with
    /// the VI interrupt at the line the game asked for.
    pub fn run_frame(&mut self, pads: [PadState; 4]) -> FrameOut {
        self.bus.pif.pads = pads;
        let start = self.cpu.cycles;
        let end = start + CYCLES_PER_FIELD;
        self.bus.vi.field_start = start;
        self.bus.vi.field ^= 1;
        let vi_at = start + self.bus.vi.intr_offset();
        let mut vi_done = false;
        while self.cpu.cycles < end {
            let before = self.cpu.pc();
            self.cpu.step(&mut self.bus);
            self.bus.now = self.cpu.cycles;
            if !vi_done && self.bus.now >= vi_at {
                vi_done = true;
                self.bus.raise(MI_INTR_VI);
            }
            if self.bus.next_event().is_some_and(|t| t <= self.bus.now) {
                self.bus.run_events();
            }
            if self.bus.sp.start_requested {
                self.bus.sp.start_requested = false;
                self.run_rsp_task();
            }
            let after = self.cpu.pc();
            if self.idle_skip && after < before && before - after < 64 {
                let limit = if vi_done { end } else { end.min(vi_at) };
                self.skip_idle(after as u32, before as u32, limit);
            }
        }
        self.frame += 1;
        let r = &self.bus.vi.regs;
        let origin = (r[1] & 0x00FF_FFFF) as usize;
        let width = (r[2] & 0xFFF).max(1) as usize;
        let bpp = if r[0] & 3 == 3 { 4 } else { 2 };
        let end = (origin + width * 240 * bpp).min(RDRAM_SIZE);
        let fb = if r[0] & 3 != 0 && origin < end { self.bus.rdram[origin..end].to_vec() } else { Vec::new() };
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
            draws: std::mem::take(&mut self.draws),
            samples: self.bus.ai.take_samples(),
            sample_rate: self.bus.ai.sample_rate(),
        }
    }

    /// The delay slot at `slot` just jumped back to `top`. If that loop is
    /// idle, move time on by whole passes, stopping short of anything that
    /// could change what it reads: the next event, the VI interrupt, the
    /// Count/Compare interrupt, or `limit`.
    fn skip_idle(&mut self, top: u32, slot: u32, limit: u64) {
        let key = (top, slot);
        if !self.idle_cache.contains_key(&key) {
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
            self.idle_cache.insert(key, idle::analyze(top, &words));
        }
        let Some(l) = self.idle_cache[&key].as_ref() else { return };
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

    /// The game started the RSP: run the task in Rust, then signal it done.
    fn run_rsp_task(&mut self) {
        let task = OsTask::from_dmem(&self.bus.dmem);
        let ucode = rsp::identify(&self.bus.rdram, &task);
        if std::env::var_os("CF_LOG_SP").is_some() {
            eprintln!("sp: frame {} cycle {} {ucode:?} {task:08X?}", self.frame, self.cpu.cycles);
        }
        if !self.ucodes_seen.iter().any(|(u, _)| *u == ucode) {
            if let Ucode::Unknown(id) = ucode {
                eprintln!(
                    "n64rt: unknown microcode in a kind {} task: {:?}",
                    task.kind,
                    String::from_utf8_lossy(&id).trim_end_matches('\0')
                );
            }
            self.ucodes_seen.push((ucode, self.frame));
        }
        let mut sync = false;
        match ucode {
            Ucode::Audio => {
                self.audio_tasks += 1;
                rsp_audio::run_task(&mut self.bus.rdram, &task, &mut self.audio);
            }
            Ucode::Unknown(_) => self.other_tasks += 1,
            _ => {
                self.gfx_tasks += 1;
                let list = rsp_gfx::run_task(&mut self.bus.rdram, &task, ucode, &mut self.gfx);
                sync = list.full_sync;
                self.draws.push(list);
            }
        }
        self.bus.schedule(200 + task.data_size as u64 / 8, Event::SpDone);
        if sync {
            self.bus.schedule(400 + task.data_size as u64 / 8, Event::DpDone);
        }
    }

    /// SHA-256 of the game's RAM and CPU registers.
    pub fn ram_hash(&self) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(&self.bus.rdram[..RDRAM_SIZE]);
        for r in self.cpu.gpr {
            h.update(r.to_le_bytes());
        }
        h.update(self.cpu.pc().to_le_bytes());
        h.update(self.cpu.cycles.to_le_bytes());
        h.finalize().into()
    }
}
