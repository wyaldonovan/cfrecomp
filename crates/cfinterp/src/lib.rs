//! Reference interpreter of the VR4300, the N64's CPU.
//!
//! It runs the game's own code exactly, one instruction at a time. It is the
//! oracle the recompiled code is checked against, so it favours being
//! obviously right over being fast.

pub mod cop0;
mod fpu;

pub use cop0::{Cop0, Fault, TlbEntry};
pub use fpu::{Fpu, NAN_D, NAN_S};

use cop0::*;
use std::collections::HashSet;
use vr4300::{decode, disasm, Op};

/// Physical memory and devices, as the CPU sees them.
pub trait Bus {
    fn read8(&mut self, pa: u32) -> u8;
    fn read16(&mut self, pa: u32) -> u16;
    fn read32(&mut self, pa: u32) -> u32;
    fn read64(&mut self, pa: u32) -> u64;
    fn write8(&mut self, pa: u32, v: u8);
    fn write16(&mut self, pa: u32, v: u16);
    fn write32(&mut self, pa: u32, v: u32);
    fn write64(&mut self, pa: u32, v: u64);
    /// The MI interrupt line, wired to Cause.IP2.
    fn interrupt_pending(&self) -> bool;
}

/// Most instructions in one block.
pub const BLOCK_MAX: u32 = 64;

/// What one instruction did to control flow (see `Cpu::exec_one`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecOutcome {
    /// On to the next instruction.
    Next,
    /// A branch or jump: `target` is where execution goes after the delay
    /// slot (the fall-through when not taken). For a not-taken branch-likely,
    /// `likely_skip` is set: the slot is skipped and `target` is past it.
    Branch { target: u64, likely_skip: bool },
    /// An exception was raised, or `eret` returned: `pc` is already set.
    Exception,
}

#[derive(Clone)]
pub struct Cpu {
    pub gpr: [u64; 32],
    pub hi: u64,
    pub lo: u64,
    pc: u64,
    next_pc: u64,
    /// The instruction at `pc` sits in a branch delay slot.
    delay: bool,
    /// The instruction being executed, for exceptions.
    cur_pc: u64,
    cur_delay: bool,
    pub cop0: Cop0,
    pub fpu: Fpu,
    /// One per instruction executed: the only clock the game can observe.
    pub cycles: u64,
    pub llbit: bool,
    /// Instructions we do not implement, executed so far.
    pub unimplemented: u32,
    /// Take interrupts only at block boundaries (the machine's rule, shared
    /// with the recompiler); off, any instruction may be interrupted.
    pub block_irq: bool,
    /// Instructions since the current block began (0: at a block boundary).
    pub block_pos: u32,
    /// The next instruction is a delay slot, which ends the block.
    slot_pending: bool,
    likely_skip: bool,
    exc_taken: bool,
    logged: HashSet<u64>,
    logged_fpu: HashSet<u64>,
}

impl Default for Cpu {
    fn default() -> Self {
        Self::new()
    }
}

#[inline]
fn s32(v: u32) -> u64 {
    v as i32 as i64 as u64
}

impl Cpu {
    pub fn new() -> Cpu {
        Cpu {
            gpr: [0; 32],
            hi: 0,
            lo: 0,
            pc: 0xFFFF_FFFF_BFC0_0000,
            next_pc: 0xFFFF_FFFF_BFC0_0004,
            delay: false,
            cur_pc: 0,
            cur_delay: false,
            cop0: Cop0::default(),
            fpu: Fpu::default(),
            cycles: 0,
            llbit: false,
            unimplemented: 0,
            block_irq: false,
            block_pos: 0,
            slot_pending: false,
            likely_skip: false,
            exc_taken: false,
            logged: HashSet::new(),
            logged_fpu: HashSet::new(),
        }
    }

    pub fn pc(&self) -> u64 {
        self.pc
    }

    pub fn set_pc(&mut self, pc: u64) {
        self.pc = pc;
        self.next_pc = pc.wrapping_add(4);
        self.delay = false;
    }

