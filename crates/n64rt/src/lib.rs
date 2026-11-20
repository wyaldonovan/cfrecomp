//! N64 runtime: the memory map and RCP devices the game's code runs against,
//! boot, and the frame loop.
//!
//! Every timing decision comes from the CPU's instruction count, never the
//! host clock: the same ROM and the same inputs give the same RAM.

mod ai;
mod boot;
pub mod bus;
mod dp;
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
use cfinterp::Cpu;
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
