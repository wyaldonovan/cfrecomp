# Milestone 1: Boots to the Title Screen (Interpreter) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Clay Fighter: Sculptor's Cut boots from the user's own ROM, under our VR4300 interpreter, and reaches its title screen with picture and sound, in a window and headless.

**Architecture:** A reference interpreter runs the game's own code, including its own libultra, on emulated N64 hardware (CPU, COP0, COP1, RDRAM, MI/VI/PI/SI/AI/SP/DP registers, PIF). RSP tasks are replaced at command level: F3DEX 1.21 display lists become draw batches rendered by wgpu at an internal resolution; libultra audio command lists are run in Rust and their output goes to the speakers through the AI. All timing comes from executed-instruction counts, never the wall clock.

**Tech Stack:** Rust 1.88 (do not upgrade), Cargo workspace resolver 3, `sha2`, `wgpu`, `winit 0.30`, `gilrs 0.11`, `cpal 0.15`, `pollster`, `serde`+`toml`.

**Spec:** `cfrecomp/docs/superpowers/specs/2026-11-19-clayfighter-recomp-design.md`

**Deviation from the spec, on purpose:** the spec's milestone 1 says "libultra replaced". In this plan the interpreter runs the game's *own* libultra on emulated hardware instead. The interpreter is the oracle that milestone 2 checks the recompiled code and the libultra replacement against, so it must not depend on that replacement. The replacement is milestone 2's first task.

## Global Constraints

- Windows 11 x86-64. Rust 1.88 (`rust-version = "1.88"` in `[workspace.package]`, `resolver = "3"`); do not upgrade the toolchain. Cargo is at `%USERPROFILE%\.cargo\bin`; prepend it to PATH in PowerShell.
- Licence MIT for our code. Dependencies only MIT / Apache-2.0 / BSD / zlib.
- Nothing from the ROM is committed: no ROM bytes, no screenshots, no WAVs, no RAM dumps. `orig/`, `build/`, `out/`, `target/` are git-ignored. Tests that need the ROM read it from env `CF_ROM` and are `#[ignore]`d; they are run with `cargo test -- --ignored` and **fail** (not skip) when `CF_ROM` is unset.
- The user's ROM: `E:\roms\n64\Clay Fighter - Sculptor's Cut (USA)\Clay Fighter - Sculptor's Cut (USA).z64` (16 MB, `.z64`, header name `Clayfighter SC`, code `NC2E`, entry `0x80000400`, boot chip CIC-6102: CRC32 of bytes `0x40..0x1000` = `0x90BB6CB5`).
- No host time or host thread scheduling may affect anything the game can observe. Same ROM + same inputs = same RAM, bit for bit.
- Commits: one per task, conventional style `feat(cfrecomp): ...`, ending with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. pj2 has no remote; never push.
- Never open windows, grab focus or send key presses on the user's desktop as a test. Automated verification is headless only; the windowed run is for the user.
- Long runs of the game binary run in the foreground with a timeout, never unbounded in the background.

## Review Focus

1. **A ROM in `.v64` or `.n64` byte order, a different game, or a bad dump:** byte orders are converted silently; anything else is refused with a message naming the expected game and code `NC2E`, never a panic. Test in Task 1.
2. **An instruction or register access we have not implemented:** logged once with its PC and the instruction word (or the register address), raised as the real hardware would (reserved instruction exception / open-bus read), and counted, so the milestone check can require zero. Never silently treated as a no-op. Tests in Tasks 3 and 5.
3. **No controller plugged in, or one unplugged mid-run:** the keyboard always plays as controller 1, and the game always sees controller 1 present. Test in Task 11.
4. **No audio output device, or it disappears:** the game keeps running at full speed, silent; pacing never waits on the audio device. Test in Task 11.
5. **Window minimised or resized to zero:** no crash and no wgpu surface error loop; rendering pauses and resumes. Test in Task 11.

---

## File Structure

```
cfrecomp/
  Cargo.toml                  workspace
  .gitignore                  /target/ /orig/ /build/ /out/
  crates/
    n64rom/src/lib.rs         Rom, Header, Cic, byte order, identity hash
    vr4300/src/lib.rs         re-exports
    vr4300/src/op.rs          Op enum + decode()
    vr4300/src/disasm.rs      disasm() for logs
    cfinterp/src/lib.rs       Cpu, Bus trait, step()
    cfinterp/src/cop0.rs      COP0 registers, exceptions, TLB
    cfinterp/src/fpu.rs       COP1
    cfinterp/tests/cpu.rs     instruction tests
    cfinterp/tests/fpu.rs
    n64rt/src/lib.rs          Machine, FrameOut, run_frame()
    n64rt/src/bus.rs          N64Bus: memory map, Bus impl
    n64rt/src/mi.rs vi.rs pi.rs si.rs ai.rs sp.rs dp.rs pif.rs
    n64rt/src/boot.rs         CIC-6102 boot HLE
    n64rt/src/rsp.rs          OSTask read, ucode identification, dispatch
    n64rt/tests/hw.rs
    n64rt/tests/rom.rs        #[ignore] CF_ROM tests
    rsp_gfx/src/lib.rs        run_task(), DrawList
    rsp_gfx/src/f3dex.rs      F3DEX 1.21 command decoding
    rsp_gfx/src/rdp.rs        RDP command decoding (other modes, tiles, rects)
    rsp_gfx/src/tmem.rs       TMEM loads and texel decoding
    rsp_gfx/tests/gfx.rs
    rsp_audio/src/lib.rs      run_task(), AudioState
    rsp_audio/src/abi.rs      command handlers
    rsp_audio/tests/abi.rs
    render/src/lib.rs         Renderer, render_offscreen()
    render/src/shader.wgsl
    render/src/combiner.rs    color combiner / blender to uniform params
    render/tests/render.rs
    cfgame/src/main.rs        CLI, headless and windowed
    cfgame/src/window.rs      winit + wgpu surface, pacing
    cfgame/src/input.rs       keyboard + gilrs to controller bits
    cfgame/src/audio.rs       cpal output ring
    cfgame/src/png.rs wav.rs  headless outputs
```