    /// Executes one instruction (or takes one pending interrupt).
    pub fn step(&mut self, bus: &mut impl Bus) {
        self.cur_pc = self.pc;
        self.cur_delay = self.delay;
        // Cause.IP2 follows the MI line at block boundaries (and whenever an
        // instruction reads Cause): the points the recompiler shares.
        if !self.block_irq || self.block_pos == 0 {
            self.refresh_ip2(bus);
        }
        if (!self.block_irq || self.block_pos == 0) && self.interrupt_due() {
            self.exception(EXC_INT, false);
            self.block_pos = 0;
            self.tick();
            return;
        }
        let word = match self.fetch(bus) {
            Ok(w) => w,
            Err(f) => {
                self.fault(f);
                self.block_pos = 0;
                self.tick();
                return;
            }
        };
        self.pc = self.next_pc;
        self.next_pc = self.pc.wrapping_add(4);
        self.delay = false;
        self.run(word, bus);
    }

    fn refresh_ip2(&mut self, bus: &impl Bus) {
        if bus.interrupt_pending() {
            self.cop0.cause |= CAUSE_IP2;
        } else {
            self.cop0.cause &= !CAUSE_IP2;
        }
    }

    /// A block of recompiled code ended: continue at `pc`, at a block
    /// boundary (what the interpreter's state is after a block's last
    /// instruction).
    pub fn end_block(&mut self, pc: u64) {
        self.set_pc(pc);
        self.block_pos = 0;
        self.slot_pending = false;
    }

    /// An enabled interrupt is pending (Cause.IP2 must already be current).
    pub fn interrupt_due(&self) -> bool {
        let st = self.cop0.status;
        st & STATUS_IE != 0 && st & (STATUS_EXL | STATUS_ERL) == 0 && self.cop0.cause & st & 0xFF00 != 0
    }

    /// At a block boundary: takes a pending enabled interrupt, if any, as
    /// `step` would. Returns whether one was taken.
    pub fn take_interrupt(&mut self, bus: &mut impl Bus) -> bool {
        self.refresh_ip2(bus);
        if !self.interrupt_due() {
            return false;
        }
        self.cur_pc = self.pc;
        self.cur_delay = self.delay;
        self.exception(EXC_INT, false);
        self.block_pos = 0;
        self.tick();
        true
    }

    /// Executes `word` (already fetched; `pc`/`next_pc` advanced) and keeps
    /// the block bookkeeping: shared by `step` and `exec_one`.
    fn run(&mut self, word: u32, bus: &mut impl Bus) {
        let pos = self.block_pos;
        let was_slot = std::mem::replace(&mut self.slot_pending, false);
        self.exc_taken = false;
        self.likely_skip = false;
        let op = decode(word);
        if matches!(op, Op::Mfc0 { rd: 13, .. } | Op::Dmfc0 { rd: 13, .. }) {
            self.refresh_ip2(bus);
        }
        self.exec(op, word, bus);
        self.gpr[0] = 0;
        self.tick();
        let ends = self.exc_taken || was_slot || self.likely_skip || (pos + 1 >= BLOCK_MAX && !self.slot_pending);
        if ends {
            self.slot_pending = false;
        }
        self.block_pos = if ends { 0 } else { pos + 1 };
    }

    /// Executes one instruction at `pc` (in a delay slot if `in_delay`), as
    /// `step` would after fetching it, and says what it did to control flow.
    /// For the recompiler's helpers.
    pub fn exec_one(&mut self, bus: &mut impl Bus, pc: u64, word: u32, in_delay: bool) -> ExecOutcome {
        self.cur_pc = pc;
        self.cur_delay = in_delay;
        self.pc = pc.wrapping_add(4);
        self.next_pc = pc.wrapping_add(8);
        self.delay = false;
        if in_delay {
            self.slot_pending = true;
        }
        self.run(word, bus);
        if self.exc_taken {
            ExecOutcome::Exception
        } else if self.likely_skip {
            ExecOutcome::Branch { target: self.pc, likely_skip: true }
        } else if self.delay {
            ExecOutcome::Branch { target: self.next_pc, likely_skip: false }
        } else {
            ExecOutcome::Next
        }
    }

