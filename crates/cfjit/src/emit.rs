//! MIPS block -> Cranelift IR -> native code.
//!
//! Integer arithmetic and branches are emitted natively, on the guest
//! registers in the `Cpu` struct; everything else calls the interpreter's
//! `exec_one` through `helper_exec`. Natively run instructions do not tick
//! time one by one: their count is settled with `Cpu::advance` (exact)
//! before every helper call and at the end of the block.

use crate::ctx::JitCtx;
use crate::helpers;
use cfinterp::{Cop0, Cpu, Fpu};
use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::immediates::{Ieee32, Ieee64};
use cranelift_codegen::ir::{types, AbiParam, Block, InstBuilder, MemFlags, SigRef, Signature, Type, Value};
use cranelift_codegen::settings::{self, Configurable};
use cranelift_codegen::Context;
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{Linkage, Module};
use std::mem::offset_of;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use vr4300::{decode, Op};

/// A compiled block: `extern "C" fn(*mut JitCtx)`.
pub type BlockFn = unsafe extern "C" fn(*mut JitCtx);

/// One instruction of a block, at its guest address.
#[derive(Debug, Clone, Copy)]
pub struct Insn {
    pub pc: u64,
    pub word: u32,
}

/// The instructions of the block starting at `pc`, by the shared rule: up to
/// a branch and its delay slot, an instruction that always leaves (syscall,
/// break, eret, unknown), or `BLOCK_MAX` instructions.
pub fn block_shape(pc: u64, fetch: impl Fn(u64) -> Option<u32>) -> Vec<Insn> {
    let mut out = Vec::new();
    let mut a = pc;
    loop {
        let Some(word) = fetch(a) else { break };
        let op = decode(word);
        out.push(Insn { pc: a, word });
        if op.is_branch() {
            if let Some(slot) = fetch(a.wrapping_add(4)) {
                out.push(Insn { pc: a.wrapping_add(4), word: slot });
            }
            break;
        }
        if matches!(op, Op::Syscall | Op::Break | Op::Eret | Op::Unknown(_)) {
            break;
        }
        if out.len() as u32 >= cfinterp::BLOCK_MAX {
            break;
        }
        a = a.wrapping_add(4);
    }
    out
}

/// Whether an instruction is emitted as native code (else: a helper call).
pub fn emits_natively(word: u32) -> bool {
    let op = decode(word);
    is_native_alu(&op) || is_native_branch(&op) || mem_op(&op).is_some() || is_native_cop0(&op) || is_native_fpu(&op)
}

/// COP1 work done natively (behind a guard: COP1 usable; an operation that
/// would take an FP exception, or an integer conversion out of range, goes
/// to the interpreter).
fn is_native_fpu(op: &Op) -> bool {
    use vr4300::{FpFmt, FpOp};
    match op {
        Op::Mfc1 { .. } | Op::Mtc1 { .. } | Op::Lwc1 { .. } | Op::Swc1 { .. } | Op::Ldc1 { .. } | Op::Sdc1 { .. } => true,
        Op::Fpu { fmt: FpFmt::S | FpFmt::D, op, .. } => matches!(
            op,
            FpOp::Add | FpOp::Sub | FpOp::Mul | FpOp::Div | FpOp::Sqrt | FpOp::Abs | FpOp::Mov | FpOp::Neg | FpOp::C(_)
                | FpOp::RoundW | FpOp::TruncW | FpOp::CeilW | FpOp::FloorW | FpOp::CvtW
                | FpOp::RoundL | FpOp::TruncL | FpOp::CeilL | FpOp::FloorL | FpOp::CvtL
                | FpOp::CvtS | FpOp::CvtD
        ),
        Op::Fpu { fmt: FpFmt::W | FpFmt::L, op: FpOp::CvtS | FpOp::CvtD, .. } => true,
        _ => false,
    }
}

const fn fgr_off(n: u8) -> i32 {
    (offset_of!(Cpu, fpu) + offset_of!(Fpu, fgr) + 8 * n as usize) as i32
}

const FCR31_OFF: i32 = (offset_of!(Cpu, fpu) + offset_of!(Fpu, fcr31)) as i32;

/// COP0 moves done natively: reading Status or EPC (no time or interrupt
/// line involved), and writing Status.
fn is_native_cop0(op: &Op) -> bool {
    // CACHE does nothing here (no caches are emulated): a native no-op.
    matches!(op, Op::Mfc0 { rd: 12 | 14, .. } | Op::Mtc0 { rd: 12, .. } | Op::Cache { .. })
}

const fn cop0_off(field: usize) -> i32 {
    (offset_of!(Cpu, cop0) + field) as i32
}

/// A load or store the emitter does natively: (bytes, is_store, signed, rs,
/// rt, imm).
fn mem_op(op: &Op) -> Option<(u8, bool, bool, u8, u8, i16)> {
    use Op::*;
    Some(match *op {
        Lb { rs, rt, imm } => (1, false, true, rs, rt, imm),
        Lbu { rs, rt, imm } => (1, false, false, rs, rt, imm),
        Lh { rs, rt, imm } => (2, false, true, rs, rt, imm),
        Lhu { rs, rt, imm } => (2, false, false, rs, rt, imm),
        Lw { rs, rt, imm } => (4, false, true, rs, rt, imm),
        Lwu { rs, rt, imm } => (4, false, false, rs, rt, imm),
        Ld { rs, rt, imm } => (8, false, false, rs, rt, imm),
        Sb { rs, rt, imm } => (1, true, false, rs, rt, imm),
        Sh { rs, rt, imm } => (2, true, false, rs, rt, imm),
        Sw { rs, rt, imm } => (4, true, false, rs, rt, imm),
        Sd { rs, rt, imm } => (8, true, false, rs, rt, imm),
        _ => return None,
    })
}

fn is_native_alu(op: &Op) -> bool {
    use Op::*;
    matches!(
        op,
        Sll { .. } | Srl { .. } | Sra { .. } | Sllv { .. } | Srlv { .. } | Srav { .. } | Mfhi { .. } | Mthi { .. } | Mflo { .. }
            | Mtlo { .. } | Dsllv { .. } | Dsrlv { .. } | Dsrav { .. } | Addu { .. } | Subu { .. } | And { .. } | Or { .. }
            | Xor { .. } | Nor { .. } | Slt { .. } | Sltu { .. } | Daddu { .. } | Dsubu { .. } | Dsll { .. } | Dsrl { .. }
            | Dsra { .. } | Dsll32 { .. } | Dsrl32 { .. } | Dsra32 { .. } | Addiu { .. } | Slti { .. } | Sltiu { .. } | Andi { .. }
            | Ori { .. } | Xori { .. } | Lui { .. } | Daddiu { .. } | Mult { .. } | Multu { .. } | Div { .. } | Divu { .. }
    )
}

fn is_native_branch(op: &Op) -> bool {
    use Op::*;
    matches!(
        op,
        Beq { .. } | Bne { .. } | Blez { .. } | Bgtz { .. } | Beql { .. } | Bnel { .. } | Blezl { .. } | Bgtzl { .. } | Bltz { .. }
            | Bgez { .. } | Bltzl { .. } | Bgezl { .. } | Bltzal { .. } | Bgezal { .. } | Bltzall { .. } | Bgezall { .. }
            | J { .. } | Jal { .. } | Jr { .. } | Jalr { .. }
    )
}

/// Code memory reserved per compiler, by default: the game's start-up
/// compile takes about 18.5 MB, so this leaves room for late blocks.
pub const CODE_ARENA: usize = 64 << 20;

