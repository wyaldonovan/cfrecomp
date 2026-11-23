//! The N64's physical memory map, as the CPU sees it.

use cfinterp::Bus;
use n64rom::Rom;
use std::collections::HashSet;

pub use crate::ai::*;
pub use crate::dp::*;
pub use crate::mi::*;
pub use crate::pif::*;
pub use crate::pi::*;
pub use crate::si::*;
pub use crate::sp::*;
pub use crate::vi::*;

/// RDRAM the game sees (no Expansion Pak).
pub const RDRAM_SIZE: usize = 4 * 1024 * 1024;

/// Recompiled code is tracked in lines of this many bytes (log2).
pub const CODE_LINE_BITS: u32 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    PiDone,
    SiDone,
    AiDone,
    SpDone,
    DpDone,
    /// The VI reached the line the game asked to be interrupted at.
    Vi,
}

/// The bus at a frame boundary, for rollback (see `N64Bus::snapshot`).
#[derive(Clone)]
pub struct BusSnapshot {
    bus: N64Bus,
    rdram: Vec<u8>,
}

#[derive(Clone)]
pub struct N64Bus {
    pub rdram: Vec<u8>,
    pub dmem: [u8; 0x1000],
    pub imem: [u8; 0x1000],
    pub mi: Mi,
    pub vi: Vi,
    pub pi: Pi,
    pub si: Si,
    pub ai: Ai,
    pub sp: Sp,
    pub dp: Dp,
    pub pif: Pif,
    pub rsp: crate::rsp::RspUnit,
    pub rom: std::sync::Arc<Vec<u8>>,
    /// Emulated time: the CPU's cycle count, set by the machine each step.
    pub now: u64,
    events: Vec<(u64, u64, Event)>,
    /// When the earliest event is due: checked after every instruction.
    next_due: Option<u64>,
    seq: u64,
    pub unmapped: u32,
    /// One byte per 256-byte line of RDRAM: nonzero where recompiled code
    /// lives (set by the recompiler).
    pub code_lines: Vec<u8>,
    /// Code lines written since the recompiler last looked (each line is
    /// listed once: its mark is cleared until the recompiler re-checks it).
    pub dirty_lines: Vec<u32>,
    /// When set, every CPU write to RDRAM records (address, old byte) here
    /// (verify mode undoes writes with it).
    pub journal: Option<Vec<(u32, u8)>>,
    /// Set by any access that is not plain RDRAM (verify mode cannot replay
    /// device side effects).
    pub io_touched: bool,
    /// Writes to VI_V_CURRENT: VI interrupts the game acknowledged.
    pub vi_acks: u64,
    logged: HashSet<u32>,
}

impl N64Bus {
    pub fn new(rom: Rom) -> N64Bus {
        N64Bus {
            rdram: vec![0; 8 * 1024 * 1024],
            dmem: [0; 0x1000],
            imem: [0; 0x1000],
            mi: Mi::default(),
            vi: Vi::default(),
            pi: Pi::default(),
            si: Si::default(),
            ai: Ai::default(),
            sp: Sp::default(),
            dp: Dp::default(),
            pif: Pif::default(),
            rsp: Default::default(),
            rom: std::sync::Arc::new(rom.bytes().to_vec()),
            now: 0,
            events: Vec::new(),
            next_due: None,
            seq: 0,
            unmapped: 0,
            code_lines: vec![0; (8 << 20) >> CODE_LINE_BITS],
            dirty_lines: Vec::new(),
            journal: None,
            io_touched: false,
            vi_acks: 0,
            logged: HashSet::new(),
        }
    }