    /// Every piece of CPU state the game can observe, as bytes in a fixed
    /// order: for state hashes and checksums.
    pub fn state_bytes(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(1024);
        let mut u = |v: u64| b.extend_from_slice(&v.to_le_bytes());
        for r in self.gpr {
            u(r);
        }
        for v in [
            self.hi,
            self.lo,
            self.pc,
            self.next_pc,
            self.delay as u64,
            self.cycles,
            self.llbit as u64,
            self.block_pos as u64,
            self.slot_pending as u64,
        ] {
            u(v);
        }
        let c = &self.cop0;
        for v in [
            c.index as u64,
            c.random as u64,
            c.entry_lo0,
            c.entry_lo1,
            c.context,
            c.page_mask as u64,
            c.wired as u64,
            c.bad_vaddr,
            c.count as u64,
            c.entry_hi,
            c.compare as u64,
            c.status as u64,
            c.cause as u64,
            c.epc,
            c.prid as u64,
            c.config as u64,
            c.lladdr as u64,
            c.watch_lo as u64,
            c.watch_hi as u64,
            c.xcontext,
            c.tag_lo as u64,
            c.tag_hi as u64,
            c.error_epc,
            c.latch,
        ] {
            u(v);
        }
        for t in &c.tlb {
            for v in [t.page_mask as u64, t.entry_hi, t.lo0, t.lo1, t.global as u64] {
                u(v);
            }
        }
        for r in self.fpu.fgr {
            u(r);
        }
        u(self.fpu.fcr31 as u64);
        b
    }

    /// Moves time on by `n` instructions that change nothing else, exactly as
    /// stepping an idle loop `n` times would. The caller keeps `n` below
    /// `cycles_until_compare()` and every other event, so nothing is missed.
    pub fn advance(&mut self, n: u64) {
        let old = self.cycles;
        self.cycles += n;
        let incs = self.cycles / 2 - old / 2;
        let k = self.cop0.compare.wrapping_sub(self.cop0.count) as u64;
        let k = if k == 0 { 1 << 32 } else { k };
        if k <= incs {
            self.cop0.cause |= CAUSE_IP7;
        }
        self.cop0.count = self.cop0.count.wrapping_add(incs as u32);
        self.cop0.advance_random(n);
    }

    /// Instructions until Count reaches Compare (the IP7 tick), counting the
    /// instruction that reaches it.
    pub fn cycles_until_compare(&self) -> u64 {
        let k = self.cop0.compare.wrapping_sub(self.cop0.count) as u64;
        let k = if k == 0 { 1 << 32 } else { k };
        if self.cycles % 2 == 0 {
            2 * k
        } else {
            2 * k - 1
        }
    }

    fn tick(&mut self) {
        self.cycles += 1;
        self.cop0.tick_random();
        if self.cycles % 2 == 0 {
            self.cop0.count = self.cop0.count.wrapping_add(1);
            if self.cop0.count == self.cop0.compare {
                self.cop0.cause |= CAUSE_IP7;
            }
        }
    }

    fn fetch(&mut self, bus: &mut impl Bus) -> Result<u32, Fault> {
        let pc = self.cur_pc;
        if pc & 3 != 0 {
            return Err(Fault { code: EXC_ADEL, refill: false, bad_vaddr: pc });
        }
        let pa = self.cop0.translate(pc, false)?;
        Ok(bus.read32(pa))
    }

    /// Raises exception `code` for the current instruction.
    pub(crate) fn exception(&mut self, code: u32, refill: bool) {
        self.exc_taken = true;
        self.slot_pending = false;
        let c = &mut self.cop0;
        let vector = if refill && c.status & STATUS_EXL == 0 { 0x000 } else { 0x180 };
        if c.status & STATUS_EXL == 0 {
            if self.cur_delay {
                c.epc = self.cur_pc.wrapping_sub(4);
                c.cause |= CAUSE_BD;
            } else {
                c.epc = self.cur_pc;
                c.cause &= !CAUSE_BD;
            }
        }
        c.status |= STATUS_EXL;
        c.cause = (c.cause & !0x7C) | (code << 2);
        if code != EXC_CPU {
            c.cause &= !(3 << 28);
        }
        let base: u32 = if c.status & STATUS_BEV != 0 { 0xBFC0_0200 } else { 0x8000_0000 };
        self.set_pc(s32(base + vector));
    }

    fn fault(&mut self, f: Fault) {
        self.cop0.bad_vaddr = f.bad_vaddr;
        if matches!(f.code, EXC_TLBL | EXC_TLBS | EXC_MOD) {
            self.cop0.record_tlb_fault(f.bad_vaddr);
        }
        self.exception(f.code, f.refill);
    }

    /// An instruction we do not implement: logged once per address, counted,
    /// and raised as the reserved-instruction exception the hardware would raise.
    pub(crate) fn unimplemented_op(&mut self, word: u32) {
        self.unimplemented += 1;
        if self.logged.insert(self.cur_pc) {
            eprintln!(
                "cfinterp: unimplemented instruction at {:08X}: {:08X} ({})",
                self.cur_pc as u32,
                word,
                disasm(self.cur_pc as u32, word)
            );
        }
        self.exception(EXC_RI, false);
    }