pub struct Compiler {
    module: JITModule,
    ctx: Context,
    fctx: FunctionBuilderContext,
    pub(crate) count: u64,
    /// Bytes of the arena handed out so far, and the arena's size.
    used: Arc<AtomicUsize>,
    arena: usize,
    /// Instructions emitted natively / as helper calls, over all blocks.
    pub native_insns: u64,
    pub helper_insns: u64,
    /// Verify builds: native stores journal the bytes they overwrite.
    pub journal: bool,
    /// Tests only: miscompile ADDU as SUBU, to prove verify mode notices.
    pub plant_addu_as_subu: bool,
}

impl Default for Compiler {
    fn default() -> Self {
        Self::new()
    }
}

/// The IR builder for one block.
struct Emit<'a> {
    b: FunctionBuilder<'a>,
    ptr: Type,
    ctxv: Value,
    cpu: Value,
    rdram: Value,
    code_lines: Value,
    /// Natively run instructions not yet settled (a runtime value: the fast
    /// and slow paths of a load leave different counts).
    pend: Variable,
    exec: SigRef,
    two: SigRef,
    three: SigRef,
    exit: Block,
    journal: bool,
    plant: bool,
    /// While emitting a COP1 instruction: Status.FR (an I8 truth value).
    fr: Option<Value>,
}

const fn gpr_off(r: u8) -> i32 {
    (offset_of!(Cpu, gpr) + 8 * r as usize) as i32
}

