// Shared by the CPU and FPU test files.
#![allow(dead_code)]
use cfinterp::{Bus, Cpu};

/// 1 MB of flat RAM at physical address 0, big-endian.
pub struct TestBus {
    pub ram: Vec<u8>,
    pub irq: bool,
}

impl TestBus {
    pub fn new() -> Self {
        TestBus { ram: vec![0; 1 << 20], irq: false }
    }
    pub fn put(&mut self, pa: u32, words: &[u32]) {
        for (i, w) in words.iter().enumerate() {
            let a = pa as usize + i * 4;
            self.ram[a..a + 4].copy_from_slice(&w.to_be_bytes());
        }
    }
    pub fn word(&self, pa: u32) -> u32 {
        let a = pa as usize;
        u32::from_be_bytes(self.ram[a..a + 4].try_into().unwrap())
    }
}

impl Bus for TestBus {
    fn read8(&mut self, pa: u32) -> u8 {
        self.ram[pa as usize]
    }
    fn read16(&mut self, pa: u32) -> u16 {
        let a = pa as usize;
        u16::from_be_bytes(self.ram[a..a + 2].try_into().unwrap())
    }
    fn read32(&mut self, pa: u32) -> u32 {
        self.word(pa)
    }
    fn read64(&mut self, pa: u32) -> u64 {
        ((self.word(pa) as u64) << 32) | self.word(pa + 4) as u64
    }
    fn write8(&mut self, pa: u32, v: u8) {
        self.ram[pa as usize] = v;
    }
    fn write16(&mut self, pa: u32, v: u16) {
        let a = pa as usize;
        self.ram[a..a + 2].copy_from_slice(&v.to_be_bytes());
    }
    fn write32(&mut self, pa: u32, v: u32) {
        self.put(pa, &[v]);
    }
    fn write64(&mut self, pa: u32, v: u64) {
        self.put(pa, &[(v >> 32) as u32, v as u32]);
    }
    fn interrupt_pending(&self) -> bool {
        self.irq
    }
}

pub fn cpu_at_reset() -> Cpu {
    let mut cpu = Cpu::new();
    cpu.set_pc(0xFFFF_FFFF_8000_0000);
    cpu
}

/// A CPU at 0x80000000 with `words` there, run for `steps` instructions.
pub fn run(words: &[u32], steps: usize) -> (Cpu, TestBus) {
    let mut bus = TestBus::new();
    bus.put(0, words);
    let mut cpu = cpu_at_reset();
    for _ in 0..steps {
        cpu.step(&mut bus);
    }
    (cpu, bus)
}

// Tiny assembler helpers for readable tests.
pub fn i(op: u32, rs: u32, rt: u32, imm: i16) -> u32 {
    (op << 26) | (rs << 21) | (rt << 16) | (imm as u16 as u32)
}
pub fn r(rs: u32, rt: u32, rd: u32, sa: u32, funct: u32) -> u32 {
    (rs << 21) | (rt << 16) | (rd << 11) | (sa << 6) | funct
}
pub const T0: u32 = 8;
pub const T1: u32 = 9;
pub const T2: u32 = 10;
pub const T3: u32 = 11;
pub const AT: u32 = 1;
pub fn addiu(rt: u32, rs: u32, imm: i16) -> u32 {
    i(0x09, rs, rt, imm)
}
pub fn lui(rt: u32, imm: u16) -> u32 {
    i(0x0F, 0, rt, imm as i16)
}
pub fn ori(rt: u32, rs: u32, imm: u16) -> u32 {
    i(0x0D, rs, rt, imm as i16)
}
pub const SYSCALL: u32 = 0x0000_000C;
pub const ERET: u32 = 0x4200_0018;
pub const NOP: u32 = 0;