Units shared with later milestones (`vr4300::Op`, `cfinterp::Bus`, `n64rt::Machine`, `rsp_gfx::DrawList`) are defined here with the interfaces below; keep them stable.

---

### Task 1: Workspace and ROM loading

**Files:**
- Create: `cfrecomp/Cargo.toml`, `cfrecomp/.gitignore`, `cfrecomp/crates/n64rom/Cargo.toml`, `cfrecomp/crates/n64rom/src/lib.rs`
- Test: `cfrecomp/crates/n64rom/tests/rom.rs`

**Interfaces:**
- Produces:
  - `pub struct Rom` (big-endian bytes inside), `Rom::from_bytes(bytes: Vec<u8>) -> Result<Rom, RomError>`, `Rom::open(path: &Path) -> Result<Rom, RomError>`, `Rom::bytes(&self) -> &[u8]`
  - `pub struct Header { pub name: String, pub code: [u8; 4], pub entry: u32, pub release: u32 }`, `Rom::header(&self) -> Header`
  - `pub enum Cic { Cic6102, Other(u32) }`, `Rom::cic(&self) -> Cic` (CRC32 of `0x40..0x1000`; `0x90BB6CB5` = 6102; CRC32 written inline, no crate)
  - `Rom::identity(&self) -> [u8; 32]` (SHA-256 of the big-endian bytes)
  - `Rom::check_clay_fighter(&self) -> Result<(), RomError>` (code must be `NC2E`)
  - `pub enum RomError { Io(std::io::Error), TooSmall, UnknownByteOrder([u8; 4]), WrongGame { code: [u8; 4], name: String } }` with `Display` naming "Clay Fighter: Sculptor's Cut (USA), code NC2E"

- [ ] **Step 1: Write the failing tests**

```rust
fn synth() -> Vec<u8> { // 0x1000 bytes, big-endian header
    let mut b = vec![0u8; 0x1000];
    b[0..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    b[8..12].copy_from_slice(&0x8000_0400u32.to_be_bytes());
    b[0x20..0x2E].copy_from_slice(b"Clayfighter SC");
    b[0x3B..0x3F].copy_from_slice(b"NC2E");
    b
}
#[test] fn z64_v64_n64_load_the_same() {
    let z = synth();
    let v: Vec<u8> = z.chunks(2).flat_map(|c| [c[1], c[0]]).collect();
    let n: Vec<u8> = z.chunks(4).flat_map(|c| [c[3], c[2], c[1], c[0]]).collect();
    let a = Rom::from_bytes(z.clone()).unwrap();
    assert_eq!(Rom::from_bytes(v).unwrap().bytes(), a.bytes());
    assert_eq!(Rom::from_bytes(n).unwrap().bytes(), a.bytes());
}
#[test] fn header_fields() {
    let h = Rom::from_bytes(synth()).unwrap().header();
    assert_eq!(h.name, "Clayfighter SC"); assert_eq!(&h.code, b"NC2E"); assert_eq!(h.entry, 0x8000_0400);
}
#[test] fn unknown_byte_order_is_an_error() {
    let mut b = synth(); b[0..4].copy_from_slice(&[1, 2, 3, 4]);
    assert!(matches!(Rom::from_bytes(b), Err(RomError::UnknownByteOrder(_))));
}
#[test] fn wrong_game_names_the_expected_one() {
    let mut b = synth(); b[0x3B..0x3F].copy_from_slice(b"NSME");
    let e = Rom::from_bytes(b).unwrap().check_clay_fighter().unwrap_err();
    assert!(e.to_string().contains("NC2E"));
}
#[test] fn too_small() { assert!(matches!(Rom::from_bytes(vec![0x80, 0x37]), Err(RomError::TooSmall))); }
#[test] #[ignore] fn users_rom() {
    let r = Rom::open(std::env::var("CF_ROM").expect("set CF_ROM").as_ref()).unwrap();
    r.check_clay_fighter().unwrap();
    assert!(matches!(r.cic(), Cic::Cic6102));
    assert_eq!(r.bytes().len(), 16 * 1024 * 1024);
}
```

- [ ] **Step 2: Run, verify they fail** — `cargo test -p n64rom` → compile errors (types not defined).
- [ ] **Step 3: Implement** the workspace (`members = ["crates/*"]`, `[workspace.package]` edition 2021, version 0.1.0, licence MIT, rust-version 1.88) and `n64rom` as specified. Byte order from the first word: `80 37 12 40` z64, `37 80 40 12` v64, `40 12 37 80` n64.
- [ ] **Step 4: Run** `cargo test -p n64rom` → 5 passed; `$env:CF_ROM='<path>'; cargo test -p n64rom -- --ignored` → 1 passed.
- [ ] **Step 5: Commit** `feat(cfrecomp): workspace and ROM loading`.

---

### Task 2: VR4300 instruction decoding

**Files:**
- Create: `crates/vr4300/{Cargo.toml,src/lib.rs,src/op.rs,src/disasm.rs}`
- Test: `crates/vr4300/tests/decode.rs`

