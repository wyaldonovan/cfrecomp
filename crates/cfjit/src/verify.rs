//! Verify mode: every native block checked against the interpreter, live.
//!
//! The interpreter runs the block first with RAM writes journaled. Blocks
//! that touch a device, change code, or have an event fall due inside them
//! cannot be replayed, so the interpreter's result stands. Otherwise its
//! writes are undone, the CPU restored, the native block runs (its stores
//! journaled too), and CPU state and every written byte are compared. The
//! interpreter's result is what the game keeps.

use crate::{block_shape, code_pa, Jit};
use cfinterp::{Cpu, BLOCK_MAX};
use n64rt::{Executor, Interp, N64Bus, Ran};
use std::collections::BTreeMap;

pub struct Verify {
    jit: Jit,
    pub verified: u64,
    pub unverifiable: u64,
    pub mismatches: u64,
}

impl Default for Verify {
    fn default() -> Self {
        Self::new()
    }
}

impl Verify {
    pub fn new() -> Verify {
        Verify { jit: Jit::journaling(), verified: 0, unverifiable: 0, mismatches: 0 }
    }

    /// Tests only: miscompile ADDU, to prove a codegen bug is caught.
    pub fn plant_addu_as_subu(&mut self, on: bool) {
        self.jit.plant_addu_as_subu(on);
    }

    fn report(&self, pc: u64, bus: &N64Bus, what: &str) {
        if self.mismatches > 20 {
            return;
        }
        eprintln!("verify: block {:08X} differs: {what}", pc as u32);
        let insns = block_shape(pc, |a| code_pa(a).map(|pa| u32::from_be_bytes(bus.rdram[pa..pa + 4].try_into().unwrap())));
        for i in insns {
            eprintln!("  {:08X} {:08X} {}", i.pc as u32, i.word, vr4300::disasm(i.pc as u32, i.word));
        }
    }
}

/// The first CPU state word that differs, as "word N: a vs b".
fn first_diff(a: &[u8], b: &[u8]) -> String {
    for (i, (x, y)) in a.chunks(8).zip(b.chunks(8)).enumerate() {
        if x != y {
            let (x, y) = (u64::from_le_bytes(x.try_into().unwrap()), u64::from_le_bytes(y.try_into().unwrap()));
            let name = if i < 32 { format!("gpr {i}") } else { format!("state word {i}") };
            return format!("{name}: interpreter {x:016X}, native {y:016X}");
        }
    }
    "lengths".into()
}

impl Executor for Verify {
    fn run_block(&mut self, cpu: &mut Cpu, bus: &mut N64Bus, limit: u64) -> Ran {
        let pc = cpu.pc();
        let top = pc as u32;
        // Writes since the last block may have changed compiled code: settle
        // that first, so only a block that itself writes code goes unchecked.
        if !bus.dirty_lines.is_empty() {
            self.jit.revalidate(bus);
        }
        let event_soon = bus.next_event().is_some_and(|t| t <= cpu.cycles + BLOCK_MAX as u64 + 2);
        if code_pa(pc).is_none() || event_soon {
            self.unverifiable += 1;
            return Interp.run_block(cpu, bus, limit);
        }
        let snap = cpu.clone();
        bus.io_touched = false;
        bus.journal = Some(Vec::new());
        let ran = Interp.run_block(cpu, bus, limit);
        let n_i = ran.insns;
        let jour_i = bus.journal.take().unwrap_or_default();
        if bus.io_touched || !bus.dirty_lines.is_empty() {
            self.unverifiable += 1;
            return ran;
        }
        let cpu_i = cpu.clone();
        let mut final_i: BTreeMap<u32, u8> = BTreeMap::new();
        for (a, _) in &jour_i {
            final_i.insert(*a, bus.rdram[*a as usize]);
        }
        for (a, old) in jour_i.iter().rev() {
            bus.rdram[*a as usize] = *old;
        }
        *cpu = snap;

        bus.journal = Some(Vec::new());
        let n_n = self.jit.run_block(cpu, bus, limit).insns;
        let jour_n = bus.journal.take().unwrap_or_default();
        let mut problem = None;
        if n_i != n_n {
            problem = Some(format!("instruction count: interpreter {n_i}, native {n_n}"));
        } else if cpu.state_bytes() != cpu_i.state_bytes() {
            problem = Some(first_diff(&cpu_i.state_bytes(), &cpu.state_bytes()));
        } else {
            let mut originals: BTreeMap<u32, u8> = BTreeMap::new();
            for (a, old) in jour_n.iter().rev() {
                originals.insert(*a, *old);
            }
            for (a, _) in jour_i.iter().rev() {
                originals.entry(*a).or_insert(0);
            }
            for &a in originals.keys() {
                let want = final_i.get(&a).copied().unwrap_or_else(|| originals[&a]);
                if bus.rdram[a as usize] != want {
                    problem = Some(format!("RAM {:08X}: interpreter {want:02X}, native {:02X}", 0x8000_0000 | a, bus.rdram[a as usize]));
                    break;
                }
            }
        }
        match problem {
            None => self.verified += 1,
            Some(what) => {
                self.mismatches += 1;
                self.report(pc, bus, &what);
                // Keep the interpreter's result.
                for (a, old) in jour_n.iter().rev() {
                    bus.rdram[*a as usize] = *old;
                }
                for (a, v) in &final_i {
                    bus.rdram[*a as usize] = *v;
                }
                *cpu = cpu_i;
            }
        }
        Ran { insns: n_i, last_top: top, last_insns: n_i as u32 }
    }
}