    /// Device state the game can observe (not RDRAM), as bytes in a fixed
    /// order: for state hashes and checksums.
    /// Everything but RDRAM and the recompiler's and debugger's bookkeeping
    /// (where compiled code lives, verify's journal, logged addresses),
    /// which is not game state.
    fn without_ram(&self) -> N64Bus {
        N64Bus {
            rdram: Vec::new(),
            dmem: self.dmem,
            imem: self.imem,
            mi: self.mi.clone(),
            vi: self.vi.clone(),
            pi: self.pi.clone(),
            si: self.si.clone(),
            ai: self.ai.clone(),
            sp: self.sp.clone(),
            dp: self.dp.clone(),
            pif: self.pif.clone(),
            rsp: self.rsp.clone(),
            rom: self.rom.clone(),
            now: self.now,
            events: self.events.clone(),
            next_due: self.next_due,
            seq: self.seq,
            unmapped: self.unmapped,
            code_lines: Vec::new(),
            dirty_lines: Vec::new(),
            journal: None,
            io_touched: self.io_touched,
            vi_acks: self.vi_acks,
            logged: HashSet::new(),
        }
    }

    /// A copy of the bus for rollback.
    pub fn snapshot(&self) -> BusSnapshot {
        BusSnapshot { bus: self.without_ram(), rdram: self.rdram.clone() }
    }

    /// `snapshot` into an existing one, reusing its RAM buffer (no 8 MB
    /// allocation per frame).
    pub fn snapshot_into(&self, s: &mut BusSnapshot) {
        s.bus = self.without_ram();
        if s.rdram.len() == self.rdram.len() {
            s.rdram.copy_from_slice(&self.rdram);
        } else {
            s.rdram = self.rdram.clone();
        }
    }

    /// Puts back a `snapshot`. The recompiler's marks are kept, and every
    /// marked line whose bytes this changes is reported written, as a CPU
    /// store would be, so code compiled from what was there is checked
    /// again before it runs.
    pub fn restore_from(&mut self, s: &BusSnapshot) {
        let mut code_lines = std::mem::take(&mut self.code_lines);
        let mut dirty = std::mem::take(&mut self.dirty_lines);
        let line = 1usize << CODE_LINE_BITS;
        for (i, mark) in code_lines.iter_mut().enumerate() {
            if *mark != 0 {
                let r = i * line..(i + 1) * line;
                if self.rdram.get(r.clone()) != s.rdram.get(r) {
                    *mark = 0;
                    dirty.push(i as u32);
                }
            }
        }
        let mut rdram = std::mem::take(&mut self.rdram);
        let journal = self.journal.take();
        let logged = std::mem::take(&mut self.logged);
        *self = s.bus.without_ram();
        if rdram.len() == s.rdram.len() {
            rdram.copy_from_slice(&s.rdram);
        } else {
            rdram = s.rdram.clone();
        }
        self.rdram = rdram;
        self.code_lines = code_lines;
        self.dirty_lines = dirty;
        self.journal = journal;
        self.logged = logged;
    }

    pub fn state_bytes(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(16 * 1024);
        b.extend_from_slice(&self.dmem);
        b.extend_from_slice(&self.imem);
        b.extend_from_slice(&self.pif.ram);
        let mut u = |v: u64| b.extend_from_slice(&v.to_le_bytes());
        for v in [self.mi.mode, self.mi.intr, self.mi.mask] {
            u(v as u64);
        }
        for r in self.vi.regs {
            u(r as u64);
        }
        u(self.vi.field_start);
        u(self.vi.field as u64);
        for v in [self.pi.dram_addr, self.pi.cart_addr, self.pi.busy as u32] {
            u(v as u64);
        }
        for t in self.pi.timing {
            u(t as u64);
        }
        for v in [self.si.dram_addr, self.si.busy as u32] {
            u(v as u64);
        }
        u(self.ai.started);
        for v in [self.ai.dram_addr, self.ai.control, self.ai.dacrate, self.ai.bitrate, self.ai.queue.len() as u32] {
            u(v as u64);
        }
        for (a, l) in &self.ai.queue {
            u(*a as u64);
            u(*l as u64);
        }
        for v in [self.sp.mem_addr, self.sp.dram_addr, self.sp.status, self.sp.semaphore as u32, self.sp.pc] {
            u(v as u64);
        }
        for v in [self.dp.start, self.dp.end, self.dp.current, self.dp.status] {
            u(v as u64);
        }
        for p in self.pif.pads {
            u(p.buttons as u64);
            u(p.x as u8 as u64);
            u(p.y as u8 as u64);
        }
        for p in self.pif.present {
            u(p as u64);
        }
        u(self.now);
        u(self.events.len() as u64);
        for (t, s, e) in &self.events {
            u(*t);
            u(*s);
            u(*e as u64);
        }
        b
    }