**Interfaces:**
- Produces: `pub enum Op` with one variant per MIPS III instruction the VR4300 has (integer incl. 64-bit `D*` ops, loads/stores incl. `LWL/LWR/LDL/LDR/SWL/SWR/SDL/SDR/LL/SC/LLD/SCD`, branches incl. `*L` likely forms, `J/JAL/JR/JALR`, `SYSCALL/BREAK`, traps, `SYNC`, `CACHE`, COP0 `MFC0/MTC0/DMFC0/DMTC0/TLBR/TLBWI/TLBWR/TLBP/ERET`, COP1 all formats S/D/W/L, `LWC1/SWC1/LDC1/SDC1/MFC1/MTC1/DMFC1/DMTC1/CFC1/CTC1/BC1F/BC1T/BC1FL/BC1TL`), fields as named struct fields (`rs, rt, rd, sa: u8`, `imm: i16`, `target: u32`), plus `Op::Unknown(u32)`.
- `pub fn decode(word: u32) -> Op`, `pub fn disasm(pc: u32, word: u32) -> String` (lowercase mnemonic, `$reg` names, hex targets).
- `impl Op { pub fn is_branch(&self) -> bool; pub fn is_likely(&self) -> bool }`

- [ ] **Step 1: Write the failing tests** — a table of `(word, expected Op)`: `0x27BDFFE8` = `Addiu{rs:29,rt:29,imm:-24}`; `0x03E00008` = `Jr{rs:31}`; `0x0C000100` = `Jal{target:0x400}`; `0x5040FFFF` = `Beql{rs:2,rt:0,imm:-1}`; `0x0004203C` = `Dsll32{rt:4,rd:4,sa:0}`; `0x46200005` = `AbsD{fs:0,fd:0}` (fmt D); `0x42000018` = `Eret`; `0xFC000000` = `Sd{..}`; `0x7C000000` = `Unknown(0x7C000000)`. Plus `disasm(0x80000400, 0x27BDFFE8) == "addiu $sp, $sp, -24"`.
- [ ] **Step 2: Run** `cargo test -p vr4300` → fails to compile.
- [ ] **Step 3: Implement** `decode` as a match on the primary opcode, then SPECIAL/REGIMM/COP0/COP1 sub-tables.
- [ ] **Step 4: Run** → all pass.
- [ ] **Step 5: Commit** `feat(cfrecomp): VR4300 decoder`.

---

### Task 3: Interpreter integer core, COP0, exceptions, TLB

**Files:**
- Create: `crates/cfinterp/{Cargo.toml,src/lib.rs,src/cop0.rs}`
- Test: `crates/cfinterp/tests/cpu.rs` (a `TestBus` with 1 MB flat RAM at physical 0, defined in the test)

**Interfaces:**
- Consumes: `vr4300::{decode, Op}`.
- Produces:
  - `pub trait Bus { fn read8(&mut self, pa: u32) -> u8; fn read16(..) -> u16; fn read32(..) -> u32; fn read64(..) -> u64; fn write8(&mut self, pa: u32, v: u8); write16; write32; write64; fn interrupt_pending(&self) -> bool; }` (physical addresses; `interrupt_pending` = MI interrupt line, wired to Cause.IP2)
  - `pub struct Cpu { pub gpr: [u64; 32], pub hi: u64, pub lo: u64, pub pc: u64, pub cop0: Cop0, pub fpu: Fpu, pub cycles: u64, pub unimplemented: u32 }`
  - `Cpu::new() -> Cpu`, `Cpu::step(&mut self, bus: &mut impl Bus)` (one instruction plus its delay slot bookkeeping; `cycles += 1` per instruction; Count increments every 2 cycles; Count == Compare raises IP7)
  - `pub fn translate(&mut self, va: u64, write: bool) -> Result<u32, Exception>` (kseg0/kseg1 direct, kuseg/kseg2 through the 32-entry TLB)
- Rules that tests pin: 32-bit results sign-extend to 64 bits; branch delay slots; likely branches skip the slot when not taken; exceptions jump to `0x80000180` (general) or `0x80000000` (TLB refill with EXL=0), set EPC (EPC = branch PC and Cause.BD when in a delay slot) and Status.EXL; `ERET` returns to EPC, clears EXL and LLbit; interrupts taken when `IE && !EXL && !ERL && (IP & IM) != 0`.
- Unknown or unimplemented ops raise a reserved-instruction exception (code 10), increment `unimplemented`, and log once per PC via `log::warn!`-style `eprintln!` with PC and `disasm`.

- [ ] **Step 1: Write the failing tests** — each assembles words into RAM at `0x80000000` (pa 0), runs N steps, asserts registers:
  - `addiu_wraps_at_32_bits`: `lui $t0, 0x8000; addiu $t0, $t0, -1` → `gpr[8] == 0x0000_0000_7FFF_FFFF` (the 32-bit result `0x7FFF_FFFF` is positive, so it sign-extends to zeros)
  - `lui_sign_extends`: `lui $t0, 0x8000` → `gpr[8] == 0xFFFF_FFFF_8000_0000`
  - `delay_slot_runs`: `beq $0,$0,+2; addiu $t1,$0,1; addiu $t2,$0,2; addiu $t3,$0,3` → after 3 steps `t1 == 1`, `t2 == 0`, `t3 == 3`
  - `likely_not_taken_skips_slot`: `beql $0,$at,+2` with `$at=1`, slot `addiu $t1,$0,1` → `t1 == 0`
  - `dsll32_and_daddu`: `addiu $t0,$0,1; dsll32 $t0,$t0,0; daddu $t1,$t0,$t0` → `t1 == 0x2_0000_0000`
  - `lwl_lwr_unaligned`: word `0x11223344` at pa `0x100`, `0x55667788` at `0x104`; with `$t1 = 0x80000000`, `lwl $t0, 0x101($t1); lwr $t0, 0x104($t1)` → `t0 == 0x22334455`
  - `syscall_vectors_and_sets_epc`: `syscall` at `0x80000010` → `pc == 0x80000180`, `cop0.epc == 0x80000010`, `cause.exccode == 8`, EXL set
  - `exception_in_delay_slot_sets_bd`: `j +x; syscall` → `epc` = address of the `j`, Cause.BD set
  - `eret_returns_and_clears_exl`
  - `count_compare_raises_ip7_interrupt`: IE=1, IM7=1, Compare=10, run 21 instructions → `pc == 0x80000180`, `cause.exccode == 0`
  - `unknown_op_is_reserved_instruction`: word `0x7C000000` → exccode 10, `cpu.unimplemented == 1`
  - `tlb_maps_kuseg`: write an entry with TLBWI mapping va `0x0000_0000` to pa `0x0004_0000` (4 KB page), store through it, read pa directly in the bus
