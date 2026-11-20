//! Recompiles the game's MIPS code to native code with Cranelift, block by
//! block, and runs it as an `n64rt::Executor`.
//!
//! The interpreter is the oracle: anything not emitted natively calls the
//! interpreter's own code for that instruction, and a block's results must
//! equal the interpreter's, bit for bit.

mod ctx;
mod discover;
mod emit;
mod helpers;
mod verify;

pub use ctx::JitCtx;
pub use discover::discover;
pub use verify::Verify;
pub use emit::{block_shape, emits_natively, BlockFn, Compiler, Insn};

use cfinterp::Cpu;
use n64rt::bus::{CODE_LINE_BITS, RDRAM_SIZE};
use n64rt::{Executor, Interp, N64Bus};
use std::collections::HashMap;

struct Compiled {
    code: BlockFn,
    /// The words it was compiled from, to tell whether code really changed.
    words: Vec<u32>,
    pa: usize,
}

pub struct Jit {
    compiler: Compiler,
    /// Compiled blocks by guest start address (looked up, never iterated).
    blocks: HashMap<u32, Compiled>,
    /// Block start addresses per code line (looked up, never iterated as a map).
    lines: HashMap<u32, Vec<u32>>,
    /// Blocks run through the interpreter (code outside RDRAM).
    pub interpreted_blocks: u64,
    /// Blocks dropped because their code changed.
    pub invalidated_blocks: u64,
    /// Blocks the interpreter finished because code changed under them.
    pub handed_over: u64,
    /// Blocks compiled by `precompile`.
    pub precompiled: u64,
}

impl Default for Jit {
    fn default() -> Self {
        Self::new()
    }
}

/// The physical RDRAM address of a kseg0/kseg1 code address, if it is one.
pub(crate) fn code_pa(va: u64) -> Option<usize> {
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
        Jit {
            compiler: Compiler::new(),
            blocks: HashMap::new(),
            lines: HashMap::new(),
            interpreted_blocks: 0,
            invalidated_blocks: 0,
            handed_over: 0,
            precompiled: 0,
        }
    }

    /// Blocks compiled so far.
    pub fn compiled_blocks(&self) -> u64 {
        self.compiler.compiled()
    }

    /// Instructions emitted natively / as helper calls, over all blocks.
    pub fn insn_counts(&self) -> (u64, u64) {
        (self.compiler.native_insns, self.compiler.helper_insns)
    }

    /// Finds the game's code from its entry point and compiles all of it now,
    /// before the first frame. Returns how many blocks it compiled.
    pub fn precompile(&mut self, bus: &mut N64Bus, entry: u32) -> u64 {
        let end = entry.wrapping_add(0x10_0000).min(0x8000_0000 + RDRAM_SIZE as u32);
        let starts: Vec<u64> = discover(&bus.rdram, &[entry], (entry, end))
            .into_iter()
            .map(|a| a as i32 as i64 as u64)
            .filter(|pc| !self.blocks.contains_key(&(*pc as u32)))
            .collect();
        let before = self.compiler.compiled();
        let shapes: Vec<Vec<Insn>> = starts.iter().map(|&pc| Self::shape(pc, bus)).collect();
        let codes = self.compiler.compile_many(&shapes);
        for ((pc, insns), code) in starts.iter().zip(&shapes).zip(codes) {
            self.install(*pc, insns, code, bus);
        }
        self.precompiled = self.compiler.compiled() - before;
        self.precompiled
    }

    /// A recompiler whose native stores journal what they overwrite.
    pub(crate) fn journaling() -> Jit {
        let mut j = Jit::new();
        j.compiler.journal = true;
        j
    }

    pub(crate) fn plant_addu_as_subu(&mut self, on: bool) {
        self.compiler.plant_addu_as_subu = on;
        self.forget_blocks();
    }

    /// Forgets every compiled block (the code at those addresses changed).
    pub fn forget_blocks(&mut self) {
        self.blocks.clear();
        self.lines.clear();
    }

    fn word(rdram: &[u8], pa: usize) -> u32 {
        u32::from_be_bytes(rdram[pa..pa + 4].try_into().unwrap())
    }

    fn shape(pc: u64, bus: &N64Bus) -> Vec<Insn> {
        let rdram = &bus.rdram;
        block_shape(pc, |a| code_pa(a).map(|pa| Self::word(rdram, pa)))
    }

    fn block(&mut self, pc: u64, bus: &mut N64Bus) -> BlockFn {
        let key = pc as u32;
        if let Some(c) = self.blocks.get(&key) {
            return c.code;
        }
        let insns = Self::shape(pc, bus);
        let code = self.compiler.compile(&insns);
        self.install(pc, &insns, code, bus);
        code
    }

    /// Records a compiled block and marks its code lines.
    fn install(&mut self, pc: u64, insns: &[Insn], code: BlockFn, bus: &mut N64Bus) {
        let key = pc as u32;
        let pa = code_pa(pc).expect("checked by the caller");
        let words: Vec<u32> = insns.iter().map(|i| i.word).collect();
        let first = pa >> CODE_LINE_BITS;
        let last = (pa + 4 * words.len().max(1) - 1) >> CODE_LINE_BITS;
        for line in first..=last {
            bus.code_lines[line] = 1;
            self.lines.entry(line as u32).or_default().push(key);
        }
        self.blocks.insert(key, Compiled { code, words, pa });
    }

    /// Drops the blocks whose code changed in the lines written since the
    /// last look, and marks the lines of the rest again.
    fn revalidate(&mut self, bus: &mut N64Bus) {
        let dirty = std::mem::take(&mut bus.dirty_lines);
        for line in dirty {
            let Some(keys) = self.lines.remove(&line) else { continue };
            let mut keep = Vec::new();
            for key in keys {
                let Some(c) = self.blocks.get(&key) else { continue };
                let same = c.words.iter().enumerate().all(|(i, w)| Self::word(&bus.rdram, c.pa + 4 * i) == *w);
                if same {
                    keep.push(key);
                } else {
                    self.blocks.remove(&key);
                    self.invalidated_blocks += 1;
                }
            }
            if !keep.is_empty() {
                bus.code_lines[line as usize] = 1;
                self.lines.insert(line, keep);
            }
        }
    }
}

impl Executor for Jit {
    fn run_block(&mut self, cpu: &mut Cpu, bus: &mut N64Bus) -> u64 {
        let pc = cpu.pc();
        if code_pa(pc).is_none() {
            self.interpreted_blocks += 1;
            return Interp.run_block(cpu, bus);
        }
        if !bus.dirty_lines.is_empty() {
            self.revalidate(bus);
        }
        let f = self.block(pc, bus);
        let start = cpu.cycles;
        let mut ctx = JitCtx {
            cpu,
            bus,
            rdram: bus.rdram.as_mut_ptr(),
            code_lines: bus.code_lines.as_ptr(),
            branch_target: 0,
            interp_rest: 0,
        };
        // SAFETY: the context points at the live machine for this call only.
        unsafe { f(&mut ctx) };
        if ctx.interp_rest != 0 {
            // Code changed under this block: finish it fetching afresh.
            self.handed_over += 1;
            while cpu.block_pos != 0 {
                cpu.step(bus);
                bus.io_sync(cpu.cycles);
            }
        }
        // As the interpreter does after its last instruction.
        bus.io_sync(cpu.cycles);
        cpu.cycles - start
    }
}