    fn branch(&mut self, taken: bool, target: u64, likely: bool) {
        if taken {
            self.next_pc = target;
            self.delay = true;
            self.slot_pending = true;
        } else if likely {
            // Skip the delay slot.
            self.pc = self.next_pc;
            self.next_pc = self.pc.wrapping_add(4);
            self.likely_skip = true;
        } else {
            self.delay = true;
            self.slot_pending = true;
        }
    }

    fn rel(&self, imm: i16) -> u64 {
        self.cur_pc.wrapping_add(4).wrapping_add(((imm as i64) << 2) as u64)
    }

    fn set(&mut self, r: u8, v: u64) {
        self.gpr[r as usize] = v;
    }

    fn g(&self, r: u8) -> u64 {
        self.gpr[r as usize]
    }

    fn addr(&self, rs: u8, imm: i16) -> u64 {
        self.g(rs).wrapping_add(imm as i64 as u64)
    }

    fn pa(&self, va: u64, align: u64, write: bool) -> Result<u32, Fault> {
        if va & (align - 1) != 0 {
            let code = if write { EXC_ADES } else { EXC_ADEL };
            return Err(Fault { code, refill: false, bad_vaddr: va });
        }
        self.cop0.translate(va, write)
    }

    /// Runs a memory access, raising its fault if it has one.
    fn mem<T>(&mut self, r: Result<T, Fault>) -> Option<T> {
        match r {
            Ok(v) => Some(v),
            Err(f) => {
                self.fault(f);
                None
            }
        }
    }

    pub(crate) fn load32(&mut self, bus: &mut impl Bus, va: u64) -> Option<u32> {
        let pa = self.pa(va, 4, false);
        self.mem(pa).map(|pa| bus.read32(pa))
    }

    pub(crate) fn load64(&mut self, bus: &mut impl Bus, va: u64) -> Option<u64> {
        let pa = self.pa(va, 8, false);
        self.mem(pa).map(|pa| bus.read64(pa))
    }

    pub(crate) fn store32(&mut self, bus: &mut impl Bus, va: u64, v: u32) -> Option<()> {
        let pa = self.pa(va, 4, true);
        self.mem(pa).map(|pa| bus.write32(pa, v))
    }

    pub(crate) fn store64(&mut self, bus: &mut impl Bus, va: u64, v: u64) -> Option<()> {
        let pa = self.pa(va, 8, true);
        self.mem(pa).map(|pa| bus.write64(pa, v))
    }

    fn trap(&mut self, cond: bool) {
        if cond {
            self.exception(EXC_TR, false);
        }
    }