impl Emit<'_> {
    fn rd(&mut self, r: u8) -> Value {
        if r == 0 {
            self.b.ins().iconst(types::I64, 0)
        } else {
            self.b.ins().load(types::I64, MemFlags::trusted(), self.cpu, gpr_off(r))
        }
    }

    fn wr(&mut self, r: u8, v: Value) {
        if r != 0 {
            self.b.ins().store(MemFlags::trusted(), v, self.cpu, gpr_off(r));
        }
    }

    fn rd_field(&mut self, off: usize) -> Value {
        self.b.ins().load(types::I64, MemFlags::trusted(), self.cpu, off as i32)
    }

    fn wr_field(&mut self, off: usize, v: Value) {
        self.b.ins().store(MemFlags::trusted(), v, self.cpu, off as i32);
    }

    fn c64(&mut self, v: u64) -> Value {
        self.b.ins().iconst(types::I64, v as i64)
    }

    /// Sign-extends the low 32 bits.
    fn sext32(&mut self, v32: Value) -> Value {
        self.b.ins().sextend(types::I64, v32)
    }

    fn low32(&mut self, v: Value) -> Value {
        self.b.ins().ireduce(types::I32, v)
    }

    fn call(&mut self, sig: SigRef, f: usize, args: &[Value]) -> Option<Value> {
        let fp = self.b.ins().iconst(self.ptr, f as i64);
        let call = self.b.ins().call_indirect(sig, fp, args);
        self.b.inst_results(call).first().copied()
    }

    fn journal_sig(&mut self) -> SigRef {
        let cc = self.b.func.signature.call_conv;
        let mut s = Signature::new(cc);
        s.params.extend([AbiParam::new(self.ptr), AbiParam::new(types::I64), AbiParam::new(types::I32)]);
        self.b.import_signature(s)
    }

    /// One more natively run instruction.
    fn bump(&mut self) {
        let n = self.b.use_var(self.pend);
        let n = self.b.ins().iadd_imm(n, 1);
        self.b.def_var(self.pend, n);
    }

    /// Settles the pending native instructions and sets the block position.
    fn sync(&mut self, pos: u32) {
        let n = self.b.use_var(self.pend);
        let p = self.b.ins().iconst(types::I64, pos as i64);
        let ctx = self.ctxv;
        self.call(self.three, helpers::helper_sync as usize, &[ctx, n, p]);
        let zero = self.b.ins().iconst(types::I32, 0);
        self.b.def_var(self.pend, zero);
    }

    /// Ends the block at `pc` after settling the pending instructions.
    fn finish(&mut self, pc: Value) {
        let n = self.b.use_var(self.pend);
        let ctx = self.ctxv;
        self.call(self.three, helpers::helper_finish as usize, &[ctx, n, pc]);
        self.b.ins().jump(self.exit, &[]);
    }

    /// One instruction through the interpreter; leaves the block unless the
    /// result is `NEXT` (or `BRANCH`, when `want_branch`).
    fn helper(&mut self, insn: Insn, in_delay: bool) -> Value {
        let pcv = self.c64(insn.pc);
        let wv = self.b.ins().iconst(types::I32, insn.word as i32 as i64);
        let dv = self.b.ins().iconst(types::I32, in_delay as i64);
        let ctx = self.ctxv;
        self.call(self.exec, helpers::helper_exec as usize, &[ctx, pcv, wv, dv]).expect("helper_exec returns")
    }

    /// A non-branch instruction.
    fn plain(&mut self, insn: Insn, pos: u32, in_delay: bool) {
        let op = decode(insn.word);
        if is_native_alu(&op) {
            self.alu(op);
            self.bump();
            return;
        }
        if let Some(m) = mem_op(&op) {
            self.mem(insn, pos, in_delay, m);
            return;
        }
        if is_native_cop0(&op) {
            self.cop0(op);
            self.bump();
            return;
        }
        if is_native_fpu(&op) {
            self.fpu(insn, pos, in_delay, op);
            return;
        }
        self.slow(insn, pos, in_delay);
    }

    /// The address checks of a native load/store: (ok, host address).
    fn ram_addr(&mut self, rs: u8, imm: i16, size: u8) -> (Value, Value) {
        let base = self.rd(rs);
        let addr = self.b.ins().iadd_imm(base, imm as i64);
        let v = self.low32(addr);
        let seg = self.b.ins().ushr_imm(v, 30);
        let ok = self.b.ins().icmp_imm(IntCC::Equal, seg, 2);
        let pa = self.b.ins().band_imm(v, 0x1FFF_FFFF);
        let in_ram = self.b.ins().icmp_imm(IntCC::UnsignedLessThan, pa, n64rt::bus::RDRAM_SIZE as i64);
        let ok = self.b.ins().band(ok, in_ram);
        let mis = self.b.ins().band_imm(v, size as i64 - 1);
        let aligned = self.b.ins().icmp_imm(IntCC::Equal, mis, 0);
        let ok = self.b.ins().band(ok, aligned);
        let pa64 = self.b.ins().uextend(self.ptr, pa);
        let host = self.b.ins().iadd(self.rdram, pa64);
        (ok, host)
    }

    /// Floating point natively when COP1 is usable, in either register mode
    /// (FR=1: 32 64-bit registers; FR=0: an odd single is the high half of
    /// the even register below it, a double the even register). Results,
    /// cause and flag bits match `fpu.rs`. An operation whose raised bits
    /// meet an enabled exception, an integer conversion out of range, or a
    /// rounding mode other than nearest for CVT.W/L goes to the interpreter,
    /// before anything is written.
    fn fpu(&mut self, insn: Insn, pos: u32, in_delay: bool, op: Op) {
        use vr4300::{FpFmt, FpOp};
        let f = MemFlags::trusted();
        let st = self.b.ins().load(types::I32, f, self.cpu, cop0_off(offset_of!(Cop0, status)));
        let cu1 = self.b.ins().band_imm(st, 1i64 << 29);
        let mut ok = self.b.ins().icmp_imm(IntCC::NotEqual, cu1, 0);
        let frb = self.b.ins().band_imm(st, 1i64 << 26);
        self.fr = Some(self.b.ins().icmp_imm(IntCC::NotEqual, frb, 0));
        if matches!(op, Op::Fpu { op: FpOp::CvtW | FpOp::CvtL, .. }) {
            let fcr = self.b.ins().load(types::I32, f, self.cpu, FCR31_OFF);
            let rm = self.b.ins().band_imm(fcr, 3);
            let nearest = self.b.ins().icmp_imm(IntCC::Equal, rm, 0);
            ok = self.b.ins().band(ok, nearest);
        }
        let mut host = None;
        match op {
            Op::Lwc1 { rs, imm, .. } | Op::Swc1 { rs, imm, .. } | Op::Ldc1 { rs, imm, .. } | Op::Sdc1 { rs, imm, .. } => {
                let size = if matches!(op, Op::Lwc1 { .. } | Op::Swc1 { .. }) { 4 } else { 8 };
                let (aok, h) = self.ram_addr(rs, imm, size);
                ok = self.b.ins().band(ok, aok);
                if matches!(op, Op::Swc1 { .. } | Op::Sdc1 { .. }) {
                    // Not into recompiled code (the slow path handles that).
                    let rel = self.b.ins().isub(h, self.rdram);
                    let in_table = self.b.ins().band_imm(rel, 0x7F_FFFF);
                    let line = self.b.ins().ushr_imm(in_table, n64rt::bus::CODE_LINE_BITS as i64);
                    let at = self.b.ins().iadd(self.code_lines, line);
                    let flag = self.b.ins().uload8(types::I32, f, at, 0);
                    let clean = self.b.ins().icmp_imm(IntCC::Equal, flag, 0);
                    ok = self.b.ins().band(ok, clean);
                }
                host = Some(h);
            }
            _ => {}
        }
        let fast = self.b.create_block();
        let slow = self.b.create_block();
        let join = self.b.create_block();
        self.b.ins().brif(ok, fast, &[], slow, &[]);
        self.b.switch_to_block(fast);
        match op {
            Op::Mfc1 { rt, fs } => {
                let (base, off) = self.fp32(fs);
                let v = self.b.ins().load(types::I32, f, base, off);
                let v = self.sext32(v);
                self.wr(rt, v);
            }
            Op::Mtc1 { rt, fs } => {
                let v = self.rd(rt);
                let v = self.low32(v);
                let (base, off) = self.fp32(fs);
                self.b.ins().store(f, v, base, off);
            }
            Op::Lwc1 { ft, .. } => {
                let w = self.b.ins().load(types::I32, f, host.unwrap(), 0);
                let w = self.b.ins().bswap(w);
                let (base, off) = self.fp32(ft);
                self.b.ins().store(f, w, base, off);
            }
            Op::Ldc1 { ft, .. } => {
                let d = self.b.ins().load(types::I64, f, host.unwrap(), 0);
                let d = self.b.ins().bswap(d);
                let (base, off) = self.fp64(ft);
                self.b.ins().store(f, d, base, off);
            }
            Op::Swc1 { ft, .. } | Op::Sdc1 { ft, .. } => {
                let word = matches!(op, Op::Swc1 { .. });
                if self.journal {
                    let h = host.unwrap();
                    let rel = self.b.ins().isub(h, self.rdram);
                    let sz = self.b.ins().iconst(types::I32, if word { 4 } else { 8 });
                    let ctx = self.ctxv;
                    let sig = self.journal_sig();
                    self.call(sig, helpers::helper_journal as usize, &[ctx, rel, sz]);
                }
                let (ty, (base, off)) = if word { (types::I32, self.fp32(ft)) } else { (types::I64, self.fp64(ft)) };
                let v = self.b.ins().load(ty, f, base, off);
                let v = self.b.ins().bswap(v);
                self.b.ins().store(f, v, host.unwrap(), 0);
            }
            Op::Fpu { fmt, op: fop, ft, fs, fd } => {
                self.fpu_op(fmt, fop, ft, fs, fd, slow);
                let _ = FpFmt::S;
            }
            _ => unreachable!("not a native FPU op: {op:?}"),
        }
        self.fr = None;
        self.bump();
        self.b.ins().jump(join, &[]);
        self.b.switch_to_block(slow);
        self.slow(insn, pos, in_delay);
        self.b.ins().jump(join, &[]);
        self.b.switch_to_block(join);
    }

    /// Where 32-bit register `n` lives for the current FR mode: (base, offset).
    fn fp32(&mut self, n: u8) -> (Value, i32) {
        if n & 1 == 0 {
            return (self.cpu, fgr_off(n));
        }
        let fr = self.fr.expect("inside fpu()");
        let a = self.b.ins().iconst(self.ptr, fgr_off(n) as i64);
        let b = self.b.ins().iconst(self.ptr, fgr_off(n - 1) as i64 + 4);
        let o = self.b.ins().select(fr, a, b);
        (self.b.ins().iadd(self.cpu, o), 0)
    }

    /// Where 64-bit register `n` lives for the current FR mode.
    fn fp64(&mut self, n: u8) -> (Value, i32) {
        if n & 1 == 0 {
            return (self.cpu, fgr_off(n));
        }
        let fr = self.fr.expect("inside fpu()");
        let a = self.b.ins().iconst(self.ptr, fgr_off(n) as i64);
        let b = self.b.ins().iconst(self.ptr, fgr_off(n - 1) as i64);
        let o = self.b.ins().select(fr, a, b);
        (self.b.ins().iadd(self.cpu, o), 0)
    }

    /// Reads register `n` in format `fmt` as a float of the format's width
    /// (W and L as integers, converted later).
    fn fp_read(&mut self, fmt: vr4300::FpFmt, n: u8) -> Value {
        use vr4300::FpFmt;
        let f = MemFlags::trusted();
        match fmt {
            FpFmt::S => {
                let (b, o) = self.fp32(n);
                let i = self.b.ins().load(types::I32, f, b, o);
                self.b.ins().bitcast(types::F32, MemFlags::new(), i)
            }
            FpFmt::D => {
                let (b, o) = self.fp64(n);
                let i = self.b.ins().load(types::I64, f, b, o);
                self.b.ins().bitcast(types::F64, MemFlags::new(), i)
            }
            FpFmt::W => {
                let (b, o) = self.fp32(n);
                self.b.ins().load(types::I32, f, b, o)
            }
            FpFmt::L => {
                let (b, o) = self.fp64(n);
                self.b.ins().load(types::I64, f, b, o)
            }
        }
    }

    /// Writes a float result (canonical NaN, as the interpreter writes it).
    fn fp_write_float(&mut self, n: u8, o: Value, double: bool) {
        let f = MemFlags::trusted();
        let (ity, (base, off)) = if double { (types::I64, self.fp64(n)) } else { (types::I32, self.fp32(n)) };
        let on = self.b.ins().fcmp(FloatCC::Unordered, o, o);
        let oi = self.b.ins().bitcast(ity, MemFlags::new(), o);
        let canon = if double { self.b.ins().iconst(types::I64, cfinterp::NAN_D as i64) } else { self.b.ins().iconst(types::I32, cfinterp::NAN_S as i32 as i64) };
        let out = self.b.ins().select(on, canon, oi);
        self.b.ins().store(f, out, base, off);
    }

    /// Raised bits `bits` (I32, in I U O Z V order): to the interpreter if any
    /// is enabled; otherwise continues in a fresh block, where the caller
    /// commits. Returns the FCR31 with the new cause and flags applied.
    fn fp_raise(&mut self, bits: Value, slow: Block) -> Value {
        let f = MemFlags::trusted();
        let fcr = self.b.ins().load(types::I32, f, self.cpu, FCR31_OFF);
        let en = self.b.ins().ushr_imm(fcr, 7);
        let en = self.b.ins().band_imm(en, 0x1F);
        let hit = self.b.ins().band(bits, en);
        let trap = self.b.ins().icmp_imm(IntCC::NotEqual, hit, 0);
        let commit = self.b.create_block();
        self.b.ins().brif(trap, slow, &[], commit, &[]);
        self.b.switch_to_block(commit);
        let fcr = self.b.ins().band_imm(fcr, !(0x3Fi64 << 12) & 0xFFFF_FFFF);
        let cause = self.b.ins().ishl_imm(bits, 12);
        let flags = self.b.ins().ishl_imm(bits, 2);
        let fcr = self.b.ins().bor(fcr, cause);
        self.b.ins().bor(fcr, flags)
    }

    fn fpu_op(&mut self, fmt: vr4300::FpFmt, fop: vr4300::FpOp, ft: u8, fs: u8, fd: u8, slow: Block) {
        use vr4300::{FpFmt, FpOp};
        let f = MemFlags::trusted();
        let double = fmt == FpFmt::D;
        if fop == FpOp::Mov {
            let (ity, (sb, so), (db, dofs)) = if double { (types::I64, self.fp64(fs), self.fp64(fd)) } else { (types::I32, self.fp32(fs), self.fp32(fd)) };
            let v = self.b.ins().load(ity, f, sb, so);
            self.b.ins().store(f, v, db, dofs);
            return;
        }
        let zero32 = self.b.ins().iconst(types::I32, 0);
        // Conversions to float: exact or rounded to nearest, no bits raised.
        if matches!(fop, FpOp::CvtS | FpOp::CvtD) {
            let a = self.fp_read(fmt, fs);
            let wide = match fmt {
                FpFmt::S => self.b.ins().fpromote(types::F64, a),
                FpFmt::D => a,
                FpFmt::W | FpFmt::L => self.b.ins().fcvt_from_sint(types::F64, a),
            };
            let (o, to_double) = if fop == FpOp::CvtD { (wide, true) } else if fmt == FpFmt::S { (a, false) } else { (self.b.ins().fdemote(types::F32, wide), false) };
            let fcr = self.fp_raise(zero32, slow);
            self.fp_write_float(fd, o, to_double);
            self.b.ins().store(f, fcr, self.cpu, FCR31_OFF);
            return;
        }
        // Conversions to integer: in range, or the interpreter (it raises
        // the unimplemented-operation exception).
        if matches!(fop, FpOp::RoundW | FpOp::TruncW | FpOp::CeilW | FpOp::FloorW | FpOp::CvtW | FpOp::RoundL | FpOp::TruncL | FpOp::CeilL | FpOp::FloorL | FpOp::CvtL) {
            let a = self.fp_read(fmt, fs);
            let v = if double { a } else { self.b.ins().fpromote(types::F64, a) };
            let r = match fop {
                FpOp::TruncW | FpOp::TruncL => self.b.ins().trunc(v),
                FpOp::CeilW | FpOp::CeilL => self.b.ins().ceil(v),
                FpOp::FloorW | FpOp::FloorL => self.b.ins().floor(v),
                _ => self.b.ins().nearest(v),
            };
            let wide = matches!(fop, FpOp::RoundL | FpOp::TruncL | FpOp::CeilL | FpOp::FloorL | FpOp::CvtL);
            let (lo, hi) = if wide { (-9.223_372_036_854_775_8e18f64, 9.223_372_036_854_775_8e18f64) } else { (-2147483648.0, 2147483648.0) };
            let lo = self.b.ins().f64const(Ieee64::with_bits(lo.to_bits()));
            let hi = self.b.ins().f64const(Ieee64::with_bits(hi.to_bits()));
            let ge = self.b.ins().fcmp(FloatCC::GreaterThanOrEqual, r, lo);
            let lt = self.b.ins().fcmp(FloatCC::LessThan, r, hi);
            let fits = self.b.ins().band(ge, lt); // false for NaN
            let go = self.b.create_block();
            self.b.ins().brif(fits, go, &[], slow, &[]);
            self.b.switch_to_block(go);
            let fcr = self.fp_raise(zero32, slow);
            if wide {
                let i = self.b.ins().fcvt_to_sint_sat(types::I64, r);
                let (b, o) = self.fp64(fd);
                self.b.ins().store(f, i, b, o);
            } else {
                let i = self.b.ins().fcvt_to_sint_sat(types::I32, r);
                let (b, o) = self.fp32(fd);
                self.b.ins().store(f, i, b, o);
            }
            self.b.ins().store(f, fcr, self.cpu, FCR31_OFF);
            return;
        }
        let x = self.fp_read(fmt, fs);
        let y = self.fp_read(fmt, ft);
        let inf = if double { self.b.ins().f64const(Ieee64::with_bits(f64::INFINITY.to_bits())) } else { self.b.ins().f32const(Ieee32::with_bits(f32::INFINITY.to_bits())) };
        let zero = if double { self.b.ins().f64const(Ieee64::with_bits(0)) } else { self.b.ins().f32const(Ieee32::with_bits(0)) };
        let bit = |e: &mut Self, c: Value, k: i64| {
            let one = e.b.ins().iconst(types::I32, k);
            let z = e.b.ins().iconst(types::I32, 0);
            e.b.ins().select(c, one, z)
        };
        let isnan = |e: &mut Self, v: Value| e.b.ins().fcmp(FloatCC::Unordered, v, v);
        let finite = |e: &mut Self, v: Value| {
            let a = e.b.ins().fabs(v);
            e.b.ins().fcmp(FloatCC::LessThan, a, inf)
        };
        const V: i64 = 1 << 4;
        const Z: i64 = 1 << 3;
        const O: i64 = 1 << 2;
        if let FpOp::C(cond) = fop {
            let unord = self.b.ins().fcmp(FloatCC::Unordered, x, y);
            let eq = self.b.ins().fcmp(FloatCC::Equal, x, y);
            let lt = self.b.ins().fcmp(FloatCC::LessThan, x, y);
            let pick = |e: &mut Self, on: bool, c: Value| if on { c } else { e.b.ins().iconst(types::I8, 0) };
            let a = pick(self, cond & 1 != 0, unord);
            let b2 = pick(self, cond & 2 != 0, eq);
            let c2 = pick(self, cond & 4 != 0, lt);
            let r = self.b.ins().bor(a, b2);
            let r = self.b.ins().bor(r, c2);
            let vbits = if cond & 8 != 0 { bit(self, unord, V) } else { self.b.ins().iconst(types::I32, 0) };
            let fcr = self.fp_raise(vbits, slow);
            let set = self.b.ins().bor_imm(fcr, 1 << 23);
            let clr = self.b.ins().band_imm(fcr, !(1i64 << 23) & 0xFFFF_FFFF);
            let fcr = self.b.ins().select(r, set, clr);
            self.b.ins().store(f, fcr, self.cpu, FCR31_OFF);
            return;
        }
        let (o, bits) = match fop {
            FpOp::Abs => (self.b.ins().fabs(x), self.b.ins().iconst(types::I32, 0)),
            FpOp::Neg => (self.b.ins().fneg(x), self.b.ins().iconst(types::I32, 0)),
            FpOp::Sqrt => {
                // V: the square root of a number below zero.
                let neg = self.b.ins().fcmp(FloatCC::LessThan, x, zero);
                (self.b.ins().sqrt(x), bit(self, neg, V))
            }
            _ => {
                let o = match fop {
                    FpOp::Add => self.b.ins().fadd(x, y),
                    FpOp::Sub => self.b.ins().fsub(x, y),
                    FpOp::Mul => self.b.ins().fmul(x, y),
                    _ => self.b.ins().fdiv(x, y),
                };
                // V: a NaN out of non-NaN inputs. O: an infinity out of finite ones.
                let on = isnan(self, o);
                let xn = isnan(self, x);
                let yn = isnan(self, y);
                let any_in = self.b.ins().bor(xn, yn);
                let none_in = self.b.ins().bnot(any_in);
                let vb = self.b.ins().band(on, none_in);
                let fo = finite(self, o);
                let not_fin_o = self.b.ins().bnot(fo);
                let not_nan_o = self.b.ins().bnot(on);
                let o_inf = self.b.ins().band(not_fin_o, not_nan_o);
                let fx = finite(self, x);
                let fy = finite(self, y);
                let both = self.b.ins().band(fx, fy);
                let ob = self.b.ins().band(o_inf, both);
                let v = bit(self, vb, V);
                let ov = bit(self, ob, O);
                let mut bits = self.b.ins().bor(v, ov);
                if fop == FpOp::Div {
                    // Z (and not O): a finite non-zero divided by zero.
                    let yz = self.b.ins().fcmp(FloatCC::Equal, y, zero);
                    let xz = self.b.ins().fcmp(FloatCC::Equal, x, zero);
                    let xnz = self.b.ins().bnot(xz);
                    let num = self.b.ins().band(fx, xnz);
                    let zdiv = self.b.ins().band(yz, num);
                    let without_o = self.b.ins().band_imm(bits, !O & 0xFFFF_FFFF);
                    let with_z = self.b.ins().bor_imm(without_o, Z);
                    bits = self.b.ins().select(zdiv, with_z, bits);
                }
                (o, bits)
            }
        };
        let fcr = self.fp_raise(bits, slow);
        self.fp_write_float(fd, o, double);
        self.b.ins().store(f, fcr, self.cpu, FCR31_OFF);
    }

    /// As `Cpu::exec` does: MFC0 sign-extends the low word of the register;
    /// MTC0 Status stores the low word and sets the write latch.
    fn cop0(&mut self, op: Op) {
        let f = MemFlags::trusted();
        match op {
            Op::Mfc0 { rt, rd: 12 } => {
                let v = self.b.ins().load(types::I32, f, self.cpu, cop0_off(offset_of!(Cop0, status)));
                let v = self.sext32(v);
                self.wr(rt, v);
            }
            Op::Mfc0 { rt, rd: 14 } => {
                let v = self.b.ins().load(types::I64, f, self.cpu, cop0_off(offset_of!(Cop0, epc)));
                let v = self.low32(v);
                let v = self.sext32(v);
                self.wr(rt, v);
            }
            Op::Mtc0 { rt, rd: 12 } => {
                let v = self.rd(rt);
                let w = self.low32(v);
                let latch = self.sext32(w);
                self.b.ins().store(f, latch, self.cpu, cop0_off(offset_of!(Cop0, latch)));
                self.b.ins().store(f, w, self.cpu, cop0_off(offset_of!(Cop0, status)));
                let ctx = self.ctxv;
                let sig = self.one_sig();
                self.call(sig, helpers::helper_status_written as usize, &[ctx]);
            }
            Op::Cache { .. } => {}
            _ => unreachable!("not a native COP0 move: {op:?}"),
        }
    }

    fn one_sig(&mut self) -> SigRef {
        let cc = self.b.func.signature.call_conv;
        let mut s = Signature::new(cc);
        s.params.push(AbiParam::new(self.ptr));
        self.b.import_signature(s)
    }

    /// Through the interpreter: settle time, run it, leave on anything but
    /// carrying on.
    fn slow(&mut self, insn: Insn, pos: u32, in_delay: bool) {
        self.sync(pos);
        let r = self.helper(insn, in_delay);
        let next = self.b.create_block();
        if in_delay {
            let left = self.b.ins().icmp_imm(IntCC::Equal, r, helpers::LEAVE as i64);
            self.b.ins().brif(left, self.exit, &[], next, &[]);
        } else {
            self.b.ins().brif(r, self.exit, &[], next, &[]);
        }
        self.b.switch_to_block(next);
    }

    /// A load or store: native when the address is aligned kseg0/kseg1 RDRAM
    /// (and, for a store, not in a line holding recompiled code); otherwise
    /// the interpreter handles it (devices, faults, code writes).
    fn mem(&mut self, insn: Insn, pos: u32, in_delay: bool, (size, store, signed, rs, rt, imm): (u8, bool, bool, u8, u8, i16)) {
        let base = self.rd(rs);
        let addr = self.b.ins().iadd_imm(base, imm as i64);
        // 32-bit addressing: only the low word of the address counts.
        let v = self.low32(addr);
        let seg = self.b.ins().ushr_imm(v, 30);
        let ok = self.b.ins().icmp_imm(IntCC::Equal, seg, 2);
        let pa = self.b.ins().band_imm(v, 0x1FFF_FFFF);
        let in_ram = self.b.ins().icmp_imm(IntCC::UnsignedLessThan, pa, n64rt::bus::RDRAM_SIZE as i64);
        let ok = self.b.ins().band(ok, in_ram);
        let ok = if size > 1 {
            let mis = self.b.ins().band_imm(v, size as i64 - 1);
            let aligned = self.b.ins().icmp_imm(IntCC::Equal, mis, 0);
            self.b.ins().band(ok, aligned)
        } else {
            ok
        };
        let pa64 = self.b.ins().uextend(self.ptr, pa);
        let ok = if store {
            // Read before the RDRAM check settles: keep the index inside the
            // table (8 MB of lines) whatever the address.
            let in_table = self.b.ins().band_imm(pa64, 0x7F_FFFF);
            let line = self.b.ins().ushr_imm(in_table, n64rt::bus::CODE_LINE_BITS as i64);
            let at = self.b.ins().iadd(self.code_lines, line);
            let flag = self.b.ins().uload8(types::I32, MemFlags::trusted(), at, 0);
            let clean = self.b.ins().icmp_imm(IntCC::Equal, flag, 0);
            self.b.ins().band(ok, clean)
        } else {
            ok
        };
        let fast = self.b.create_block();
        let slow = self.b.create_block();
        let join = self.b.create_block();
        self.b.ins().brif(ok, fast, &[], slow, &[]);

        self.b.switch_to_block(fast);
        let host = self.b.ins().iadd(self.rdram, pa64);
        let flags = MemFlags::trusted();
        if store {
            if self.journal {
                let sz = self.b.ins().iconst(types::I32, size as i64);
                let ctx = self.ctxv;
                // (ctx, u64, u32): same register layout as `three` swapped;
                // use the exact signature.
                let sig = self.journal_sig();
                self.call(sig, helpers::helper_journal as usize, &[ctx, pa64, sz]);
            }
            let val = self.rd(rt);
            match size {
                1 => {
                    self.b.ins().istore8(flags, val, host, 0);
                }
                2 => {
                    let h = self.b.ins().ireduce(types::I16, val);
                    let h = self.b.ins().bswap(h);
                    self.b.ins().store(flags, h, host, 0);
                }
                4 => {
                    let w = self.low32(val);
                    let w = self.b.ins().bswap(w);
                    self.b.ins().store(flags, w, host, 0);
                }
                _ => {
                    let d = self.b.ins().bswap(val);
                    self.b.ins().store(flags, d, host, 0);
                }
            }
        } else {
            let val = match (size, signed) {
                (1, true) => self.b.ins().sload8(types::I64, flags, host, 0),
                (1, false) => self.b.ins().uload8(types::I64, flags, host, 0),
                (2, _) => {
                    let h = self.b.ins().load(types::I16, flags, host, 0);
                    let h = self.b.ins().bswap(h);
                    if signed {
                        self.b.ins().sextend(types::I64, h)
                    } else {
                        self.b.ins().uextend(types::I64, h)
                    }
                }
                (4, _) => {
                    let w = self.b.ins().load(types::I32, flags, host, 0);
                    let w = self.b.ins().bswap(w);
                    if signed {
                        self.b.ins().sextend(types::I64, w)
                    } else {
                        self.b.ins().uextend(types::I64, w)
                    }
                }
                _ => {
                    let d = self.b.ins().load(types::I64, flags, host, 0);
                    self.b.ins().bswap(d)
                }
            };
            self.wr(rt, val);
        }
        self.bump();
        self.b.ins().jump(join, &[]);

        self.b.switch_to_block(slow);
        self.slow(insn, pos, in_delay);
        self.b.ins().jump(join, &[]);

        self.b.switch_to_block(join);
    }

    fn alu(&mut self, op: Op) {
        use Op::*;
        match op {
            Sll { rt, rd, sa } | Srl { rt, rd, sa } => {
                let v = self.rd(rt);
                let v = self.low32(v);
                let s = if matches!(op, Sll { .. }) { self.b.ins().ishl_imm(v, sa as i64) } else { self.b.ins().ushr_imm(v, sa as i64) };
                let s = self.sext32(s);
                self.wr(rd, s);
            }
            Sra { rt, rd, sa } => {
                let v = self.rd(rt);
                let s = self.b.ins().sshr_imm(v, sa as i64);
                let s = self.low32(s);
                let s = self.sext32(s);
                self.wr(rd, s);
            }
            Sllv { rs, rt, rd } | Srlv { rs, rt, rd } => {
                let v = self.rd(rt);
                let v = self.low32(v);
                let a = self.rd(rs);
                let a = self.low32(a);
                let a = self.b.ins().band_imm(a, 31);
                let s = if matches!(op, Sllv { .. }) { self.b.ins().ishl(v, a) } else { self.b.ins().ushr(v, a) };
                let s = self.sext32(s);
                self.wr(rd, s);
            }
            Srav { rs, rt, rd } => {
                let v = self.rd(rt);
                let a = self.rd(rs);
                let a = self.b.ins().band_imm(a, 31);
                let s = self.b.ins().sshr(v, a);
                let s = self.low32(s);
                let s = self.sext32(s);
                self.wr(rd, s);
            }
            Dsllv { rs, rt, rd } | Dsrlv { rs, rt, rd } | Dsrav { rs, rt, rd } => {
                let v = self.rd(rt);
                let a = self.rd(rs);
                let a = self.b.ins().band_imm(a, 63);
                let s = match op {
                    Dsllv { .. } => self.b.ins().ishl(v, a),
                    Dsrlv { .. } => self.b.ins().ushr(v, a),
                    _ => self.b.ins().sshr(v, a),
                };
                self.wr(rd, s);
            }
            Mfhi { rd } => {
                let v = self.rd_field(offset_of!(Cpu, hi));
                self.wr(rd, v);
            }
            Mflo { rd } => {
                let v = self.rd_field(offset_of!(Cpu, lo));
                self.wr(rd, v);
            }
            Mthi { rs } => {
                let v = self.rd(rs);
                self.wr_field(offset_of!(Cpu, hi), v);
            }
            Mtlo { rs } => {
                let v = self.rd(rs);
                self.wr_field(offset_of!(Cpu, lo), v);
            }
            Addu { rs, rt, rd } | Subu { rs, rt, rd } => {
                let a = self.rd(rs);
                let a = self.low32(a);
                let c = self.rd(rt);
                let c = self.low32(c);
                let add = matches!(op, Addu { .. }) && !self.plant;
                let s = if add { self.b.ins().iadd(a, c) } else { self.b.ins().isub(a, c) };
                let s = self.sext32(s);
                self.wr(rd, s);
            }
            And { rs, rt, rd } | Or { rs, rt, rd } | Xor { rs, rt, rd } | Nor { rs, rt, rd } | Daddu { rs, rt, rd } | Dsubu { rs, rt, rd } => {
                let a = self.rd(rs);
                let c = self.rd(rt);
                let s = match op {
                    And { .. } => self.b.ins().band(a, c),
                    Or { .. } => self.b.ins().bor(a, c),
                    Xor { .. } => self.b.ins().bxor(a, c),
                    Nor { .. } => {
                        let o = self.b.ins().bor(a, c);
                        self.b.ins().bnot(o)
                    }
                    Daddu { .. } => self.b.ins().iadd(a, c),
                    _ => self.b.ins().isub(a, c),
                };
                self.wr(rd, s);
            }
            Slt { rs, rt, rd } | Sltu { rs, rt, rd } => {
                let a = self.rd(rs);
                let c = self.rd(rt);
                let cc = if matches!(op, Slt { .. }) { IntCC::SignedLessThan } else { IntCC::UnsignedLessThan };
                let f = self.b.ins().icmp(cc, a, c);
                let f = self.b.ins().uextend(types::I64, f);
                self.wr(rd, f);
            }
            Dsll { rt, rd, sa } | Dsrl { rt, rd, sa } | Dsra { rt, rd, sa } | Dsll32 { rt, rd, sa } | Dsrl32 { rt, rd, sa }
            | Dsra32 { rt, rd, sa } => {
                let v = self.rd(rt);
                let sa = match op {
                    Dsll32 { .. } | Dsrl32 { .. } | Dsra32 { .. } => sa as i64 + 32,
                    _ => sa as i64,
                };
                let s = match op {
                    Dsll { .. } | Dsll32 { .. } => self.b.ins().ishl_imm(v, sa),
                    Dsrl { .. } | Dsrl32 { .. } => self.b.ins().ushr_imm(v, sa),
                    _ => self.b.ins().sshr_imm(v, sa),
                };
                self.wr(rd, s);
            }
            Addiu { rs, rt, imm } => {
                let a = self.rd(rs);
                let a = self.low32(a);
                let s = self.b.ins().iadd_imm(a, imm as i64);
                let s = self.sext32(s);
                self.wr(rt, s);
            }
            Daddiu { rs, rt, imm } => {
                let a = self.rd(rs);
                let s = self.b.ins().iadd_imm(a, imm as i64);
                self.wr(rt, s);
            }
            Slti { rs, rt, imm } | Sltiu { rs, rt, imm } => {
                let a = self.rd(rs);
                let cc = if matches!(op, Slti { .. }) { IntCC::SignedLessThan } else { IntCC::UnsignedLessThan };
                let f = self.b.ins().icmp_imm(cc, a, imm as i64);
                let f = self.b.ins().uextend(types::I64, f);
                self.wr(rt, f);
            }
            Andi { rs, rt, imm } | Ori { rs, rt, imm } | Xori { rs, rt, imm } => {
                let a = self.rd(rs);
                let k = imm as u16 as i64;
                let s = match op {
                    Andi { .. } => self.b.ins().band_imm(a, k),
                    Ori { .. } => self.b.ins().bor_imm(a, k),
                    _ => self.b.ins().bxor_imm(a, k),
                };
                self.wr(rt, s);
            }
            Lui { rt, imm } => {
                let v = self.c64(((imm as u16 as u32) << 16) as i32 as i64 as u64);
                self.wr(rt, v);
            }
            Mult { rs, rt } | Multu { rs, rt } => {
                let a = self.rd(rs);
                let a = self.low32(a);
                let c = self.rd(rt);
                let c = self.low32(c);
                let (a, c) = if matches!(op, Mult { .. }) {
                    (self.b.ins().sextend(types::I64, a), self.b.ins().sextend(types::I64, c))
                } else {
                    (self.b.ins().uextend(types::I64, a), self.b.ins().uextend(types::I64, c))
                };
                let p = self.b.ins().imul(a, c);
                let lo = self.low32(p);
                let lo = self.sext32(lo);
                let hi = self.b.ins().ushr_imm(p, 32);
                let hi = self.low32(hi);
                let hi = self.sext32(hi);
                self.wr_field(offset_of!(Cpu, lo), lo);
                self.wr_field(offset_of!(Cpu, hi), hi);
            }
            Div { rs, rt } => {
                // As the VR4300 (and the interpreter): x/0 gives lo = -1 for
                // x >= 0 else 1, hi = x; MIN/-1 gives lo = MIN, hi = 0.
                let n = self.rd(rs);
                let n = self.low32(n);
                let d = self.rd(rt);
                let d = self.low32(d);
                let zero = self.b.ins().icmp_imm(IntCC::Equal, d, 0);
                let n_min = self.b.ins().icmp_imm(IntCC::Equal, n, i32::MIN as i64);
                let d_m1 = self.b.ins().icmp_imm(IntCC::Equal, d, -1);
                let ovf = self.b.ins().band(n_min, d_m1);
                let special = self.b.ins().bor(zero, ovf);
                let one = self.b.ins().iconst(types::I32, 1);
                let safe = self.b.ins().select(special, one, d);
                let q = self.b.ins().sdiv(n, safe);
                let r = self.b.ins().srem(n, safe);
                // Overflow: n / 1 = MIN and n % 1 = 0 already. Zero: patch.
                let neg = self.b.ins().icmp_imm(IntCC::SignedLessThan, n, 0);
                let m1 = self.b.ins().iconst(types::I32, -1);
                let zq = self.b.ins().select(neg, one, m1);
                let q = self.b.ins().select(zero, zq, q);
                let r = self.b.ins().select(zero, n, r);
                let q = self.sext32(q);
                let r = self.sext32(r);
                self.wr_field(offset_of!(Cpu, lo), q);
                self.wr_field(offset_of!(Cpu, hi), r);
            }
            Divu { rs, rt } => {
                // x/0 gives lo = all ones (u64::MAX), hi = x (sign-extended).
                let n = self.rd(rs);
                let n = self.low32(n);
                let d = self.rd(rt);
                let d = self.low32(d);
                let zero = self.b.ins().icmp_imm(IntCC::Equal, d, 0);
                let one = self.b.ins().iconst(types::I32, 1);
                let safe = self.b.ins().select(zero, one, d);
                let q = self.b.ins().udiv(n, safe);
                let r = self.b.ins().urem(n, safe);
                let q = self.sext32(q);
                let all = self.b.ins().iconst(types::I64, -1);
                let q = self.b.ins().select(zero, all, q);
                let r = self.b.ins().select(zero, n, r);
                let r = self.sext32(r);
                self.wr_field(offset_of!(Cpu, lo), q);
                self.wr_field(offset_of!(Cpu, hi), r);
            }
            _ => unreachable!("not a native ALU op: {op:?}"),
        }
    }

    /// A native branch: (condition or None for always, target, likely, link
    /// register). Reads its operands before the link write and the slot.
    fn branch(&mut self, op: Op, pc: u64) -> (Option<Value>, Value, bool, Option<u8>) {
        use Op::*;
        let rel = |imm: i16| pc.wrapping_add(4).wrapping_add(((imm as i64) << 2) as u64);
        let region = pc.wrapping_add(4) & !0x0FFF_FFFF;
        let zero_cmp = |e: &mut Self, rs: u8, cc: IntCC| {
            let v = e.rd(rs);
            e.b.ins().icmp_imm(cc, v, 0)
        };
        match op {
            Beq { rs, rt, imm } | Bne { rs, rt, imm } | Beql { rs, rt, imm } | Bnel { rs, rt, imm } => {
                let a = self.rd(rs);
                let c = self.rd(rt);
                let cc = if matches!(op, Beq { .. } | Beql { .. }) { IntCC::Equal } else { IntCC::NotEqual };
                let f = self.b.ins().icmp(cc, a, c);
                let t = self.c64(rel(imm));
                (Some(f), t, matches!(op, Beql { .. } | Bnel { .. }), None)
            }
            Blez { rs, imm } | Blezl { rs, imm } => {
                let f = zero_cmp(self, rs, IntCC::SignedLessThanOrEqual);
                let t = self.c64(rel(imm));
                (Some(f), t, matches!(op, Blezl { .. }), None)
            }
            Bgtz { rs, imm } | Bgtzl { rs, imm } => {
                let f = zero_cmp(self, rs, IntCC::SignedGreaterThan);
                let t = self.c64(rel(imm));
                (Some(f), t, matches!(op, Bgtzl { .. }), None)
            }
            Bltz { rs, imm } | Bltzl { rs, imm } | Bltzal { rs, imm } | Bltzall { rs, imm } => {
                let f = zero_cmp(self, rs, IntCC::SignedLessThan);
                let t = self.c64(rel(imm));
                let link = matches!(op, Bltzal { .. } | Bltzall { .. }).then_some(31);
                (Some(f), t, matches!(op, Bltzl { .. } | Bltzall { .. }), link)
            }
            Bgez { rs, imm } | Bgezl { rs, imm } | Bgezal { rs, imm } | Bgezall { rs, imm } => {
                let f = zero_cmp(self, rs, IntCC::SignedGreaterThanOrEqual);
                let t = self.c64(rel(imm));
                let link = matches!(op, Bgezal { .. } | Bgezall { .. }).then_some(31);
                (Some(f), t, matches!(op, Bgezl { .. } | Bgezall { .. }), link)
            }
            J { target } => {
                let t = self.c64(region | target as u64);
                (None, t, false, None)
            }
            Jal { target } => {
                let t = self.c64(region | target as u64);
                (None, t, false, Some(31))
            }
            Jr { rs } => {
                let t = self.rd(rs);
                (None, t, false, None)
            }
            Jalr { rs, rd } => {
                let t = self.rd(rs);
                (None, t, false, Some(rd))
            }
            _ => unreachable!("not a native branch: {op:?}"),
        }
    }
}

