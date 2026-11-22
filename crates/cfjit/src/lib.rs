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
mod mem;
mod verify;

pub use ctx::JitCtx;
pub use discover::discover;
pub use verify::Verify;
pub use emit::{block_shape, emits_natively, BlockFn, Compiler, Insn, CODE_ARENA};

use cfinterp::Cpu;
use n64rt::bus::{CODE_LINE_BITS, RDRAM_SIZE};
use n64rt::{Executor, Interp, N64Bus, Ran};
use std::collections::HashMap;

struct Compiled {
    code: BlockFn,
    /// The words it was compiled from, to tell whether code really changed.
    words: Vec<u32>,
    pa: usize,
}

/// Start-up compiling in progress: the blocks found, and how many are done.
pub struct Precompile {
    starts: Vec<u64>,
    done: usize,
}

impl Precompile {
    pub fn total(&self) -> usize {
        self.starts.len()
    }

    pub fn done(&self) -> usize {
        self.done
    }
}

pub struct Jit {
    compiler: Compiler,
    /// Compiled kseg0 code by RDRAM word index, for the lookup on every
    /// block. Only kseg0: code depends on its virtual address (links, branch
    /// targets, EPC), so a kseg1 alias has its own block, found in `blocks`.
    table: Vec<Option<BlockFn>>,
    /// Run several blocks per call when nothing happens between them.
    pub chain: bool,
    /// Whether the loop (top, last instruction) may be idle: such loops go
    /// back to the frame loop, which skips idle loops.
    loops: HashMap<(u32, u32), bool>,
    /// Compiled blocks by guest start address (looked up, never iterated).
    blocks: HashMap<u32, Compiled>,
    /// Block start addresses per code line (looked up, never iterated as a map).
    lines: HashMap<u32, Vec<u32>>,
    /// Blocks run through the interpreter (code outside RDRAM).
    pub interpreted_blocks: u64,
    /// Instructions recompiled code handed to the interpreter one at a time.
    pub helper_insns: u64,
    /// Blocks dropped because their code changed.
    pub invalidated_blocks: u64,
    /// Blocks the interpreter finished because code changed under them.
    pub handed_over: u64,
    /// Blocks compiled by `precompile`.
    pub precompiled: u64,
    /// Times the code memory was rebuilt with only the live blocks.
    pub rebuilds: u64,
    /// The arena size for the next rebuild.
    arena: usize,
}

/// Room kept free in the arena for one more block (a block is at most a
/// few tens of KB; compiling it alone costs a fresh page-aligned segment).
const BLOCK_ROOM: usize = 1 << 20;

impl Default for Jit {
    fn default() -> Self {
        Self::new()
    }
}

