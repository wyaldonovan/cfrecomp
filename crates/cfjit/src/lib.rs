//! Recompiles the game's MIPS code to native code with Cranelift, block by
//! block, and runs it as an `n64rt::Executor`.
//!
//! The interpreter is the oracle: anything not emitted natively calls the
//! interpreter's own code for that instruction, and a block's results must
//! equal the interpreter's, bit for bit.

mod ctx;
mod emit;
mod helpers;

pub use ctx::JitCtx;
pub use emit::{block_shape, emits_natively, BlockFn, Compiler, Insn};

use cfinterp::Cpu;
use n64rt::bus::RDRAM_SIZE;
use n64rt::{Executor, Interp, N64Bus};
use std::collections::HashMap;

pub struct Jit {
    compiler: Compiler,
    /// Compiled blocks by guest start address (looked up, never iterated).
    blocks: HashMap<u32, BlockFn>,
    /// Blocks run through the interpreter (code outside RDRAM).
    pub interpreted_blocks: u64,
}

impl Default for Jit {
    fn default() -> Self {
        Self::new()
    }
}

/// The physical RDRAM address of a kseg0/kseg1 code address, if it is one.
fn code_pa(va: u64) -> Option<usize> {
    let v = va as u32;
    if (va as i64) != (v as i32 as i64) || v & 3 != 0 {
        return None;
    }
    match v {
        0x8000_0000..=0xBFFF_FFFF => {
            let pa = (v & 0x1FFF_FFFF) as usize;
            (pa + 4 <= RDRAM_SIZE).then_some(pa)
        }
        _ => None,
    }
}

impl Jit {
    pub fn new() -> Jit {
        Jit { compiler: Compiler::new(), blocks: HashMap::new(), interpreted_blocks: 0 }
    }

    /// Blocks compiled so far.
    pub fn compiled_blocks(&self) -> u64 {
        self.compiler.compiled()
    }

    /// Instructions emitted natively / as helper calls, over all blocks.
    pub fn insn_counts(&self) -> (u64, u64) {
        (self.compiler.native_insns, self.compiler.helper_insns)
    }

    /// Forgets every compiled block (the code at those addresses changed).
    pub fn forget_blocks(&mut self) {
        self.blocks.clear();
    }

    fn block(&mut self, pc: u64, rdram: &[u8]) -> BlockFn {
        let key = pc as u32;
        if let Some(f) = self.blocks.get(&key) {
            return *f;
        }
        let insns = block_shape(pc, |a| code_pa(a).map(|pa| u32::from_be_bytes(rdram[pa..pa + 4].try_into().unwrap())));
        let f = self.compiler.compile(&insns);
        self.blocks.insert(key, f);
        f
    }
}

impl Executor for Jit {
    fn run_block(&mut self, cpu: &mut Cpu, bus: &mut N64Bus) -> u64 {
        let pc = cpu.pc();
        if code_pa(pc).is_none() {
            self.interpreted_blocks += 1;
            return Interp.run_block(cpu, bus);
        }
        let f = self.block(pc, &bus.rdram);
        let start = cpu.cycles;
        let mut ctx = JitCtx { cpu, bus, branch_target: 0 };
        // SAFETY: the context points at the live machine for this call only.
        unsafe { f(&mut ctx) };
        // As the interpreter does after its last instruction.
        bus.io_sync(cpu.cycles);
        cpu.cycles - start
    }
}