    /// Records the old bytes of a write in the journal, when one is kept.
    #[inline]
    pub fn journal_write(&mut self, pa: usize, len: usize) {
        if let Some(j) = self.journal.as_mut() {
            for i in 0..len {
                let a = (pa + i) & 0x7F_FFFF;
                j.push((a as u32, self.rdram[a]));
            }
        }
    }

    /// Records a write of `len` bytes at RDRAM address `pa`, if it touches
    /// recompiled code.
    #[inline]
    pub fn note_write(&mut self, pa: usize, len: usize) {
        let first = (pa & 0x7F_FFFF) >> CODE_LINE_BITS;
        let last = ((pa + len.max(1) - 1) & 0x7F_FFFF) >> CODE_LINE_BITS;
        for line in first..=last.max(first) {
            if self.code_lines[line] != 0 {
                self.code_lines[line] = 0;
                self.dirty_lines.push(line as u32);
            }
        }
    }

    /// Raises an MI interrupt source (`MI_INTR_*`).
    pub fn raise(&mut self, bit: u32) {
        self.mi.intr |= bit;
    }

    pub fn lower(&mut self, bit: u32) {
        self.mi.intr &= !bit;
    }

    pub fn schedule(&mut self, after: u64, e: Event) {
        self.schedule_at(self.now + after, e);
    }

    /// Schedules `e` at an absolute time.
    pub fn schedule_at(&mut self, at: u64, e: Event) {
        self.seq += 1;
        self.events.push((at, self.seq, e));
        self.next_due = Some(self.next_due.map_or(at, |d| d.min(at)));
    }

    /// Runs every event due at or before `now`, in time order.
    pub fn run_events(&mut self) {
        loop {
            let Some((i, _)) = self
                .events
                .iter()
                .enumerate()
                .filter(|(_, (t, _, _))| *t <= self.now)
                .min_by_key(|(_, (t, s, _))| (*t, *s))
            else {
                self.next_due = self.events.iter().map(|(t, _, _)| *t).min();
                return;
            };
            let (due, _, e) = self.events.swap_remove(i);
            self.handle(e, due);
        }
    }

    /// Brings devices up to time `now` (runs due events) before a device
    /// access: what the interpreter has done after every instruction.
    pub fn io_sync(&mut self, now: u64) {
        self.now = now;
        if self.next_due.is_some_and(|t| t <= now) {
            self.run_events();
        }
    }

    /// When the next event is due, if any.
    pub fn next_event(&self) -> Option<u64> {
        self.next_due
    }

    /// Handles `e`, due at `due`. Follow-up events are timed from `due`, not
    /// from `now`: recompiled code may process an event a few cycles late,
    /// and that must not move anything the game can see.
    fn handle(&mut self, e: Event, due: u64) {
        match e {
            Event::PiDone => {
                self.pi.busy = false;
                self.raise(MI_INTR_PI);
            }
            Event::SiDone => {
                self.si.busy = false;
                self.raise(MI_INTR_SI);
            }
            Event::AiDone => {
                self.ai.queue.pop_front();
                if let Some(&(_, len)) = self.ai.queue.front() {
                    self.ai.started = due;
                    let d = self.ai.duration(len);
                    self.schedule_at(due + d, Event::AiDone);
                    self.raise(MI_INTR_AI);
                }
            }
            Event::SpDone => {
                // The microcode signals "task done" (signal 2) and breaks.
                // Tasks always run to the end here, so they never yield.
                self.sp.status |= SP_STATUS_HALT | SP_STATUS_BROKE | (SP_STATUS_SIG0 << 2);
                if self.sp.status & SP_STATUS_INTR_BREAK != 0 {
                    self.raise(MI_INTR_SP);
                }
            }
            Event::DpDone => self.raise(MI_INTR_DP),
            Event::Vi => self.raise(MI_INTR_VI),
        }
    }