/// Whether a code address is in kseg0 (the segment the block table holds).
fn is_kseg0(pc: u64) -> bool {
    (pc as u32) & 0xE000_0000 == 0x8000_0000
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
            table: vec![None; RDRAM_SIZE / 4],
            chain: false,
            loops: HashMap::new(),
            blocks: HashMap::new(),
            lines: HashMap::new(),
            interpreted_blocks: 0,
            helper_insns: 0,
            invalidated_blocks: 0,
            handed_over: 0,
            precompiled: 0,
            rebuilds: 0,
            arena: CODE_ARENA,
        }
    }

    /// Blocks compiled so far.
    pub fn compiled_blocks(&self) -> u64 {
        self.compiler.compiled()
    }

    /// Block start addresses held in the per-line lists (bounded by the
    /// blocks that exist, however often code changes).
    pub fn tracked_block_keys(&self) -> usize {
        self.lines.values().map(|v| v.len()).sum()
    }

    /// Instructions emitted natively / as helper calls, over all blocks.
    pub fn insn_counts(&self) -> (u64, u64) {
        (self.compiler.native_insns, self.compiler.helper_insns)
    }

    /// The recompiler as the game runs it: blocks chained between the
    /// boundaries where the frame loop has work.
    pub fn chained() -> Jit {
        let mut j = Jit::new();
        j.chain = true;
        j
    }

    /// Finds the game's code from its entry point and compiles all of it now,
    /// before the first frame. Returns how many blocks it compiled.
    pub fn precompile(&mut self, bus: &mut N64Bus, entry: u32) -> u64 {
        let mut job = self.precompile_start(bus, entry);
        let all = job.total();
        self.precompile_some(bus, &mut job, all.max(1));
        self.precompiled
    }

    /// Finds the game's code from its entry point, to compile in slices
    /// with `precompile_some` (a window draws between them).
    pub fn precompile_start(&mut self, bus: &mut N64Bus, entry: u32) -> Precompile {
        let end = entry.wrapping_add(0x10_0000).min(0x8000_0000 + RDRAM_SIZE as u32);
        let starts: Vec<u64> = discover(&bus.rdram, &[entry], (entry, end))
            .into_iter()
            .map(|a| a as i32 as i64 as u64)
            .filter(|pc| !self.blocks.contains_key(&(*pc as u32)))
            .collect();
        self.precompiled = 0;
        Precompile { starts, done: 0 }
    }

    /// Compiles up to `n` more blocks of `job`; true when all are done.
    pub fn precompile_some(&mut self, bus: &mut N64Bus, job: &mut Precompile, n: usize) -> bool {
        let to = (job.done + n.max(1)).min(job.starts.len());
        let starts = &job.starts[job.done..to];
        let before = self.compiler.compiled();
        let shapes: Vec<Vec<Insn>> = starts.iter().map(|&pc| Self::shape(pc, bus)).collect();
        let codes = self.compiler.compile_many(&shapes);
        for ((pc, insns), code) in starts.iter().zip(&shapes).zip(codes) {
            self.install(*pc, insns, code, bus);
        }
        self.precompiled += self.compiler.compiled() - before;
        job.done = to;
        job.done == job.starts.len()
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
        for (&key, c) in &self.blocks {
            if is_kseg0(key as u64) {
                self.table[c.pa / 4] = None;
            }
        }
        self.blocks.clear();
        self.lines.clear();
        self.loops.clear();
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
        let (used, size) = self.compiler.code_bytes();
        if used + BLOCK_ROOM > size {
            self.rebuild(bus);
        }
        let insns = Self::shape(pc, bus);
        let code = self.compiler.compile(&insns);
        self.install(pc, &insns, code, bus);
        code
    }

    /// Compiles the live blocks again, together, into fresh code memory and
    /// frees the old: code that keeps changing leaves its dead blocks there.
    /// Only called where no compiled code is running.
    fn rebuild(&mut self, bus: &mut N64Bus) {
        let mut live: Vec<(u32, Vec<u32>)> = self.blocks.iter().map(|(&k, c)| (k, c.words.clone())).collect();
        live.sort_unstable_by_key(|(k, _)| *k);
        // The shapes from the words each block was compiled from: the same
        // blocks, only their memory moves.
        let shapes: Vec<Vec<Insn>> = live
            .iter()
            .map(|(k, words)| {
                let pc = *k as i32 as i64 as u64;
                block_shape(pc, |a| words.get((a.wrapping_sub(pc) / 4) as usize).copied())
            })
            .collect();
        let mut fresh = Compiler::with_arena(self.arena);
        fresh.journal = self.compiler.journal;
        fresh.plant_addu_as_subu = self.compiler.plant_addu_as_subu;
        let codes = fresh.compile_many(&shapes);
        fresh.count = self.compiler.count;
        fresh.native_insns = self.compiler.native_insns;
        fresh.helper_insns = self.compiler.helper_insns;
        let old = std::mem::replace(&mut self.compiler, fresh);
        self.forget_blocks();
        // SAFETY: every pointer to the old code was in the maps and table
        // just cleared, and no block is running: rebuilds happen between blocks.
        unsafe { old.free() };
        for (((pc, _), insns), code) in live.iter().zip(&shapes).zip(codes) {
            self.install(*pc as i32 as i64 as u64, insns, code, bus);
        }
        self.rebuilds += 1;
        // Live code past half the arena: give the next one more room.
        let (used, size) = self.compiler.code_bytes();
        if used * 2 > size {
            self.arena = size * 2;
        }
    }

    /// Bytes of code memory in use, and the current arena's size.
    pub fn code_bytes(&self) -> (usize, usize) {
        self.compiler.code_bytes()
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
            let keys = self.lines.entry(line as u32).or_default();
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
        self.blocks.insert(key, Compiled { code, words, pa });
        if is_kseg0(pc) {
            self.table[pa / 4] = Some(code);
        }
    }

    /// Drops the blocks whose code changed in the lines written since the
    /// last look, and marks the lines of the rest again.
    pub(crate) fn revalidate(&mut self, bus: &mut N64Bus) {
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
                    if let Some(c) = self.blocks.remove(&key) {
                        if is_kseg0(key as u64) {
                            self.table[c.pa / 4] = None;
                        }
                    }
                    self.loops.clear();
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

impl Jit {
    /// Whether the loop from `top` to `slot` could be an idle loop (then the
    /// frame loop should see its boundary).
    fn maybe_idle(&mut self, top: u32, slot: u32, bus: &N64Bus) -> bool {
        *self.loops.entry((top, slot)).or_insert_with(|| {
            let words: Vec<u32> = (top..=slot)
                .step_by(4)
                .map(|va| code_pa(va as i32 as i64 as u64).map_or(0x7C00_0000, |pa| Self::word(&bus.rdram, pa)))
                .collect();
            n64rt::idle::analyze(top, &words).is_some()
        })
    }

    /// Runs one compiled block; returns (instructions, stop the chain).
    fn one(&mut self, cpu: &mut Cpu, bus: &mut N64Bus) -> (u64, bool) {
        let pc = cpu.pc();
        if !bus.dirty_lines.is_empty() {
            self.revalidate(bus);
        }
        let cached = if is_kseg0(pc) { code_pa(pc).and_then(|pa| self.table[pa / 4]) } else { None };
        let f = match cached {
            Some(f) => f,
            None => self.block(pc, bus),
        };
        let start = cpu.cycles;
        let mut ctx = JitCtx {
            cpu,
            bus,
            rdram: bus.rdram.as_mut_ptr(),
            code_lines: bus.code_lines.as_ptr(),
            branch_target: 0,
            interp_rest: 0,
            stop: 0,
            helper_insns: 0,
        };
        // SAFETY: the context points at the live machine for this call only.
        unsafe { f(&mut ctx) };
        self.helper_insns += ctx.helper_insns;
        let mut stop = ctx.stop != 0;
        if ctx.interp_rest != 0 {
            // Code changed under this block: finish it fetching afresh.
            self.handed_over += 1;
            stop = true;
            while cpu.block_pos != 0 {
                cpu.step(bus);
                bus.io_sync(cpu.cycles);
            }
        }
        // As the interpreter does after its last instruction.
        bus.io_sync(cpu.cycles);
        (cpu.cycles - start, stop)
    }
}

impl Executor for Jit {
    fn run_block(&mut self, cpu: &mut Cpu, bus: &mut N64Bus, limit: u64) -> Ran {
        // The first boundary the frame loop would act on: an event, the end
        // of the frame, or Count reaching Compare (fixed now: after the
        // match, "until compare" wraps around).
        let deadline = limit.min(bus.next_event().unwrap_or(u64::MAX)).min(cpu.cycles + cpu.cycles_until_compare());
        let mut total = 0;
        loop {
            let pc = cpu.pc();
            let top = pc as u32;
            if code_pa(pc).is_none() {
                self.interpreted_blocks += 1;
                let r = Interp.run_block(cpu, bus, limit);
                return Ran { insns: total + r.insns, ..r };
            }
            let (n, stop) = self.one(cpu, bus);
            total += n;
            let done = Ran { insns: total, last_top: top, last_insns: n as u32 };
            if !self.chain || stop || cpu.cycles >= deadline || !bus.dirty_lines.is_empty() {
                return done;
            }
            // A jump back up into a loop that could be idle: let the frame
            // loop see it (it skips idle loops).
            let slot = top.wrapping_add(4 * (n as u32).saturating_sub(1));
            let next = cpu.pc() as u32;
            if next <= slot && slot - next < 64 && self.maybe_idle(next, slot, bus) {
                return done;
            }
        }
    }
}