impl Compiler {
    pub fn new() -> Compiler {
        Compiler::with_arena(CODE_ARENA)
    }

    /// A compiler whose code lives in an arena of `bytes`.
    pub fn with_arena(bytes: usize) -> Compiler {
        let mut flags = settings::builder();
        flags.set("opt_level", "speed").expect("known flag");
        flags.set("is_pic", "false").expect("known flag");
        let isa = cranelift_native::builder()
            .expect("this CPU is supported by Cranelift")
            .finish(settings::Flags::new(flags))
            .expect("a valid ISA");
        let used = Arc::new(AtomicUsize::new(0));
        let mut builder = JITBuilder::with_isa(isa, cranelift_module::default_libcall_names());
        builder.memory_provider(Box::new(crate::mem::CountedArena::new(bytes, used.clone())));
        let module = JITModule::new(builder);
        let ctx = module.make_context();
        Compiler {
            module,
            ctx,
            fctx: FunctionBuilderContext::new(),
            count: 0,
            used,
            arena: bytes,
            native_insns: 0,
            helper_insns: 0,
            journal: false,
            plant_addu_as_subu: false,
        }
    }

    /// Blocks compiled so far.
    pub fn compiled(&self) -> u64 {
        self.count
    }

    /// Bytes of code memory used, and the arena's size.
    pub fn code_bytes(&self) -> (usize, usize) {
        (self.used.load(Ordering::Relaxed), self.arena)
    }

