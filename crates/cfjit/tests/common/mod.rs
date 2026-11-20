// Shared by the recompiler tests: a machine with a program in RAM, and a
// random instruction generator.
#![allow(dead_code)]

use cfinterp::{Bus, Cpu};
use n64rom::Rom;
use n64rt::{Executor, Interp, N64Bus};

pub const PROG: u32 = 0x8010_0000;

pub fn rom() -> Rom {
    let mut b = vec![0u8; 0x2000];
    b[0..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    Rom::from_bytes(b).unwrap()
}

/// A CPU at `PROG` with `words` there; r16 points at RAM for loads/stores.
pub fn machine(words: &[u32], regs: &[u64; 32]) -> (Cpu, N64Bus) {
    let mut bus = N64Bus::new(rom());
    for (i, w) in words.iter().enumerate() {
        bus.write32((PROG & 0x1FFF_FFFF) + 4 * i as u32, *w);
    }
    let mut cpu = Cpu::new();
    cpu.block_irq = true;
    cpu.gpr = *regs;
    cpu.gpr[0] = 0;
    cpu.gpr[16] = 0xFFFF_FFFF_8001_0000;
    cpu.set_pc(PROG as i32 as i64 as u64);
    (cpu, bus)
}

/// Runs `blocks` blocks with each engine from identical machines and
/// asserts identical CPU state, device state and RAM after every block.
pub fn same_in_both(words: &[u32], regs: &[u64; 32], blocks: usize, what: &str) {
    same_in_both_with(&mut cfjit::Jit::new(), words, regs, blocks, what);
}

/// As `same_in_both`, reusing `jit` (its blocks are forgotten first: the
/// program at `PROG` is new).
pub fn same_in_both_with(jit: &mut cfjit::Jit, words: &[u32], regs: &[u64; 32], blocks: usize, what: &str) {
    jit.forget_blocks();
    let (mut ci, mut bi) = machine(words, regs);
    let (mut cj, mut bj) = machine(words, regs);
    for k in 0..blocks {
        let ni = Interp.run_block(&mut ci, &mut bi, u64::MAX).insns;
        let nj = jit.run_block(&mut cj, &mut bj, u64::MAX).insns;
        assert_eq!(ni, nj, "{what}: block {k}: instruction count");
        assert_eq!(ci.state_bytes(), cj.state_bytes(), "{what}: block {k}: cpu state");
        assert_eq!(bi.state_bytes(), bj.state_bytes(), "{what}: block {k}: device state");
        assert!(bi.rdram == bj.rdram, "{what}: block {k}: RAM");
    }
}

pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    pub fn pick<T: Copy>(&mut self, xs: &[T]) -> T {
        xs[(self.next() % xs.len() as u64) as usize]
    }
    pub fn regs(&mut self) -> [u64; 32] {
        let mut r = [0u64; 32];
        for x in r.iter_mut().skip(1) {
            *x = match self.next() % 4 {
                0 => self.next() as u32 as i32 as i64 as u64, // sign-extended 32-bit
                1 => self.next() % 64,
                _ => self.next(),
            };
        }
        r
    }
}

/// A random instruction from the integer, load/store (base r16, never
/// written by these ops' rt... except by chance, which the comparison
/// tolerates), branch and COP1 move families.
pub fn random_word(r: &mut Rng) -> u32 {
    let reg = |r: &mut Rng| {
        let x = (r.next() % 31) as u32 + 1;
        if x == 16 {
            17
        } else {
            x
        }
    };
    let imm = |r: &mut Rng| (r.next() as u16) as u32;
    let special = [
        0x00, 0x02, 0x03, 0x04, 0x06, 0x07, 0x10, 0x11, 0x12, 0x13, 0x18, 0x19, 0x1A, 0x1B, 0x1C, 0x1D, 0x1E, 0x1F, 0x20, 0x21, 0x22,
        0x23, 0x24, 0x25, 0x26, 0x27, 0x2A, 0x2B, 0x2C, 0x2D, 0x2E, 0x2F, 0x38, 0x3A, 0x3B, 0x3C, 0x3E, 0x3F, 0x14, 0x16, 0x17,
    ];
    match r.next() % 7 {
        0 | 6 => (reg(r) << 21) | (reg(r) << 16) | (reg(r) << 11) | (((r.next() % 32) as u32) << 6) | r.pick(&special),
        1 => (r.pick(&[0x08u32, 0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F, 0x18, 0x19]) << 26) | (reg(r) << 21) | (reg(r) << 16) | imm(r),
        2 => {
            (r.pick(&[0x20u32, 0x21, 0x23, 0x24, 0x25, 0x27, 0x37, 0x28, 0x29, 0x2B, 0x3F, 0x22, 0x26, 0x2A, 0x2E]) << 26)
                | (16 << 21)
                | (reg(r) << 16)
                | (imm(r) & 0x0FFF)
        }
        3 => (r.pick(&[0x04u32, 0x05, 0x06, 0x07, 0x14, 0x15]) << 26) | (reg(r) << 21) | (reg(r) << 16) | (imm(r) & 0x000F),
        4 => (0x01 << 26) | (reg(r) << 21) | (r.pick(&[0u32, 1, 2, 3, 0x10, 0x11]) << 16) | (imm(r) & 0x000F),
        _ => r.pick(&[0x4400_0000u32, 0x4480_0000]) | (reg(r) << 16) | ((r.next() % 32) as u32) << 11,
    }
}

/// No branch in a delay slot: the VR4300 leaves that undefined and real
/// code never does it, so the engines need not agree on it.
pub fn fix_slots(w: &mut [u32]) {
    for i in 1..w.len() {
        if vr4300::decode(w[i - 1]).is_branch() && vr4300::decode(w[i]).is_branch() {
            w[i] = 0;
        }
    }
}

/// A random program: straight-line code, sometimes ending in a jump.
pub fn random_program(r: &mut Rng) -> Vec<u32> {
    let n = 1 + (r.next() % 12) as usize;
    let mut w: Vec<u32> = (0..n).map(|_| random_word(r)).collect();
    fix_slots(&mut w);
    // Land somewhere harmless after: nops all the way.
    w.extend(std::iter::repeat_n(0, 80));
    w
}

pub fn run_interp(cpu: &mut Cpu, bus: &mut N64Bus) -> u64 {
    Interp.run_block(cpu, bus, u64::MAX).insns
}

pub fn read32(bus: &mut N64Bus, va: u32) -> u32 {
    bus.read32(va & 0x1FFF_FFFF)
}