    fn note_unmapped(&mut self, pa: u32, what: &str) {
        self.unmapped += 1;
        if self.logged.insert(pa) {
            eprintln!("n64rt: unmapped {what} at {pa:08X}");
        }
    }

    fn io_read32(&mut self, pa: u32) -> u32 {
        self.io_touched = true;
        match pa {
            0x03F0_0000..=0x03FF_FFFF => 0, // RDRAM registers
            0x0400_0000..=0x0400_0FFF => be32(&self.dmem, (pa & 0xFFF) as usize),
            0x0400_1000..=0x0400_1FFF => be32(&self.imem, (pa & 0xFFF) as usize),
            0x0404_0000..=0x0404_001F => self.sp.read(pa),
            0x0408_0000 => self.sp.pc,
            0x0410_0000..=0x0410_001F => self.dp.read(pa),
            0x0430_0000..=0x0430_000F => self.mi.read(pa),
            0x0440_0000..=0x0440_0037 => self.vi.read(pa, self.now),
            0x0450_0000..=0x0450_0017 => self.ai.read(pa, self.now),
            0x0460_0000..=0x0460_0033 => self.pi.read(pa),
            0x0470_0000..=0x0470_001F => match pa & 0x1F {
                0x00 => 0x0E,
                0x04 => 0x40,
                0x0C => 0x14,
                0x10 => 0x0006_3634,
                _ => 0,
            },
            0x0480_0000..=0x0480_001B => self.si.read(pa, &self.mi),
            0x1000_0000..=0x1FBF_FFFF => {
                let off = (pa - 0x1000_0000) as usize;
                if off + 4 <= self.rom.len() {
                    be32(&self.rom, off)
                } else {
                    0
                }
            }
            0x1FC0_07C0..=0x1FC0_07FF => be32(&self.pif.ram, (pa - 0x1FC0_07C0) as usize),
            _ => {
                self.note_unmapped(pa, "read");
                0
            }
        }
    }

    fn io_write32(&mut self, pa: u32, v: u32) {
        self.io_touched = true;
        match pa {
            0x03F0_0000..=0x03FF_FFFF => {}
            0x0400_0000..=0x0400_0FFF => put32(&mut self.dmem, (pa & 0xFFF) as usize, v),
            0x0400_1000..=0x0400_1FFF => put32(&mut self.imem, (pa & 0xFFF) as usize, v),
            0x0404_0000..=0x0404_001F => {
                if pa == SP_WR_LEN {
                    let len = ((v & 0xFFF) | 7) as usize + 1;
                    let count = ((v >> 12) & 0xFF) as usize + 1;
                    let skip = ((v >> 20) & 0xFFF) as usize;
                    let d = self.sp.dram_addr as usize;
                    self.note_write(d, count * (len + skip));
                }
                if pa == SP_STATUS && std::env::var_os("CF_LOG_SP").is_some() {
                    eprintln!("sp: status write {v:08X} at cycle {} (status was {:08X})", self.now, self.sp.status);
                }
                let (bit_set, bit_clear) = self.sp.write(pa, v, &mut self.rdram, &mut self.dmem, &mut self.imem);
                if bit_set {
                    self.raise(MI_INTR_SP);
                }
                if bit_clear {
                    self.lower(MI_INTR_SP);
                }
                if self.sp.start_requested {
                    self.sp.start_requested = false;
                    self.run_rsp_task();
                }
            }
            0x0408_0000 => self.sp.pc = v & 0xFFC,
            0x0410_0000..=0x0410_001F => self.dp.write(pa, v),
            0x0430_0000..=0x0430_000F => self.mi.write(pa, v),
            0x0440_0000..=0x0440_0037 => {
                if self.vi.write(pa, v) {
                    self.vi_acks += 1;
                    self.lower(MI_INTR_VI);
                }
            }
            0x0450_0000..=0x0450_0017 => self.ai_write(pa, v),
            0x0460_0000..=0x0460_0033 => self.pi_write(pa, v),
            0x0470_0000..=0x0470_001F => {}
            0x0480_0000..=0x0480_001B => self.si_write(pa, v),
            0x1000_0000..=0x1FBF_FFFF => {}
            0x1FC0_07C0..=0x1FC0_07FF => put32(&mut self.pif.ram, (pa - 0x1FC0_07C0) as usize, v),
            _ => self.note_unmapped(pa, "write"),
        }
    }