    /// Frees all of this compiler's code memory.
    ///
    /// # Safety
    /// No block it compiled may run again, nor be running now.
    pub unsafe fn free(self) {
        // SAFETY: as the caller guarantees.
        unsafe { self.module.free_memory() };
    }

    /// Compiles one block and makes it executable.
    pub fn compile(&mut self, insns: &[Insn]) -> BlockFn {
        let id = self.define(insns);
        self.module.finalize_definitions().expect("finalize block");
        self.code_of(id)
    }

    /// Compiles many blocks, making them executable together (one memory
    /// protection change instead of one per block).
    pub fn compile_many(&mut self, blocks: &[Vec<Insn>]) -> Vec<BlockFn> {
        for b in blocks {
            self.count(b);
        }
        // Machine code is built on every core; our code has no relocations
        // (helper addresses are constants), so the bytes go in as they are.
        let opts = BuildOpts {
            ptr: self.module.target_config().pointer_type(),
            cc: self.module.isa().default_call_conv(),
            journal: self.journal,
            plant: self.plant_addu_as_subu,
        };
        let sig = self.block_sig();
        let isa = self.module.isa();
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(32);
        let chunk = blocks.len().div_ceil(threads).max(1);
        let compiled: Vec<(Vec<u8>, u32)> = std::thread::scope(|scope| {
            let handles: Vec<_> = blocks
                .chunks(chunk)
                .map(|part| {
                    let sig = sig.clone();
                    scope.spawn(move || {
                        let mut ctx = Context::new();
                        let mut fctx = FunctionBuilderContext::new();
                        let mut out = Vec::with_capacity(part.len());
                        for insns in part {
                            ctx.func.signature = sig.clone();
                            build_block(&mut ctx.func, &mut fctx, insns, opts);
                            let code = ctx
                                .compile(isa, &mut cranelift_codegen::control::ControlPlane::default())
                                .expect("compile block");
                            assert!(code.buffer.relocs().is_empty(), "block code must not need relocations");
                            out.push((code.code_buffer().to_vec(), code.buffer.alignment));
                            ctx.clear();
                        }
                        out
                    })
                })
                .collect();
            handles.into_iter().flat_map(|h| h.join().expect("compiler thread")).collect()
        });
        let ids: Vec<_> = compiled
            .iter()
            .map(|(bytes, align)| {
                let id = self.declare();
                self.module.define_function_bytes(id, *align as u64, bytes, &[]).expect("define block");
                id
            })
            .collect();
        self.module.finalize_definitions().expect("finalize blocks");
        ids.into_iter().map(|id| self.code_of(id)).collect()
    }