    fn exec(&mut self, op: Op, word: u32, bus: &mut impl Bus) {
        use Op::*;
        match op {
            Sll { rt, rd, sa } => self.set(rd, s32((self.g(rt) as u32) << sa)),
            Srl { rt, rd, sa } => self.set(rd, s32((self.g(rt) as u32) >> sa)),
            Sra { rt, rd, sa } => self.set(rd, s32(((self.g(rt) as i64) >> sa) as u32)),
            Sllv { rs, rt, rd } => self.set(rd, s32((self.g(rt) as u32) << (self.g(rs) & 31))),
            Srlv { rs, rt, rd } => self.set(rd, s32((self.g(rt) as u32) >> (self.g(rs) & 31))),
            Srav { rs, rt, rd } => {
                self.set(rd, s32(((self.g(rt) as i64) >> (self.g(rs) & 31)) as u32))
            }
            Jr { rs } => {
                let t = self.g(rs);
                self.branch(true, t, false);
            }
            Jalr { rs, rd } => {
                let t = self.g(rs);
                self.set(rd, self.cur_pc.wrapping_add(8));
                self.branch(true, t, false);
            }
            Syscall => self.exception(EXC_SYS, false),
            Break => self.exception(EXC_BP, false),
            Sync => {}
            Mfhi { rd } => self.set(rd, self.hi),
            Mthi { rs } => self.hi = self.g(rs),
            Mflo { rd } => self.set(rd, self.lo),
            Mtlo { rs } => self.lo = self.g(rs),
            Dsllv { rs, rt, rd } => self.set(rd, self.g(rt) << (self.g(rs) & 63)),
            Dsrlv { rs, rt, rd } => self.set(rd, self.g(rt) >> (self.g(rs) & 63)),
            Dsrav { rs, rt, rd } => self.set(rd, ((self.g(rt) as i64) >> (self.g(rs) & 63)) as u64),
            Mult { rs, rt } => {
                let p = (self.g(rs) as i32 as i64) * (self.g(rt) as i32 as i64);
                self.lo = s32(p as u32);
                self.hi = s32((p >> 32) as u32);
            }
            Multu { rs, rt } => {
                let p = (self.g(rs) as u32 as u64) * (self.g(rt) as u32 as u64);
                self.lo = s32(p as u32);
                self.hi = s32((p >> 32) as u32);
            }
            Div { rs, rt } => {
                let (n, d) = (self.g(rs) as i32, self.g(rt) as i32);
                if d == 0 {
                    self.lo = if n >= 0 { u64::MAX } else { 1 };
                    self.hi = s32(n as u32);
                } else {
                    self.lo = s32(n.wrapping_div(d) as u32);
                    self.hi = s32(n.wrapping_rem(d) as u32);
                }
            }
            Divu { rs, rt } => {
                let (n, d) = (self.g(rs) as u32, self.g(rt) as u32);
                if d == 0 {
                    self.lo = u64::MAX;
                    self.hi = s32(n);
                } else {
                    self.lo = s32(n / d);
                    self.hi = s32(n % d);
                }
            }
            Dmult { rs, rt } => {
                let p = (self.g(rs) as i64 as i128) * (self.g(rt) as i64 as i128);
                self.lo = p as u64;
                self.hi = (p >> 64) as u64;
            }
            Dmultu { rs, rt } => {
                let p = (self.g(rs) as u128) * (self.g(rt) as u128);
                self.lo = p as u64;
                self.hi = (p >> 64) as u64;
            }
            Ddiv { rs, rt } => {
                let (n, d) = (self.g(rs) as i64, self.g(rt) as i64);
                if d == 0 {
                    self.lo = if n >= 0 { u64::MAX } else { 1 };
                    self.hi = n as u64;
                } else {
                    self.lo = n.wrapping_div(d) as u64;
                    self.hi = n.wrapping_rem(d) as u64;
                }
            }
            Ddivu { rs, rt } => {
                let (n, d) = (self.g(rs), self.g(rt));
                if d == 0 {
                    self.lo = u64::MAX;
                    self.hi = n;
                } else {
                    self.lo = n / d;
                    self.hi = n % d;
                }
            }
            Add { rs, rt, rd } => match (self.g(rs) as i32).checked_add(self.g(rt) as i32) {
                Some(v) => self.set(rd, v as i64 as u64),
                None => self.exception(EXC_OV, false),
            },
            Addu { rs, rt, rd } => self.set(rd, s32((self.g(rs) as u32).wrapping_add(self.g(rt) as u32))),
            Sub { rs, rt, rd } => match (self.g(rs) as i32).checked_sub(self.g(rt) as i32) {
                Some(v) => self.set(rd, v as i64 as u64),
                None => self.exception(EXC_OV, false),
            },
            Subu { rs, rt, rd } => self.set(rd, s32((self.g(rs) as u32).wrapping_sub(self.g(rt) as u32))),
            And { rs, rt, rd } => self.set(rd, self.g(rs) & self.g(rt)),
            Or { rs, rt, rd } => self.set(rd, self.g(rs) | self.g(rt)),
            Xor { rs, rt, rd } => self.set(rd, self.g(rs) ^ self.g(rt)),
            Nor { rs, rt, rd } => self.set(rd, !(self.g(rs) | self.g(rt))),
            Slt { rs, rt, rd } => self.set(rd, ((self.g(rs) as i64) < (self.g(rt) as i64)) as u64),
            Sltu { rs, rt, rd } => self.set(rd, (self.g(rs) < self.g(rt)) as u64),
            Dadd { rs, rt, rd } => match (self.g(rs) as i64).checked_add(self.g(rt) as i64) {
                Some(v) => self.set(rd, v as u64),
                None => self.exception(EXC_OV, false),
            },
            Daddu { rs, rt, rd } => self.set(rd, self.g(rs).wrapping_add(self.g(rt))),
            Dsub { rs, rt, rd } => match (self.g(rs) as i64).checked_sub(self.g(rt) as i64) {
                Some(v) => self.set(rd, v as u64),
                None => self.exception(EXC_OV, false),
            },
            Dsubu { rs, rt, rd } => self.set(rd, self.g(rs).wrapping_sub(self.g(rt))),
            Tge { rs, rt } => self.trap((self.g(rs) as i64) >= (self.g(rt) as i64)),
            Tgeu { rs, rt } => self.trap(self.g(rs) >= self.g(rt)),
            Tlt { rs, rt } => self.trap((self.g(rs) as i64) < (self.g(rt) as i64)),
            Tltu { rs, rt } => self.trap(self.g(rs) < self.g(rt)),
            Teq { rs, rt } => self.trap(self.g(rs) == self.g(rt)),
            Tne { rs, rt } => self.trap(self.g(rs) != self.g(rt)),
            Dsll { rt, rd, sa } => self.set(rd, self.g(rt) << sa),
            Dsrl { rt, rd, sa } => self.set(rd, self.g(rt) >> sa),
            Dsra { rt, rd, sa } => self.set(rd, ((self.g(rt) as i64) >> sa) as u64),
            Dsll32 { rt, rd, sa } => self.set(rd, self.g(rt) << (sa + 32)),
            Dsrl32 { rt, rd, sa } => self.set(rd, self.g(rt) >> (sa + 32)),
            Dsra32 { rt, rd, sa } => self.set(rd, ((self.g(rt) as i64) >> (sa + 32)) as u64),

            Bltz { rs, imm } => self.branch((self.g(rs) as i64) < 0, self.rel(imm), false),
            Bgez { rs, imm } => self.branch((self.g(rs) as i64) >= 0, self.rel(imm), false),
            Bltzl { rs, imm } => self.branch((self.g(rs) as i64) < 0, self.rel(imm), true),
            Bgezl { rs, imm } => self.branch((self.g(rs) as i64) >= 0, self.rel(imm), true),
            Bltzal { rs, imm } | Bltzall { rs, imm } => {
                let taken = (self.g(rs) as i64) < 0;
                self.set(31, self.cur_pc.wrapping_add(8));
                self.branch(taken, self.rel(imm), matches!(op, Bltzall { .. }));
            }
            Bgezal { rs, imm } | Bgezall { rs, imm } => {
                let taken = (self.g(rs) as i64) >= 0;
                self.set(31, self.cur_pc.wrapping_add(8));
                self.branch(taken, self.rel(imm), matches!(op, Bgezall { .. }));
            }
            Tgei { rs, imm } => self.trap((self.g(rs) as i64) >= imm as i64),
            Tgeiu { rs, imm } => self.trap(self.g(rs) >= imm as i64 as u64),
            Tlti { rs, imm } => self.trap((self.g(rs) as i64) < imm as i64),
            Tltiu { rs, imm } => self.trap(self.g(rs) < imm as i64 as u64),
            Teqi { rs, imm } => self.trap(self.g(rs) == imm as i64 as u64),
            Tnei { rs, imm } => self.trap(self.g(rs) != imm as i64 as u64),

            J { target } => {
                let t = (self.cur_pc.wrapping_add(4) & !0x0FFF_FFFF) | target as u64;
                self.branch(true, t, false);
            }
            Jal { target } => {
                let t = (self.cur_pc.wrapping_add(4) & !0x0FFF_FFFF) | target as u64;
                self.set(31, self.cur_pc.wrapping_add(8));
                self.branch(true, t, false);
            }
            Beq { rs, rt, imm } => self.branch(self.g(rs) == self.g(rt), self.rel(imm), false),
            Bne { rs, rt, imm } => self.branch(self.g(rs) != self.g(rt), self.rel(imm), false),
            Blez { rs, imm } => self.branch((self.g(rs) as i64) <= 0, self.rel(imm), false),
            Bgtz { rs, imm } => self.branch((self.g(rs) as i64) > 0, self.rel(imm), false),
            Beql { rs, rt, imm } => self.branch(self.g(rs) == self.g(rt), self.rel(imm), true),
            Bnel { rs, rt, imm } => self.branch(self.g(rs) != self.g(rt), self.rel(imm), true),
            Blezl { rs, imm } => self.branch((self.g(rs) as i64) <= 0, self.rel(imm), true),
            Bgtzl { rs, imm } => self.branch((self.g(rs) as i64) > 0, self.rel(imm), true),

            Addi { rs, rt, imm } => match (self.g(rs) as i32).checked_add(imm as i32) {
                Some(v) => self.set(rt, v as i64 as u64),
                None => self.exception(EXC_OV, false),
            },
            Addiu { rs, rt, imm } => self.set(rt, s32((self.g(rs) as u32).wrapping_add(imm as i32 as u32))),
            Slti { rs, rt, imm } => self.set(rt, ((self.g(rs) as i64) < imm as i64) as u64),
            Sltiu { rs, rt, imm } => self.set(rt, (self.g(rs) < imm as i64 as u64) as u64),
            Andi { rs, rt, imm } => self.set(rt, self.g(rs) & imm as u16 as u64),
            Ori { rs, rt, imm } => self.set(rt, self.g(rs) | imm as u16 as u64),
            Xori { rs, rt, imm } => self.set(rt, self.g(rs) ^ imm as u16 as u64),
            Lui { rt, imm } => self.set(rt, s32((imm as u16 as u32) << 16)),
            Daddi { rs, rt, imm } => match (self.g(rs) as i64).checked_add(imm as i64) {
                Some(v) => self.set(rt, v as u64),
                None => self.exception(EXC_OV, false),
            },
            Daddiu { rs, rt, imm } => self.set(rt, self.g(rs).wrapping_add(imm as i64 as u64)),

            Lb { rs, rt, imm } | Lbu { rs, rt, imm } => {
                let va = self.addr(rs, imm);
                let pa = self.pa(va, 1, false);
                if let Some(pa) = self.mem(pa) {
                    let b = bus.read8(pa);
                    self.set(rt, if matches!(op, Lb { .. }) { b as i8 as i64 as u64 } else { b as u64 });
                }
            }
            Lh { rs, rt, imm } | Lhu { rs, rt, imm } => {
                let va = self.addr(rs, imm);
                let pa = self.pa(va, 2, false);
                if let Some(pa) = self.mem(pa) {
                    let h = bus.read16(pa);
                    self.set(rt, if matches!(op, Lh { .. }) { h as i16 as i64 as u64 } else { h as u64 });
                }
            }
            Lw { rs, rt, imm } => {
                if let Some(v) = self.load32(bus, self.addr(rs, imm)) {
                    self.set(rt, s32(v));
                }
            }
            Lwu { rs, rt, imm } => {
                if let Some(v) = self.load32(bus, self.addr(rs, imm)) {
                    self.set(rt, v as u64);
                }
            }
            Ll { rs, rt, imm } => {
                let va = self.addr(rs, imm);
                if let Some(v) = self.load32(bus, va) {
                    self.set(rt, s32(v));
                    self.llbit = true;
                    self.cop0.lladdr = self.cop0.translate(va, false).unwrap_or(0) >> 4;
                }
            }
            Ld { rs, rt, imm } => {
                if let Some(v) = self.load64(bus, self.addr(rs, imm)) {
                    self.set(rt, v);
                }
            }
            Lld { rs, rt, imm } => {
                let va = self.addr(rs, imm);
                if let Some(v) = self.load64(bus, va) {
                    self.set(rt, v);
                    self.llbit = true;
                    self.cop0.lladdr = self.cop0.translate(va, false).unwrap_or(0) >> 4;
                }
            }
            Lwl { rs, rt, imm } => {
                let va = self.addr(rs, imm);
                if let Some(m) = self.load32(bus, va & !3) {
                    let shift = 8 * (va & 3) as u32;
                    let mask = u32::MAX << shift;
                    self.set(rt, s32((self.g(rt) as u32 & !mask) | (m << shift)));
                }
            }
            Lwr { rs, rt, imm } => {
                let va = self.addr(rs, imm);
                if let Some(m) = self.load32(bus, va & !3) {
                    let shift = 8 * (3 - (va & 3)) as u32;
                    let mask = u32::MAX >> shift;
                    self.set(rt, s32((self.g(rt) as u32 & !mask) | (m >> shift)));
                }
            }
            Ldl { rs, rt, imm } => {
                let va = self.addr(rs, imm);
                if let Some(m) = self.load64(bus, va & !7) {
                    let shift = 8 * (va & 7) as u32;
                    let mask = u64::MAX << shift;
                    self.set(rt, (self.g(rt) & !mask) | (m << shift));
                }
            }
            Ldr { rs, rt, imm } => {
                let va = self.addr(rs, imm);
                if let Some(m) = self.load64(bus, va & !7) {
                    let shift = 8 * (7 - (va & 7)) as u32;
                    let mask = u64::MAX >> shift;
                    self.set(rt, (self.g(rt) & !mask) | (m >> shift));
                }
            }
            Sb { rs, rt, imm } => {
                let va = self.addr(rs, imm);
                let pa = self.pa(va, 1, true);
                if let Some(pa) = self.mem(pa) {
                    bus.write8(pa, self.g(rt) as u8);
                }
            }
            Sh { rs, rt, imm } => {
                let va = self.addr(rs, imm);
                let pa = self.pa(va, 2, true);
                if let Some(pa) = self.mem(pa) {
                    bus.write16(pa, self.g(rt) as u16);
                }
            }
            Sw { rs, rt, imm } => {
                let v = self.g(rt) as u32;
                self.store32(bus, self.addr(rs, imm), v);
            }
            Sd { rs, rt, imm } => {
                let v = self.g(rt);
                self.store64(bus, self.addr(rs, imm), v);
            }
            Sc { rs, rt, imm } => {
                if self.llbit {
                    let v = self.g(rt) as u32;
                    if self.store32(bus, self.addr(rs, imm), v).is_some() {
                        self.set(rt, 1);
                    }
                } else {
                    self.set(rt, 0);
                }
            }
            Scd { rs, rt, imm } => {
                if self.llbit {
                    let v = self.g(rt);
                    if self.store64(bus, self.addr(rs, imm), v).is_some() {
                        self.set(rt, 1);
                    }
                } else {
                    self.set(rt, 0);
                }
            }
            Swl { rs, rt, imm } => {
                let va = self.addr(rs, imm);
                if let Some(m) = self.load32(bus, va & !3) {
                    let shift = 8 * (va & 3) as u32;
                    let mask = u32::MAX >> shift;
                    let v = (m & !mask) | ((self.g(rt) as u32) >> shift);
                    self.store32(bus, va & !3, v);
                }
            }
            Swr { rs, rt, imm } => {
                let va = self.addr(rs, imm);
                if let Some(m) = self.load32(bus, va & !3) {
                    let shift = 8 * (3 - (va & 3)) as u32;
                    let mask = u32::MAX << shift;
                    let v = (m & !mask) | ((self.g(rt) as u32) << shift);
                    self.store32(bus, va & !3, v);
                }
            }
            Sdl { rs, rt, imm } => {
                let va = self.addr(rs, imm);
                if let Some(m) = self.load64(bus, va & !7) {
                    let shift = 8 * (va & 7) as u32;
                    let mask = u64::MAX >> shift;
                    let v = (m & !mask) | (self.g(rt) >> shift);
                    self.store64(bus, va & !7, v);
                }
            }
            Sdr { rs, rt, imm } => {
                let va = self.addr(rs, imm);
                if let Some(m) = self.load64(bus, va & !7) {
                    let shift = 8 * (7 - (va & 7)) as u32;
                    let mask = u64::MAX << shift;
                    let v = (m & !mask) | (self.g(rt) << shift);
                    self.store64(bus, va & !7, v);
                }
            }
            Cache { .. } => {}

            Mfc0 { rt, rd } => self.set(rt, s32(self.cop0.read(rd) as u32)),
            Dmfc0 { rt, rd } => self.set(rt, self.cop0.read(rd)),
            Mtc0 { rt, rd } => self.cop0.write(rd, s32(self.g(rt) as u32)),
            Dmtc0 { rt, rd } => self.cop0.write(rd, self.g(rt)),
            Tlbr => self.cop0.tlb_read(),
            Tlbwi => {
                let i = self.cop0.index;
                self.cop0.tlb_write(i);
            }
            Tlbwr => {
                let i = self.cop0.random;
                self.cop0.tlb_write(i);
            }
            Tlbp => self.cop0.tlb_probe(),
            Eret => {
                if self.cop0.status & STATUS_ERL != 0 {
                    self.cop0.status &= !STATUS_ERL;
                    self.set_pc(self.cop0.error_epc);
                } else {
                    self.cop0.status &= !STATUS_EXL;
                    self.set_pc(self.cop0.epc);
                }
                self.llbit = false;
                self.exc_taken = true; // control moved: the block ends
            }

            Mfc1 { .. } | Dmfc1 { .. } | Cfc1 { .. } | Mtc1 { .. } | Dmtc1 { .. } | Ctc1 { .. }
            | Bc1 { .. } | Fpu { .. } | Lwc1 { .. } | Ldc1 { .. } | Swc1 { .. } | Sdc1 { .. } => {
                self.exec_cop1(op, word, bus)
            }
            Unknown(_) => self.unimplemented_op(word),
        }
    }
}