    fn ai_write(&mut self, pa: u32, v: u32) {
        match pa & 0x1F {
            0x00 => self.ai.dram_addr = v & 0x00FF_FFF8,
            0x04 => {
                let len = v & 0x3_FFF8;
                if len == 0 || self.ai.queue.len() >= 2 {
                    return;
                }
                let addr = self.ai.dram_addr as usize;
                self.ai.capture(&self.rdram, addr, len as usize);
                self.ai.queue.push_back((self.ai.dram_addr, len));
                if self.ai.queue.len() == 1 {
                    self.ai.started = self.now;
                    let d = self.ai.duration(len);
                    self.schedule(d, Event::AiDone);
                    self.raise(MI_INTR_AI);
                }
            }
            0x08 => self.ai.control = v & 1,
            0x0C => self.lower(MI_INTR_AI),
            0x10 => self.ai.dacrate = v & 0x3FFF,
            0x14 => self.ai.bitrate = v & 0xF,
            _ => {}
        }
    }

    fn pi_write(&mut self, pa: u32, v: u32) {
        match pa & 0x3F {
            0x00 => self.pi.dram_addr = v & 0x00FF_FFFE,
            0x04 => self.pi.cart_addr = v & !1,
            0x08 => {
                // RDRAM -> cartridge: nothing to write to; finish like a read.
                self.pi.busy = true;
                let n = (v & 0x00FF_FFFF) as u64 + 1;
                self.schedule(n / 2 + 100, Event::PiDone);
            }
            0x0C => {
                let n = (v & 0x00FF_FFFF) as usize + 1;
                let dram = self.pi.dram_addr as usize;
                let cart = self.pi.cart_addr;
                for i in 0..n {
                    let src = cart.wrapping_add(i as u32);
                    let b = if (0x1000_0000..0x1FC0_0000).contains(&src) {
                        self.rom.get((src - 0x1000_0000) as usize).copied().unwrap_or(0)
                    } else {
                        0
                    };
                    if let Some(d) = self.rdram.get_mut((dram + i) & 0x7F_FFFF) {
                        *d = b;
                    }
                }
                self.note_write(dram, n);
                self.pi.dram_addr = self.pi.dram_addr.wrapping_add(n as u32);
                self.pi.cart_addr = self.pi.cart_addr.wrapping_add(n as u32);
                self.pi.busy = true;
                self.schedule(n as u64 / 2 + 100, Event::PiDone);
            }
            0x10 => {
                if v & 2 != 0 {
                    self.lower(MI_INTR_PI);
                }
                if v & 1 != 0 {
                    self.pi.busy = false;
                }
            }
            off => self.pi.timing[((off - 0x14) / 4) as usize] = v,
        }
    }

