# Milestone 2: Recompiled to Native Code, Full Speed — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The game's MIPS code is translated to native x86-64 with Cranelift when the game starts, runs at full speed (60 fps with headroom on the user's Ryzen 3900X), and produces exactly the same machine state, frame for frame, as the reference interpreter.

**Architecture:** At boot the recompiler finds the game's code in the 1 MB boot segment (recon: every executed instruction lies in `0x80000180..0x800A415C`; no code overlays in 4000 frames) and compiles it block by block into native functions. A block is straight-line code ending after a branch's delay slot (or at an instruction that must end a block, or after 64 instructions). Guest registers stay in the `Cpu` struct; native code does integer arithmetic, branches and RDRAM loads/stores inline and calls Rust helpers (the interpreter's own code) for everything else. A dispatcher runs block after block, delivering interrupts and events only at block boundaries. The interpreter gets the same block-boundary rule, so the two engines can be compared on whole frames, and a verify mode compares them block by block.

**Tech Stack:** Rust 1.88 (do not upgrade), Cranelift 0.120.2 (`cranelift-codegen`, `-frontend`, `-jit`, `-module`, `-native`; checked to build with 1.88), existing crates from milestone 1.

**Spec:** `cfrecomp/docs/superpowers/specs/2026-11-19-clayfighter-recomp-design.md`

**Deviations from the spec, on purpose (the user is told at hand-off):**
1. *libultra is not replaced.* The spec wanted libultra's OS replaced by Rust coroutines so recompiled code could switch threads. With block-level dispatch, a thread switch is just the game's own exception handler doing `eret` to a saved PC, and every such PC is a block start (interrupts only arrive between blocks). The game's own OS runs recompiled, nothing host-side schedules anything, and the determinism goal the replacement served is met.
2. *No code file on disk.* Code is compiled in memory at start-up (the user's "seconds, no compiler" requirement); blocks the start-up analysis missed are compiled the first time they run. A cache file adds nothing at this size.
3. *Interrupts are taken at block boundaries*, in both engines, not between any two instructions. Timing stays a pure function of the instruction count.

## Global Constraints

- Windows 11 x86-64. Rust 1.88 (`rust-version = "1.88"`, resolver 3); never upgrade the toolchain. Cargo at `%USERPROFILE%\.cargo\bin`.
- Work on branch `cfrecomp-m2` in worktree `C:\Users\admin\Desktop\Monogame\pj2-cfrecomp-m2` (made from `cfrecomp-m1`). pj2 has no remote; never push.
- MIT for our code; dependencies MIT / Apache-2.0 / BSD / zlib only (Cranelift is Apache-2.0 WITH LLVM-exception: allowed).
- Nothing from the ROM committed: no ROM bytes, no game instruction words in tests, no screenshots, WAVs or dumps. ROM tests read `CF_ROM`, are `#[ignore]`d, and fail without it.
- Determinism: same ROM + same inputs = same `state_hash()` in both engines. No host time, thread scheduling, HashMap iteration order or address-dependent behaviour may reach emulated state. Native code must produce bit-identical results to the interpreter (the interpreter is the oracle).
- Use the Write tool for files containing apostrophes (the bash tool's heredocs break on them). Python edit scripts must write UTF-8 with `newline='\n'`.
- Commits: one per task, `feat(cfrecomp): ...` / `perf(cfrecomp): ...`, ending `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- Never open windows or send input on the desktop as a test. Long game runs in the foreground with a timeout.

## Review Focus

1. **Code the start-up analysis never saw** (an indirect jump into a computed address, a jump table it could not read): compiled when first reached, counted, and still identical to the interpreter. Test in Task 6.
2. **The game writing over code that has been compiled** (self-modifying code or a data write into a code page): the stale native blocks are dropped and the new code runs correctly. Test in Task 4.
3. **An exception in the middle of a block** (address error, TLB miss, reserved instruction, syscall, FPU exception): the block stops at the faulting instruction with exactly the interpreter's state (EPC, BD, registers, cycle count). Tests in Tasks 2 and 4.
4. **A device register read in the middle of a block, just after an event fell due** (SP done, AI buffer finished, VI): it sees the same value the interpreter would. Test in Task 2.
5. **A long run in the window**: no growth in memory from recompiling (blocks are compiled once; invalidated blocks are freed or bounded) and no slowdown over time. Test in Task 7 (memory and speed printed over a 5000-frame headless run).

---

## File Structure

```
cfrecomp/crates/
  cfinterp/src/lib.rs        + block-boundary interrupt rule, exec_one() for helpers
  n64rt/src/lib.rs           + Engine (Interp | Jit | Verify), dispatcher hookup, VI as an event
  n64rt/src/bus.rs           + Event::Vi, code-page bitmap, events-before-I/O
  cfjit/Cargo.toml           new crate
  cfjit/src/lib.rs           Jit: block cache, compile(), run_block()
  cfjit/src/ctx.rs           JitCtx (raw pointers handed to native code), offsets
  cfjit/src/helpers.rs       extern "C" helpers: interpret one instruction, slow load/store, sync time
  cfjit/src/emit.rs          MIPS -> Cranelift IR for one block
  cfjit/src/discover.rs      start-up code discovery (recursive descent over the boot segment)
  cfjit/src/verify.rs        journaled per-block comparison against the interpreter
  cfjit/tests/ops.rs         per-instruction native-vs-interpreter tests (seeded random states)
  cfjit/tests/blocks.rs      block boundaries, delay slots, exceptions, invalidation
  n64rt/tests/rom.rs         + engine equality, verify-mode run, speed (ignored, CF_ROM)
  cfgame/src/main.rs         --interpret / --verify flags; JIT by default
```

Dependencies: **`cfjit` depends on `cfinterp` and `n64rt`** (it needs the `Cpu` and the `N64Bus`). `n64rt` exposes the hook (`Machine::run_frame_with(&mut dyn Executor)`) and stays free of Cranelift; `cfgame` wires `cfjit::Jit` in.

---

### Task 1: Block-boundary interrupts in the interpreter, VI as an event, `exec_one`

**Files:** Modify `crates/cfinterp/src/lib.rs`, `crates/n64rt/src/lib.rs`, `crates/n64rt/src/bus.rs`, `crates/n64rt/src/vi.rs`; Test `crates/cfinterp/tests/cpu.rs`, `crates/n64rt/tests/hw.rs`, `crates/n64rt/tests/rom.rs`.

**Interfaces:**
- Produces:
  - `Cpu::block_pos: u32` (instructions since the current block began); `pub const BLOCK_MAX: u32 = 64`.
  - Rule (the definition both engines share): a block ends after (a) the delay slot of any branch or jump, taken or not; (b) a not-taken branch-likely (its slot is skipped); (c) `SYSCALL`, `BREAK`, `ERET`, any instruction that raised an exception, any unimplemented instruction; (d) the `BLOCK_MAX`th instruction. Exception entry and `ERET` start a new block. `Cpu::step` checks interrupts only when `block_pos == 0`.
  - `Cpu::exec_one(&mut self, bus: &mut impl Bus, pc: u64, word: u32, in_delay: bool) -> ExecOutcome` where `pub enum ExecOutcome { Next, Branch { target: u64, likely_skip: bool }, Exception }` runs exactly one instruction with `cur_pc`/`cur_delay` set, without touching `pc`/`next_pc` for non-branching ops, and ticks time once. The JIT's helpers call it.
  - `Event::Vi` scheduled by `run_frame` at the frame's VI line (replaces the inline `vi_at` check); handled like other events.
- [ ] **Step 1: Failing tests.** cpu.rs: `interrupt_waits_for_the_block_boundary` (IE+IM2 set; a branch at instruction 4 of the block; the bus interrupt is raised while instruction 2 runs → it is taken only after the delay slot, with `epc` = the branch target, and no instruction of the block is interrupted); `block_ends_at_64_instructions`; `syscall_ends_a_block`; `exec_one_matches_step` (seeded random 2000 single-instruction cases: `exec_one` on a clone equals `step` on another, registers and cycles). hw.rs: `vi_interrupt_is_an_event` (schedule at a line, raised at exactly that cycle). rom.rs: existing tests keep passing (title frame may move a few frames: re-measure and update `TITLE_FRAME` in `cfgame/tests/milestone1.rs` only if the logo frame changed, with a screenshot check).
- [ ] **Step 2: Run, see them fail.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test --workspace` and `CF_ROM=... cargo test --release -p n64rt -p cfgame -- --ignored` → all pass.
- [ ] **Step 5: Commit** `feat(cfrecomp): interrupts at block boundaries; VI as an event`.

### Task 2: `cfjit` skeleton — every instruction through a helper

**Files:** Create `crates/cfjit/{Cargo.toml,src/lib.rs,src/ctx.rs,src/helpers.rs,src/emit.rs}`, `crates/cfjit/tests/blocks.rs`; Modify `crates/n64rt/src/lib.rs` (Executor hook, events before I/O).

**Interfaces:**
- Consumes: `Cpu::exec_one`, `ExecOutcome`, `BLOCK_MAX`, `Machine`, `N64Bus`.
- Produces:
  - `pub trait Executor { fn run_block(&mut self, m: &mut MachineParts) -> u64 /* instructions run */; }` in n64rt, with `MachineParts { cpu: &mut Cpu, bus: &mut N64Bus }`; `Machine::run_frame_with(&mut self, pads, exec: &mut dyn Executor) -> FrameOut`. The frame loop: at each block boundary, check interrupts (via a zero-instruction `cpu.take_interrupt(bus) -> bool`), run due events, idle-skip, then `exec.run_block`. `Machine::run_frame` = `run_frame_with(Interp)` where `Interp` steps until `block_pos == 0`.
  - `N64Bus::io_sync(&mut self, now: u64)`: sets `now`, runs due events; called by every slow-path (non-RDRAM) access helper before touching a device.
  - `pub struct Jit` with `Jit::new() -> Jit`, `impl Executor for Jit`. Blocks cached by guest start address in a `Vec<Option<CompiledBlock>>` indexed `(pa - 0x180) / 4` over the boot segment plus a `HashMap<u32, CompiledBlock>` for anything else (lookup only, never iterated).
  - `#[repr(C)] pub struct JitCtx { cpu: *mut Cpu, bus: *mut N64Bus, rdram: *mut u8, code_pages: *const u8, done: u32 /* instructions run so far in this block */, stop: u32 /* nonzero: leave the block now */ }`.
  - Native block signature `extern "C" fn(*mut JitCtx)`. In this task every instruction is emitted as `call helper_exec(ctx, pc, word, in_delay)`; branches compute their outcome through the helper's return value; the block writes the final `pc`/`next_pc` into the Cpu.
- [ ] **Step 1: Failing tests** (blocks.rs, using a test bus like cfinterp's): `jit_block_equals_interpreter_block` over 500 seeded random straight-line-plus-branch programs (registers, RDRAM, cycles, pc equal after one block each engine); `exception_mid_block_stops_there` (a `syscall` at instruction 3 → EPC, cycles and registers equal the interpreter's); `io_read_mid_block_sees_due_event` (an `lw` of SP_STATUS at cycle t+1 after an SpDone at t → same value as the interpreter).
- [ ] **Step 2: Run, see them fail.**
- [ ] **Step 3: Implement.** Cranelift: `cranelift_native::builder()`, `opt_level=speed`, `JITModule`, one function per block, `module.finalize_definitions()` after each batch.
- [ ] **Step 4: Run tests**, then the ROM equality test: `engines_agree_frame_by_frame` (rom.rs: Interp vs Jit, 300 frames, `state_hash` equal after every frame; on the first mismatch print the frame).
- [ ] **Step 5: Commit** `feat(cfrecomp): cfjit runs the game block by block`.

### Task 3: Native integer arithmetic and branches

**Files:** Modify `crates/cfjit/src/emit.rs`; Test `crates/cfjit/tests/ops.rs`.

**Interfaces:**
- Produces: inline IR for every integer op in `vr4300::Op` except multiply/divide by zero corner cases may call a helper (`MULT/MULTU/DIV/DIVU/DMULT/DMULTU/DDIV/DDIVU` call helpers in this task), loads of `gpr[n]` / stores back via `offset_of!(Cpu, gpr)`, `$zero` never written, 32-bit results sign-extended, `ADD/ADDI/SUB/DADD/DADDI/DSUB` overflow → helper raising EXC_OV, shifts, `LUI`, `SLT*`, all branches and jumps including likely forms and linking forms, delay slots (branch condition evaluated before the slot), `JR/JALR` to computed targets. Time: `done` incremented by the emitter's static count; `helper_sync(ctx, n)` before any helper call so the helper sees exact cycles.
- [ ] **Step 1: Failing tests:** `each_integer_op_matches_the_interpreter`: for every integer `Op` variant, 1000 seeded random register states, a one-op block (plus `jr` epilogue) native vs interpreter: all GPRs, HI/LO, pc, cycles, exception state equal. `delay_slot_sees_old_branch_operands` (slot overwrites the compared register). `likely_not_taken_skips_slot_natively`. `jalr_link_and_target`.
- [ ] **Step 2: Run, see them fail** (until the emitter covers them they fall back to helpers: make the test assert the op was emitted natively via a per-op counter `Jit::native_ops`).
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** unit tests and `engines_agree_frame_by_frame`.
- [ ] **Step 5: Commit** `feat(cfrecomp): native integer ops and branches`.

### Task 4: Native RDRAM loads and stores; code-page invalidation

**Files:** Modify `crates/cfjit/src/emit.rs`, `crates/cfjit/src/helpers.rs`, `crates/n64rt/src/bus.rs`; Test `crates/cfjit/tests/ops.rs`, `crates/cfjit/tests/blocks.rs`.

**Interfaces:**
- Produces: inline fast path for `LB/LBU/LH/LHU/LW/LWU/LD/SB/SH/SW/SD` (and `LWC1/SWC1/LDC1/SDC1` moving raw bits): when the address is in kseg0/kseg1, aligned, and its physical address is below `RDRAM_SIZE`, access `rdram` directly (big-endian, via byte swaps); otherwise call `helper_load*/helper_store*` (which use the interpreter's translate, faults, and `io_sync`). Stores also test `code_pages[pa >> 12]`; if set, call `helper_code_write` (drops every compiled block whose words in that page changed, marks the bitmap, sets `stop` if the running block itself changed). `LWL/LWR/SWL/SWR/LDL/LDR/SDL/SDR/LL/SC/LLD/SCD` call helpers.
  - `N64Bus::code_pages: Vec<u8>` (one byte per 4 KB page of 8 MB), set by the JIT when it compiles a block; PI and SP DMA writes into a marked page also call the JIT's invalidation (through a `dirty_pages: Vec<u32>` the dispatcher drains before the next block).
- [ ] **Step 1: Failing tests:** `loads_and_stores_match_the_interpreter` (seeded, aligned and misaligned, kseg0/kseg1, RDRAM and device addresses); `misaligned_load_raises_adel_like_the_interpreter`; `tlb_mapped_load_takes_the_slow_path_and_faults_identically`; `store_into_compiled_code_recompiles_it` (a block, then a store overwriting its 2nd instruction with a different op, then the block runs the new op); `dma_over_compiled_code_recompiles_it`.
- [ ] **Step 2: Run, see them fail.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** unit tests and `engines_agree_frame_by_frame`.
- [ ] **Step 5: Commit** `feat(cfrecomp): native RDRAM access and code invalidation`.

### Task 5: Verify mode

**Files:** Create `crates/cfjit/src/verify.rs`; Modify `crates/cfjit/src/lib.rs`, `crates/cfgame/src/main.rs`; Test `crates/n64rt/tests/rom.rs`.

**Interfaces:**
- Produces: `pub struct Verify` (`impl Executor`): before each block snapshots the `Cpu`, runs the native block with every RDRAM write journaled (address, old, new), undoes the writes, restores the `Cpu`, runs the interpreter to the same block end with its writes journaled, compares registers, COP0, FPU, cycles and both journals, then keeps the interpreter's result. Blocks that touched a device (any `io_sync` during either run) are run interpreter-only and counted as `unverifiable`. On a mismatch: print the block address, its disassembly, and the first differing field, and count it. `cfgame --verify`.
- [ ] **Step 1: Failing test:** rom.rs `verify_mode_finds_no_mismatch` (1000 frames, `mismatches == 0`, `verified_blocks > 100_000`); and `verify_catches_a_planted_codegen_bug` (a test-only switch that miscompiles `ADDU` as `SUBU` → mismatches > 0).
- [ ] **Step 2: Run, see them fail.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run.**
- [ ] **Step 5: Commit** `feat(cfrecomp): verify mode checks every native block against the interpreter`.

### Task 6: Start-up discovery and up-front compilation

**Files:** Create `crates/cfjit/src/discover.rs`; Modify `crates/cfjit/src/lib.rs`; Test `crates/cfjit/tests/blocks.rs`, `crates/n64rt/tests/rom.rs`.

**Interfaces:**
- Produces: `pub fn discover(rdram: &[u8], entry: u32, vectors: &[u32]) -> Vec<u32>` (block start addresses): recursive descent from the entry point and the exception vector `0x80000180`, following branch targets, fall-throughs, `JAL` targets and their return addresses, and `JR` jump tables recognised by the `lui/addiu/sll/addu/lw/jr` pattern with a bounded table read (stop at the first entry outside the segment). `Jit::precompile(&mut self, rdram, entry)` compiles every discovered block before frame 1. Stats: `precompiled`, `compiled_late` (first reached at run time), compile time.
- [ ] **Step 1: Failing tests:** synthetic programs: `discovery_follows_calls_and_returns`, `discovery_reads_a_jump_table`, `discovery_stops_at_data` (a word that is not a valid instruction ends the path); rom.rs `most_code_is_compiled_before_it_runs` (after 4000 frames with the Start/A press script from recon: `compiled_late / (precompiled + compiled_late) < 0.10`, printed both numbers) and `late_blocks_still_agree` (engines equal over those 4000 frames).
- [ ] **Step 2: Run, see them fail.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run.** Print start-up compile time (target < 3 s).
- [ ] **Step 5: Commit** `feat(cfrecomp): compile the game's code at start-up`.

### Task 7: Speed — idle skip in the dispatcher, native FPU if needed, measured

**Files:** Modify `crates/n64rt/src/lib.rs` (idle skip at block granularity), `crates/cfjit/src/emit.rs`; Test `crates/n64rt/tests/rom.rs`.

**Interfaces:**
- Produces: the milestone-1 idle-skip rules applied by the frame loop at block boundaries (an idle loop is a block whose last instruction's branch returns to its own start, analysed by the existing `IdleCache`); native single and double `ADD/SUB/MUL/DIV/MOV/NEG/ABS/C.cond/CVT` (with the interpreter's canonical-NaN rule and FCR31 cause bits) **only if** the measurement in Step 4 shows FPU helpers above 10% of frame time. Block chaining (a block jumping straight into its known successor without returning to the dispatcher) **only if** dispatch overhead is above 15%.
- [ ] **Step 1: Failing test:** rom.rs `jit_runs_at_full_speed_with_headroom`: 1000 headless frames (no renderer) at ≥ 120 frames/s on this machine (twice real time, leaving room for rendering and audio); prints frames/s, instructions/s, compiled block count and resident memory at frames 1000 and 5000 (`long_run_does_not_grow`: block count and memory at 5000 within 5% of 1000).
- [ ] **Step 2: Run, see it fail or pass;** record the numbers.
- [ ] **Step 3: Implement** the measured needs (profile first with a sampling histogram of block addresses; ledger every optimization with its measured gain).
- [ ] **Step 4: Run** the speed test and `engines_agree_frame_by_frame` + `verify_mode_finds_no_mismatch` again (no optimization may break equality).
- [ ] **Step 5: Commit** `perf(cfrecomp): full speed`.

### Task 8: JIT by default; milestone check

**Files:** Modify `crates/cfgame/src/main.rs`, `crates/cfgame/src/window.rs`, `crates/cfgame/tests/milestone1.rs`, `cfrecomp/README.md`; Create `crates/cfgame/tests/milestone2.rs`.

**Interfaces:**
- Produces: `cfgame` runs the JIT by default; `--interpret` selects the interpreter, `--verify` verify mode; the run summary prints the engine, precompiled/late blocks and compile time.
- [ ] **Step 1: Failing test** `milestone2.rs::recompiled_game_matches_and_runs_full_speed`: JIT and interpreter `state_hash` equal at frames 300 and 1000; the title screen check from milestone 1 passes under the JIT (picture, sound); headless speed ≥ 60 frames/s with rendering at scale 2.
- [ ] **Step 2: Run, see it fail.**
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the whole workspace and every ROM test; plant one fault (miscompile `SLL`) and confirm `engines_agree_frame_by_frame` and the milestone test fail, then revert.
- [ ] **Step 5: Commit** `feat(cfrecomp): milestone 2, recompiled at full speed`.