- [ ] **Step 2: Run** `cargo test -p cfinterp` → fails.
- [ ] **Step 3: Implement** `Cpu::step` and `Cop0` (Index, Random, EntryLo0/1, Context, PageMask, Wired, BadVAddr, Count, EntryHi, Compare, Status, Cause, EPC, PRId=`0x0B22`, Config, LLAddr, XContext, ErrorEPC) and the TLB.
- [ ] **Step 4: Run** → all pass.
- [ ] **Step 5: Commit** `feat(cfrecomp): VR4300 interpreter core`.

---

### Task 4: Interpreter FPU (COP1)

**Files:**
- Create: `crates/cfinterp/src/fpu.rs`
- Test: `crates/cfinterp/tests/fpu.rs`

**Interfaces:**
- Produces: `pub struct Fpu { pub fgr: [u64; 32], pub fcr31: u32 }`; register view follows Status.FR (FR=0: even/odd pairs hold doubles, 32-bit regs in low/high halves). Rounding mode from FCR31 bits 0-1 (nearest, zero, up, down) used by `CVT.*`, `ROUND/TRUNC/CEIL/FLOOR` per their definitions. Compare ops set FCR31 bit 23. `COP1 unusable` exception (exccode 11, CE=1) when Status.CU1=0.
- **NaN rule:** every arithmetic result that is NaN is replaced by the canonical quiet NaN (`0x7FBF_FFFF` single, `0x7FF7_FFFF_FFFF_FFFF` double, the VR4300's defaults), so results never depend on the host's NaN payloads.
- Unimplemented-operation cases the VR4300 raises (e.g. `CVT.W` of a value out of range, denormal inputs) raise the floating-point exception the hardware raises when FCR31 enables it; otherwise set the cause bits. Log once when it happens; the game is not expected to hit it.

- [ ] **Step 1: Write the failing tests**: `add_s` (1.5 + 2.25 = 3.75 bits `0x40700000`); `mul_d`; `div_by_zero_sets_cause` (FCR31 bit 15 set when enabled=0); `nan_is_canonical` (0.0/0.0 single → `0x7FBF_FFFF`); `cvt_w_s_follows_rounding` (2.5 with RM=nearest → 2, RM=up → 3, RM=zero → 2); `fr0_pairs` (with FR=0, `ldc1 $f0` loads into f0/f1 halves; `mfc1 $t0,$f1` returns the high word); `c_lt_s_and_bc1t` branch taken; `cu1_disabled_raises_exception`.
- [ ] **Step 2: Run** → fails.
- [ ] **Step 3: Implement** in `fpu.rs`, dispatched from `Cpu::step`.
- [ ] **Step 4: Run** `cargo test -p cfinterp` → all pass.
- [ ] **Step 5: Commit** `feat(cfrecomp): VR4300 FPU`.

---

### Task 5: N64 memory map and RCP registers

**Files:**
- Create: `crates/n64rt/{Cargo.toml,src/lib.rs,src/bus.rs,src/mi.rs,src/vi.rs,src/pi.rs,src/si.rs,src/ai.rs,src/sp.rs,src/dp.rs,src/pif.rs}`
- Test: `crates/n64rt/tests/hw.rs`

**Interfaces:**
- Consumes: `cfinterp::{Bus, Cpu}`, `n64rom::Rom`.
- Produces: `pub struct N64Bus { pub rdram: Vec<u8> /* 8 MB allocated, 4 MB reported */, pub dmem: [u8; 0x1000], pub imem: [u8; 0x1000], pub mi: Mi, pub vi: Vi, pub pi: Pi, pub si: Si, pub ai: Ai, pub sp: Sp, pub dp: Dp, pub pif: Pif, pub rom: Rom, pub unmapped: u32 }`, `impl Bus for N64Bus`.
- Map: RDRAM `0x0000_0000..0x003F_FFFF`; RDRAM regs `0x03F0_0000`; SP DMEM/IMEM `0x0400_0000/0x0400_1000`; SP regs `0x0404_0000`, SP PC `0x0408_0000`; DP `0x0410_0000`; MI `0x0430_0000`; VI `0x0440_0000`; AI `0x0450_0000`; PI `0x0460_0000`; RI `0x0470_0000`; SI `0x0480_0000`; cart domain 1 ROM `0x1000_0000`; PIF ROM/RAM `0x1FC0_0000/0x1FC0_07C0`.
- Unmapped reads return 0 and increment `unmapped`, logged once per address; unmapped writes are dropped and counted.
- MI: interrupt mask/intr registers (SP, SI, AI, VI, PI, DP bits 0-5), `interrupt_pending()` = `intr & mask != 0`.
- PI: `PI_DRAM_ADDR`, `PI_CART_ADDR`, `PI_RD_LEN/PI_WR_LEN`; a write to `PI_WR_LEN` copies ROM to RDRAM at once (length+1 bytes) and raises the PI interrupt after `len/2 + 100` cycles (a fixed formula, so it is deterministic). Status busy bit set until then.
- SI: DMA of the 64-byte PIF RAM to/from RDRAM; on SI → PIF write, `Pif::run_joybus()` handles controller commands `0x00/0xFF` (status: controller present, no pak), `0x01` (read buttons from `Pif::pads[port]`); ports 2-4 report "no device" in milestone 1. SI interrupt after a fixed 8000 cycles.
- AI: DRAM addr / length registers with a two-entry queue; `Ai::take_samples(&mut self, rdram: &[u8]) -> Vec<i16>` used by the machine; AI interrupt when a buffer starts; sample rate from `AI_DACRATE` (`48_681_812 / (dacrate + 1)` NTSC).
- VI: registers; `VI_CURRENT` advances from cycles; the VI interrupt is raised by the machine at `VI_INTR` line (Task 6 timing).
- SP: status register semantics (halt, broke, intr, signal 0-7 set/clear bits), DMA DMEM/IMEM ↔ RDRAM; clearing HALT calls back to the machine to run the task (Task 7).
- DP: status register; `DPC_START/END` recorded for tasks that send RDP commands directly.
- Pads: `pub struct PadState { pub buttons: u16, pub x: i8, pub y: i8 }` in standard N64 bit order (A=0x8000, B=0x4000, Z=0x2000, Start=0x1000, D-up 0x0800, D-down 0x0400, D-left 0x0200, D-right 0x0100, L 0x0020, R 0x0010, C-up 0x0008, C-down 0x0004, C-left 0x0002, C-right 0x0001).

- [ ] **Step 1: Write the failing tests**: `rdram_roundtrip_32_and_8`; `pi_dma_copies_rom_and_raises_pi_after_fixed_cycles` (copy 0x100 bytes, interrupt not raised at cycle `len/2 + 99`, raised at `+100`); `mi_mask_gates_interrupt`; `si_controller_status_reports_pad1_present_only`; `si_read_buttons_returns_pad_state` (set `pads[0].buttons = 0x9000` → bytes `0x90 0x00` in the reply); `unmapped_read_is_zero_and_counted`; `sp_status_set_clear_bits` (writing set-signal-2 then clear-signal-2).
- [ ] **Step 2: Run** `cargo test -p n64rt` → fails.
- [ ] **Step 3: Implement** the bus and devices. Event timing goes through `pub struct Scheduler { events: Vec<(u64 /*cycle*/, Event)> }` in `lib.rs`, checked after each CPU step against `cpu.cycles`.
- [ ] **Step 4: Run** → all pass.
- [ ] **Step 5: Commit** `feat(cfrecomp): N64 memory map and RCP registers`.

---

### Task 6: Boot, frame loop, headless run

**Files:**
- Create: `crates/n64rt/src/boot.rs`, `crates/cfgame/{Cargo.toml,src/main.rs}`
- Modify: `crates/n64rt/src/lib.rs`
- Test: `crates/n64rt/tests/rom.rs` (`#[ignore]`, `CF_ROM`)

**Interfaces:**
- Produces:
  - `pub struct Machine { pub cpu: Cpu, pub bus: N64Bus, pub sched: Scheduler, pub frame: u64 }`
  - `Machine::boot(rom: Rom) -> Result<Machine, BootError>` (refuses non-6102 with a message)
  - `Machine::run_frame(&mut self, pads: [PadState; 4]) -> FrameOut` (runs exactly `CYCLES_PER_FIELD = 1_562_500` cycles; raises the VI interrupt once per field at the cycle `VI_INTR` line maps to)
  - `pub struct FrameOut { pub vi: ViSnapshot, pub draws: Vec<rsp_gfx::DrawList>, pub samples: Vec<i16>, pub sample_rate: u32 }`
  - `pub struct ViSnapshot { pub origin: u32, pub width: u32, pub format: u8 /*0 blank, 2 RGBA5551, 3 RGBA8888*/, pub x_scale: u32, pub y_scale: u32, pub h_start: u32, pub v_start: u32 }`
  - `Machine::ram_hash(&self) -> [u8; 32]` (SHA-256 of RDRAM + CPU registers)
- Boot HLE values for CIC-6102 (what IPL3 leaves behind): copy ROM `0x1000..0x101000` to RDRAM at `entry & 0x1FFF_FFFF`; copy ROM `0x0..0x1000` to DMEM; `pc = entry`; `gpr[11] (t3) = 0xFFFF_FFFF_A400_0040`; `gpr[19] (s3) = 0` (cartridge); `gpr[20] (s4) = 1` (NTSC); `gpr[21] (s5) = 0` (cold reset); `gpr[22] (s6) = 0x3F` (6102 seed); `gpr[23] (s7) = 0`; `gpr[29] (sp) = 0xFFFF_FFFF_A400_1FF0`; RAM word `0x318` = `0x0040_0000` (osMemSize), `0x300` = 1 (osTvType NTSC), `0x304` = 0 (osRomType), `0x30C` = 0 (osResetType); Status = `0x3400_0000`; Config = `0x0006_E463`; RI/RDRAM regs report initialised.
- `cfgame` CLI (no window yet): `cfgame --rom <path> --headless --frames <n> [--shot <png>] [--shot-every <k>] [--wav <path>] [--press <from-to:hexbits>...]` (same shape as Danger Girl's `DG_PRESS`). Prints at exit: frames, instructions, `unimplemented`, `unmapped`, gfx tasks, audio tasks, VI origin changes. In this task `--shot` is accepted but writes nothing until Task 10.

- [ ] **Step 1: Write the failing tests** (`#[ignore]`):
  - `boots_and_takes_vi_interrupts`: boot, run 120 frames → `bus.mi` saw ≥ 100 VI interrupts acknowledged by the game (count writes clearing VI intr), `cpu.unimplemented == 0`.
  - `game_swaps_framebuffers`: 300 frames → `vi.origin` takes ≥ 2 distinct non-zero values.
  - `same_inputs_same_ram`: two machines, 300 frames each, same pads → equal `ram_hash()`.
- [ ] **Step 2: Run** `$env:CF_ROM='...'; cargo test -p n64rt -- --ignored` → fails.
- [ ] **Step 3: Implement** `boot.rs`, `Machine`, and the CLI. RSP task submission (SP HALT cleared) in this task just marks the task done (sets SP status broke/halt, raises the SP interrupt) so the game does not hang; Task 7 makes it real.
- [ ] **Step 4: Run** the ignored tests → pass. Fix each unimplemented instruction or register the log names until `unimplemented == 0`; record in the commit message which ones the game needed.
- [ ] **Step 5: Commit** `feat(cfrecomp): boot and frame loop; the game runs headless`.

---

### Task 7: RSP task dispatch and ucode identification

**Files:**
- Create: `crates/n64rt/src/rsp.rs`, `crates/rsp_gfx/{Cargo.toml,src/lib.rs}`, `crates/rsp_audio/{Cargo.toml,src/lib.rs}` (stubs with the real signatures)
- Test: `crates/n64rt/tests/hw.rs` (new tests), `crates/n64rt/tests/rom.rs`

**Interfaces:**
- Produces:
  - `pub struct OsTask { pub kind: u32, pub flags: u32, pub ucode_boot: u32, pub ucode_boot_size: u32, pub ucode: u32, pub ucode_size: u32, pub ucode_data: u32, pub ucode_data_size: u32, pub dram_stack: u32, pub dram_stack_size: u32, pub output_buff: u32, pub output_buff_size: u32, pub data_ptr: u32, pub data_size: u32, pub yield_data_ptr: u32, pub yield_data_size: u32 }` read from DMEM `0xFC0` (big-endian, 16 words). `kind` 1 = graphics, 2 = audio.
  - `pub enum Ucode { F3dex121, F3dlx121Non, F3dlx121Rej, F3dlp121Rej, Audio, Unknown([u8; 32]) }`, `fn identify(rdram: &[u8], task: &OsTask) -> Ucode` (graphics: match the ID string inside `ucode_data` — `"RSP Gfx ucode F3DEX.NoN     1.21"` etc. — we ship the strings' text, not ucode bytes; audio: `kind == 2`).
  - `rsp_gfx::run_task(rdram: &mut [u8], task: &OsTask, ucode: Ucode, state: &mut GfxState) -> DrawList`
  - `rsp_audio::run_task(rdram: &mut [u8], task: &OsTask, state: &mut AudioState)`
  - After a task: set SP status halt+broke, raise SP interrupt after `200 + data_size/8` cycles; for graphics also raise DP interrupt when the display list ends with `gDPFullSync`.
- [ ] **Step 1: Write the failing tests**: `ostask_parses_from_dmem` (synthetic); `identifies_f3dex_by_string` (synthetic RDRAM with the ID string at an offset in `ucode_data`); `unknown_ucode_is_logged_and_task_completes`; ignored `rom_submits_gfx_and_audio_tasks` (300 frames → ≥ 1 task of each kind, every gfx task identified as one of the four F3DEX/F3DLX/F3DLP variants).
- [ ] **Step 2: Run** → fails.
- [ ] **Step 3: Implement.** Record each distinct ucode seen with its frame of first use in the run summary.
- [ ] **Step 4: Run** → pass.
- [ ] **Step 5: Commit** `feat(cfrecomp): RSP task dispatch`.

---

### Task 8: F3DEX 1.21 display lists to draw batches

**Files:**
- Create: `crates/rsp_gfx/src/{f3dex.rs,rdp.rs}`
- Test: `crates/rsp_gfx/tests/gfx.rs`

**Interfaces:**
- Produces:
  - `pub struct GfxState` (segment table [16], matrix stacks: modelview stack depth 10 + projection, vertex buffer 32 entries (F3DEX), lights, viewport, othermode H/L, combine, colors (fill, fog, blend, prim, env), tiles [8], texture image, color image, z image, scissor)
  - `pub struct DrawList { pub color_image: u32, pub width: u32, pub cmds: Vec<DrawCmd> }`
  - `pub enum DrawCmd { Tris { verts: Vec<Vertex>, state: RenderState }, TexRect { x0: f32, y0: f32, x1: f32, y1: f32, s: f32, t: f32, dsdx: f32, dtdy: f32, flip: bool, state: RenderState }, FillRect { x0: u32, y0: u32, x1: u32, y1: u32, color: u32, state: RenderState }, SetColorImage { addr: u32, width: u32, format: u8, size: u8 } }`
  - `pub struct Vertex { pub x: f32, pub y: f32, pub z: f32, pub w: f32, pub s: f32, pub t: f32, pub rgba: [u8; 4] }` in screen space at native resolution (320x240 coordinates as the viewport sets them; the renderer scales).
  - `pub struct RenderState { pub combine: u64, pub other_h: u32, pub other_l: u32, pub prim: u32, pub env: u32, pub fog: u32, pub blend: u32, pub fill: u32, pub tex: Option<TextureRef>, pub scissor: [u32; 4] }`, `pub struct TextureRef { pub key: u64 /* hash of decoded texels + format */, pub width: u32, pub height: u32, pub rgba: std::sync::Arc<Vec<u8>>, pub clamp_s: bool, pub clamp_t: bool, pub mirror_s: bool, pub mirror_t: bool }`
- F3DEX 1.21 commands to handle: `G_MTX 0x01, G_MOVEMEM 0x03, G_VTX 0x04, G_DL 0x06, G_TRI2 0xB1, G_RDPHALF_1 0xB4, G_CLEARGEOMETRYMODE 0xB6, G_SETGEOMETRYMODE 0xB7, G_ENDDL 0xB8, G_SETOTHERMODE_L 0xB9, G_SETOTHERMODE_H 0xBA, G_TEXTURE 0xBB, G_MOVEWORD 0xBC, G_POPMTX 0xBD, G_CULLDL 0xBE, G_TRI1 0xBF, G_NOOP 0xC0, G_MODIFYVTX 0xB2, G_BRANCH_Z 0xB0` and RDP `0xE4 texrect, 0xE5 texrect flip, 0xE6–0xE9 syncs, 0xED scissor, 0xEE prim depth, 0xEF other modes, 0xF0 load tlut, 0xF2 set tile size, 0xF3 load block, 0xF4 load tile, 0xF5 set tile, 0xF6 fill rect, 0xF7 fill color, 0xF8 fog, 0xF9 blend, 0xFA prim, 0xFB env, 0xFC combine, 0xFD texture image, 0xFE z image, 0xFF color image`. Unknown commands: logged once with opcode, skipped.
- Transform: model-view-projection multiply, perspective divide, viewport; clipping against near plane only (others by scissor in the renderer); back/front culling from geometry mode; lighting when `G_LIGHTING` (directional lights + ambient as F3DEX defines); texture coordinate scale from `G_TEXTURE`.

- [ ] **Step 1: Write the failing tests** (synthetic display lists built in a test RDRAM): `enddl_stops`; `dl_call_and_return` (nested `G_DL` then `G_ENDDL` returns); `segment_addresses_resolve` (G_MOVEWORD segment 6 then vertex load from `0x06000000`); `identity_mtx_vertex_lands_at_viewport` (vertex (0,0,0) with identity matrices and viewport centered 160,120 → x=160, y=120); `tri2_emits_two_triangles`; `backface_culled_when_cull_back`; `texrect_coordinates_10_2_fixed` (`0xE4` with x0=40<<2 → `x0 == 40.0`); `fill_rect_uses_fill_color`; `set_color_image_starts_new_list_entry`; `unknown_command_logged_and_skipped`.
- [ ] **Step 2: Run** `cargo test -p rsp_gfx` → fails.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** → pass.
- [ ] **Step 5: Commit** `feat(cfrecomp): F3DEX 1.21 display lists`.

---

### Task 9: TMEM loads and texel decoding

**Files:**
- Create: `crates/rsp_gfx/src/tmem.rs`
- Test: `crates/rsp_gfx/tests/tmem.rs`

**Interfaces:**
- Consumes: `GfxState.tiles`, texture image from Task 8.
- Produces: `pub struct Tmem([u8; 4096])`, `fn load_block(..)`, `fn load_tile(..)`, `fn load_tlut(..)`, `pub fn decode_tile(tmem: &Tmem, tile: &Tile, tlut_mode: u8) -> (u32, u32, Vec<u8> /*RGBA8*/)` for formats RGBA16, RGBA32, CI4, CI8 (TLUT RGBA16 and IA16), IA4, IA8, IA16, I4, I8. TMEM odd-row word swapping for `load_block` with `dxt` as the RDP does. `TextureRef.key` = FNV-1a 64 of the decoded RGBA plus width/height (stable across runs; later used by the font table).
- [ ] **Step 1: Write the failing tests**: one per format with a 2x2 or 4x2 hand-made texel pattern and the expected RGBA bytes (e.g. RGBA16 `0xF801` → `[255,0,0,255]`; IA8 `0xF8` → `[255,255,255,136]`; I4 nibble `0x8` → `[136,136,136,136]`; CI4 index 1 through TLUT entry `0x07C1` → `[0,255,0,255]`; 5-bit channels expand as `(v << 3) | (v >> 2)`); `load_block_odd_rows_swapped`; `load_tile_respects_line_stride`; `same_texels_same_key`.
- [ ] **Step 2: Run** → fails.
- [ ] **Step 3: Implement.** Decoded textures are cached by (tmem address, tile descriptor, TMEM content hash) within a frame.
- [ ] **Step 4: Run** → pass.
- [ ] **Step 5: Commit** `feat(cfrecomp): TMEM and texture formats`.

---

### Task 10: wgpu renderer and headless screenshots

**Files:**
- Create: `crates/render/{Cargo.toml,src/lib.rs,src/shader.wgsl,src/combiner.rs}`, `crates/cfgame/src/png.rs`
- Modify: `crates/cfgame/src/main.rs` (`--shot`, `--scale`)
- Test: `crates/render/tests/render.rs`

**Interfaces:**
- Consumes: `rsp_gfx::{DrawList, DrawCmd, RenderState}`, `n64rt::ViSnapshot`.
- Produces:
  - `pub struct Renderer`, `Renderer::new(device: &wgpu::Device, queue: &wgpu::Queue, scale: u32) -> Renderer`
  - `Renderer::draw_frame(&mut self, lists: &[DrawList], vi: &ViSnapshot, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView, target_size: (u32, u32))` — keeps one render target per color-image address (`320*scale` x `240*scale`); draws each list into its target; presents the target whose address equals `vi.origin`'s image, letterboxed 4:3 into `target_size`. A `vi.format == 0` (blank) frame presents black.
  - `pub fn render_offscreen(lists: &[DrawList], vi: &ViSnapshot, scale: u32) -> (u32, u32, Vec<u8>)` (creates its own headless device; used by `--shot` and tests)
  - Combiner: `combiner.rs` maps the 64-bit combine word and other modes to a uniform block (`a,b,c,d` selectors for color and alpha, both cycles; cycle type 1/2/copy/fill; alpha compare; blender as standard alpha blend or opaque). Unsupported combinations fall back to "texture × shade" and are logged once with the combine word.
  - Texture upload by `TextureRef.key` with an LRU cache of 1024 entries.
  - Sampling: copy mode and `G_TF_POINT` use nearest; bilinear otherwise.
- [ ] **Step 1: Write the failing tests**: `fill_rect_fills_pixels` (FillRect red over 0..320x0..240 at scale 1 → pixel (10,10) == `[255,0,0,255]`); `scale_2_doubles_size` (→ output 640x480); `texrect_samples_texture` (2x2 texture, texrect 0..2 → pixels match texels at scale 1); `blank_vi_is_black`; `presents_the_vi_origin_image` (two lists with different color images; vi points at the second → its color shows).
- [ ] **Step 2: Run** `cargo test -p render` → fails.
- [ ] **Step 3: Implement.** Use the `wgpu` version whose MSRV ≤ 1.88 that resolver 3 picks.
- [ ] **Step 4: Run** → pass. Then headless on the real ROM: `cfgame --rom $env:CF_ROM --headless --frames 1800 --shot-every 60 --shot out/shot.png --scale 2`; open the images and find the frame where the title screen shows (it may follow logos and an intro; a `--press` of Start may skip them). Record that frame number in the commit message.
- [ ] **Step 5: Commit** `feat(cfrecomp): wgpu renderer and headless screenshots` (code only; screenshots stay in `out/`).

---

### Task 11: Audio, window, input

**Files:**
- Create: `crates/rsp_audio/src/abi.rs`, `crates/cfgame/src/{window.rs,input.rs,audio.rs,wav.rs}`
- Modify: `crates/rsp_audio/src/lib.rs`, `crates/cfgame/src/main.rs`
- Test: `crates/rsp_audio/tests/abi.rs`, `crates/cfgame/tests/frontend.rs`

**Interfaces:**
- Produces:
  - `pub struct AudioState` (DMEM-like 4 KB buffer, segment table, ADPCM codebook, loop state address, in/out/count buffer pointers, volumes and rates as the ABI sets them)
  - Command handlers for the standard libultra ABI (as the game's library uses it): `A_SPNOOP 0, A_ADPCM 1, A_CLEARBUFF 2, A_ENVMIXER 3, A_LOADBUFF 4, A_RESAMPLE 5, A_SAVEBUFF 6, A_SEGMENT 7, A_SETBUFF 8, A_SETVOL 9, A_DMEMMOVE 10, A_LOADADPCM 11, A_MIXER 12, A_INTERLEAVE 13, A_POLEF 14, A_SETLOOP 15`. Results written back to RDRAM exactly (they are game state). Unknown opcode: logged once, skipped.
  - `cfgame` audio: `audio.rs` pushes `FrameOut.samples` into a ring that cpal reads; when no device opens, or the stream errors, the ring is dropped and the game continues silent. Pacing is driven by the frame clock (`std::time::Instant`, 60 Hz), never by audio callbacks.
  - `wav.rs`: `--wav <path>` writes the headless run's samples (16-bit stereo, AI rate).
  - `input.rs`: `pub fn pads_from(keys: &KeyState, gamepads: &[GamepadState]) -> [PadState; 4]`; keyboard always plays controller 1 (arrows/WASD = d-pad and stick, J/K/L/U/I/O = A/B/Z/C-buttons per a default table, Enter = Start, Q/E = L/R); the first gamepad also plays controller 1, the second plays controller 2. Controller 1 always reports present.
  - `window.rs`: winit window + wgpu surface; `Renderer::draw_frame` each frame; a zero-size surface (minimised) skips drawing without reconfiguring; resizing reconfigures once per size change. Internal scale from `--scale` (default 2) until the settings menu in milestone 3.
- [ ] **Step 1: Write the failing tests**: ABI: `clearbuff_zeroes`; `setvol_then_envmixer_scales` (constant input 0x4000, volume 0x4000 → output 0x2000 ±1); `resample_ratio_1_copies`; `adpcm_decodes_known_frame` (a hand-made 9-byte frame with a codebook of zeros → expected 16 samples from the nibbles × scale); `interleave_merges_l_r`; `savebuff_writes_rdram`. Frontend: `keyboard_is_pad1_without_gamepads`; `gamepad_unplug_keeps_pad1_present`; `no_audio_device_runs_silent` (construct the audio sink with a forced "no device" flag → `push()` returns without blocking and the frame loop advances 10 frames); `zero_size_surface_skips_draw` (the size check function returns `Skip` for (0,0)).
- [ ] **Step 2: Run** → fails.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test --workspace` → pass. Headless: `cfgame --rom $env:CF_ROM --headless --frames <title frame + 600> --wav out/title.wav` → the run summary shows audio tasks > 0 and the WAV's RMS over the title section is above silence (print RMS per second in the summary).
- [ ] **Step 5: Commit** `feat(cfrecomp): audio, window and controls`.

---

### Task 12: Milestone check

**Files:**
- Create: `crates/cfgame/tests/milestone1.rs` (`#[ignore]`, `CF_ROM`)
- Create: `cfrecomp/README.md` (how to build and run; that the player supplies their own ROM; nothing from the game in the repository)

**Interfaces:**
- Consumes: everything above.

- [ ] **Step 1: Write the test** `reaches_title_with_picture_and_sound`: run headless to the title frame recorded in Task 10 (+ its `--press` sequence); assert `unimplemented == 0`, `unmapped == 0` (or each remaining unmapped address listed and explained in a comment), ≥ 1 gfx task per frame over the last 60 frames, the final screenshot has ≥ 2000 non-black pixels and ≥ 32 distinct colours, the last 600 frames' audio RMS > 200, and two runs give the same `ram_hash()`.
- [ ] **Step 2: Run** `cargo test -p cfgame -- --ignored` → pass. Watch the assertion count in the output, not only the pass line; plant one fault (e.g. make `A_CLEARBUFF` write `1`s) and confirm the test fails, then revert.
- [ ] **Step 3: Hand to the user:** the command to run the window (`cfgame --rom "<path>"`), and what to look at and listen to. The user judges how it looks and sounds; Claude does not claim it sounds right.
- [ ] **Step 4: Commit** `feat(cfrecomp): milestone 1, the title screen with sound`.