    fn si_write(&mut self, pa: u32, v: u32) {
        match pa & 0x1F {
            0x00 => self.si.dram_addr = v & 0x00FF_FFF8,
            0x04 => {
                // PIF RAM -> RDRAM. The PIF answers the commands again first:
                // games write their block once and then only read it back.
                self.pif.run();
                let d = self.si.dram_addr as usize;
                self.note_write(d, 64);
                for (i, &b) in self.pif.ram.iter().enumerate() {
                    self.rdram[(d + i) & 0x7F_FFFF] = b;
                }
                self.si.busy = true;
                self.schedule(SI_DMA_CYCLES, Event::SiDone);
            }
            0x10 => {
                // RDRAM -> PIF RAM, then the PIF answers the commands.
                let d = self.si.dram_addr as usize;
                for i in 0..64 {
                    self.pif.ram[i] = self.rdram[(d + i) & 0x7F_FFFF];
                }
                self.pif.run();
                self.si.busy = true;
                self.schedule(SI_DMA_CYCLES, Event::SiDone);
            }
            0x18 => self.lower(MI_INTR_SI),
            _ => {}
        }
    }

    fn is_rdram(pa: u32) -> bool {
        (pa as usize) < RDRAM_SIZE
    }
}

fn be32(m: &[u8], a: usize) -> u32 {
    u32::from_be_bytes(m[a..a + 4].try_into().unwrap())
}

fn put32(m: &mut [u8], a: usize, v: u32) {
    m[a..a + 4].copy_from_slice(&v.to_be_bytes());
}

impl Bus for N64Bus {
    fn read8(&mut self, pa: u32) -> u8 {
        if Self::is_rdram(pa) {
            return self.rdram[pa as usize];
        }
        (self.io_read32(pa & !3) >> (8 * (3 - (pa & 3)))) as u8
    }

    fn read16(&mut self, pa: u32) -> u16 {
        if Self::is_rdram(pa) {
            let a = pa as usize;
            return u16::from_be_bytes([self.rdram[a], self.rdram[a + 1]]);
        }
        (self.io_read32(pa & !3) >> (8 * (2 - (pa & 2)))) as u16
    }

    fn read32(&mut self, pa: u32) -> u32 {
        if Self::is_rdram(pa) {
            return be32(&self.rdram, pa as usize);
        }
        self.io_read32(pa)
    }

    fn read64(&mut self, pa: u32) -> u64 {
        ((self.read32(pa) as u64) << 32) | self.read32(pa + 4) as u64
    }

    fn write8(&mut self, pa: u32, v: u8) {
        if Self::is_rdram(pa) {
            self.note_write(pa as usize, 1);
            self.journal_write(pa as usize, 1);
            self.rdram[pa as usize] = v;
            return;
        }
        // A sub-word write reaches the whole register, with the data in its lane.
        self.io_write32(pa & !3, (v as u32) << (8 * (3 - (pa & 3))));
    }

    fn write16(&mut self, pa: u32, v: u16) {
        if Self::is_rdram(pa) {
            self.note_write(pa as usize, 2);
            self.journal_write(pa as usize, 2);
            let a = pa as usize;
            self.rdram[a..a + 2].copy_from_slice(&v.to_be_bytes());
            return;
        }
        self.io_write32(pa & !3, (v as u32) << (8 * (2 - (pa & 2))));
    }

    fn write32(&mut self, pa: u32, v: u32) {
        if Self::is_rdram(pa) {
            self.note_write(pa as usize, 4);
            self.journal_write(pa as usize, 4);
            put32(&mut self.rdram, pa as usize, v);
            return;
        }
        self.io_write32(pa, v);
    }

    fn write64(&mut self, pa: u32, v: u64) {
        self.write32(pa, (v >> 32) as u32);
        self.write32(pa + 4, v as u32);
    }

    fn interrupt_pending(&self) -> bool {
        self.mi.intr & self.mi.mask != 0
    }
}