    fn code_of(&mut self, id: cranelift_module::FuncId) -> BlockFn {
        let code = self.module.get_finalized_function(id);
        // SAFETY: every block function is built with exactly this signature.
        unsafe { std::mem::transmute::<*const u8, BlockFn>(code) }
    }

    fn count(&mut self, insns: &[Insn]) {
        for i in insns {
            if emits_natively(i.word) {
                self.native_insns += 1;
            } else {
                self.helper_insns += 1;
            }
        }
    }

    fn block_sig(&self) -> Signature {
        let mut sig = self.module.make_signature();
        sig.params.push(AbiParam::new(self.module.target_config().pointer_type()));
        sig
    }

    fn declare(&mut self) -> cranelift_module::FuncId {
        let name = format!("block{}", self.count);
        self.count += 1;
        let sig = self.block_sig();
        self.module.declare_function(&name, Linkage::Local, &sig).expect("declare block")
    }

    fn define(&mut self, insns: &[Insn]) -> cranelift_module::FuncId {
        self.count(insns);
        let opts = BuildOpts {
            ptr: self.module.target_config().pointer_type(),
            cc: self.module.isa().default_call_conv(),
            journal: self.journal,
            plant: self.plant_addu_as_subu,
        };
        self.ctx.func.signature = self.block_sig();
        build_block(&mut self.ctx.func, &mut self.fctx, insns, opts);
        let id = self.declare();
        self.module.define_function(id, &mut self.ctx).expect("compile block");
        self.module.clear_context(&mut self.ctx);
        id
    }
}

/// What building a block's IR depends on, apart from the instructions.
#[derive(Clone, Copy)]
struct BuildOpts {
    ptr: Type,
    cc: cranelift_codegen::isa::CallConv,
    journal: bool,
    plant: bool,
}

/// Builds the IR of one block into `func` (whose signature is set).
fn build_block(func: &mut cranelift_codegen::ir::Function, fctx: &mut FunctionBuilderContext, insns: &[Insn], o: BuildOpts) {
    {
        let (ptr, cc) = (o.ptr, o.cc);

        let mut exec_sig = Signature::new(cc);
        exec_sig.params.extend([AbiParam::new(ptr), AbiParam::new(types::I64), AbiParam::new(types::I32), AbiParam::new(types::I32)]);
        exec_sig.returns.push(AbiParam::new(types::I32));
        let mut two_sig = Signature::new(cc);
        two_sig.params.extend([AbiParam::new(ptr), AbiParam::new(types::I32)]);
        // (ctx, u32, u32) and (ctx, u32, u64) share a register layout on
        // x86-64; give each its exact signature anyway.
        let mut three_sig = Signature::new(cc);
        three_sig.params.extend([AbiParam::new(ptr), AbiParam::new(types::I32), AbiParam::new(types::I64)]);

        let mut b = FunctionBuilder::new(func, fctx);
        let exec = b.import_signature(exec_sig);
        let two = b.import_signature(two_sig);
        let three = b.import_signature(three_sig);
        let entry = b.create_block();
        let exit = b.create_block();
        b.append_block_params_for_function_params(entry);
        b.switch_to_block(entry);
        let ctxv = b.block_params(entry)[0];
        let cpu = b.ins().load(ptr, MemFlags::trusted(), ctxv, offset_of!(JitCtx, cpu) as i32);
        let rdram = b.ins().load(ptr, MemFlags::trusted(), ctxv, offset_of!(JitCtx, rdram) as i32);
        let code_lines = b.ins().load(ptr, MemFlags::trusted(), ctxv, offset_of!(JitCtx, code_lines) as i32);
        let pend = Variable::from_u32(0);
        b.declare_var(pend, types::I32);
        let zero = b.ins().iconst(types::I32, 0);
        b.def_var(pend, zero);
        let (journal, plant) = (o.journal, o.plant);
        let mut e = Emit { b, ptr, ctxv, cpu, rdram, code_lines, pend, exec, two, three, exit, journal, plant, fr: None };

        let mut ended = false;
        let mut i = 0;
        while i < insns.len() {
            let insn = insns[i];
            let op = decode(insn.word);
            if op.is_branch() && i + 1 < insns.len() {
                let slot = insns[i + 1];
                let fall = insn.pc.wrapping_add(8);
                if is_native_branch(&op) {
                    let (cond, target, likely, link) = e.branch(op, insn.pc);
                    if let Some(l) = link {
                        let ra = e.c64(fall);
                        e.wr(l, ra);
                    }
                    e.bump();
                    if likely {
                        let cond = cond.expect("likely branches are conditional");
                        let slot_blk = e.b.create_block();
                        let skip_blk = e.b.create_block();
                        e.b.ins().brif(cond, slot_blk, &[], skip_blk, &[]);
                        e.b.switch_to_block(skip_blk);
                        let f = e.c64(fall);
                        e.finish(f);
                        e.b.switch_to_block(slot_blk);
                        e.plain(slot, i as u32 + 1, true);
                        e.finish(target);
                    } else {
                        let dest = match cond {
                            Some(c) => {
                                let f = e.c64(fall);
                                e.b.ins().select(c, target, f)
                            }
                            None => target,
                        };
                        e.plain(slot, i as u32 + 1, true);
                        e.finish(dest);
                    }
                } else {
                    // A branch the interpreter decides (BC1T and the like).
                    e.sync(i as u32);
                    let r = e.helper(insn, false);
                    let slot_blk = e.b.create_block();
                    let is_branch = e.b.ins().icmp_imm(IntCC::Equal, r, helpers::BRANCH as i64);
                    e.b.ins().brif(is_branch, slot_blk, &[], exit, &[]);
                    e.b.switch_to_block(slot_blk);
                    e.plain(slot, i as u32 + 1, true);
                    let n = e.b.use_var(e.pend);
                    let ctx = e.ctxv;
                    e.call(e.two, helpers::helper_finish_branch as usize, &[ctx, n]);
                    e.b.ins().jump(exit, &[]);
                }
                ended = true;
                break;
            }
            e.plain(insn, i as u32, false);
            i += 1;
        }
        if !ended {
            let last = insns.last().map_or(0, |l| l.pc.wrapping_add(4));
            let pcv = e.c64(last);
            e.finish(pcv);
        }
        let mut b = e.b;
        b.switch_to_block(exit);
        b.ins().return_(&[]);
        b.seal_all_blocks();
        b.finalize();
    }
}
