//! COP1, the floating-point unit.
//!
//! Results never depend on the host's NaN payloads: every NaN an operation
//! produces is replaced by the VR4300's canonical quiet NaN, so two players'
//! machines compute identical bits.

use crate::cop0::{EXC_CPU, EXC_FPE, STATUS_CU1, STATUS_FR};
use crate::{Bus, Cpu};
use vr4300::{FpFmt, FpOp, Op};

pub const NAN_S: u32 = 0x7FBF_FFFF;
pub const NAN_D: u64 = 0x7FF7_FFFF_FFFF_FFFF;

// FCR31 bits.
const COND: u32 = 1 << 23;
const CAUSE_SHIFT: u32 = 12;
const ENABLE_SHIFT: u32 = 7;
const FLAG_SHIFT: u32 = 2;
// Exception bit indices within cause/enable/flag: I U O Z V (E is cause only).
const X_O: u32 = 2;
const X_Z: u32 = 3;
const X_V: u32 = 4;
const CAUSE_E: u32 = 1 << 17;

#[derive(Debug, Clone, Default)]
pub struct Fpu {
    pub fgr: [u64; 32],
    pub fcr31: u32,
}

#[derive(Clone, Copy)]
enum Val {
    S(f32),
    D(f64),
}

/// What an operation raised, before it is applied to FCR31.
#[derive(Default)]
struct Raised {
    bits: u32,
    unimplemented: bool,
}

impl Cpu {
    fn fr(&self) -> bool {
        self.cop0.status & STATUS_FR != 0
    }

    fn get32(&self, n: u8) -> u32 {
        let n = n as usize;
        if self.fr() || n & 1 == 0 {
            self.fpu.fgr[n] as u32
        } else {
            (self.fpu.fgr[n - 1] >> 32) as u32
        }
    }

    fn set32(&mut self, n: u8, v: u32) {
        let n = n as usize;
        if self.fr() || n & 1 == 0 {
            self.fpu.fgr[n] = (self.fpu.fgr[n] & !0xFFFF_FFFF) | v as u64;
        } else {
            self.fpu.fgr[n - 1] = (self.fpu.fgr[n - 1] & 0xFFFF_FFFF) | ((v as u64) << 32);
        }
    }

    fn get64(&self, n: u8) -> u64 {
        let n = n as usize;
        if self.fr() {
            self.fpu.fgr[n]
        } else {
            self.fpu.fgr[n & !1]
        }
    }

    fn set64(&mut self, n: u8, v: u64) {
        let n = n as usize;
        if self.fr() {
            self.fpu.fgr[n] = v;
        } else {
            self.fpu.fgr[n & !1] = v;
        }
    }

    fn read_val(&self, fmt: FpFmt, n: u8) -> Val {
        match fmt {
            FpFmt::S => Val::S(f32::from_bits(self.get32(n))),
            FpFmt::D => Val::D(f64::from_bits(self.get64(n))),
            FpFmt::W => Val::D(self.get32(n) as i32 as f64),
            FpFmt::L => Val::D(self.get64(n) as i64 as f64),
        }
    }

    fn write_val(&mut self, n: u8, v: Val) {
        match v {
            Val::S(f) => self.set32(n, if f.is_nan() { NAN_S } else { f.to_bits() }),
            Val::D(f) => self.set64(n, if f.is_nan() { NAN_D } else { f.to_bits() }),
        }
    }

    /// Applies raised bits to FCR31; returns false if an exception was taken.
    fn fpu_raise(&mut self, r: Raised) -> bool {
        let cause = (r.bits << CAUSE_SHIFT) | if r.unimplemented { CAUSE_E } else { 0 };
        self.fpu.fcr31 = (self.fpu.fcr31 & !(0x3F << CAUSE_SHIFT)) | cause;
        let enabled = (self.fpu.fcr31 >> ENABLE_SHIFT) & 0x1F;
        if r.unimplemented || r.bits & enabled != 0 {
            self.exception(EXC_FPE, false);
            return false;
        }
        self.fpu.fcr31 |= r.bits << FLAG_SHIFT;
        true
    }

    /// Integer conversion in the given rounding mode (0 nearest-even,
    /// 1 zero, 2 up, 3 down). None when out of range or NaN.
    fn to_int(v: f64, mode: u32, wide: bool) -> Option<i64> {
        let r = match mode {
            0 => v.round_ties_even(),
            1 => v.trunc(),
            2 => v.ceil(),
            _ => v.floor(),
        };
        let (lo, hi) = if wide { (-9.223_372_036_854_775_8e18, 9.223_372_036_854_775_8e18) } else { (-2147483648.0, 2147483648.0) };
        if r.is_nan() || r < lo || r >= hi {
            None
        } else {
            Some(r as i64)
        }
    }

    pub(crate) fn exec_cop1(&mut self, op: Op, word: u32, bus: &mut impl Bus) {
        if self.cop0.status & STATUS_CU1 == 0 {
            self.exception(EXC_CPU, false);
            self.cop0.cause = (self.cop0.cause & !(3 << 28)) | (1 << 28);
            return;
        }
        use Op::*;
        match op {
            Mfc1 { rt, fs } => self.gpr[rt as usize] = self.get32(fs) as i32 as i64 as u64,
            Dmfc1 { rt, fs } => self.gpr[rt as usize] = self.get64(fs),
            Mtc1 { rt, fs } => {
                let v = self.gpr[rt as usize] as u32;
                self.set32(fs, v)
            }
            Dmtc1 { rt, fs } => {
                let v = self.gpr[rt as usize];
                self.set64(fs, v)
            }
            Cfc1 { rt, fs } => {
                let v = match fs {
                    0 => 0x0A00,
                    31 => self.fpu.fcr31,
                    _ => 0,
                };
                self.gpr[rt as usize] = v as i32 as i64 as u64;
            }
            Ctc1 { rt, fs } => {
                if fs == 31 {
                    self.fpu.fcr31 = self.gpr[rt as usize] as u32 & 0x0183_FFFF;
                    let cause = (self.fpu.fcr31 >> CAUSE_SHIFT) & 0x3F;
                    let enabled = ((self.fpu.fcr31 >> ENABLE_SHIFT) & 0x1F) | 0x20;
                    if cause & enabled != 0 {
                        self.exception(EXC_FPE, false);
                    }
                }
            }
            Bc1 { tf, likely, imm } => {
                let c = self.fpu.fcr31 & COND != 0;
                let t = self.cur_pc.wrapping_add(4).wrapping_add(((imm as i64) << 2) as u64);
                self.branch(c == tf, t, likely);
            }
            Lwc1 { rs, ft, imm } => {
                let va = self.gpr[rs as usize].wrapping_add(imm as i64 as u64);
                if let Some(v) = self.load32(bus, va) {
                    self.set32(ft, v);
                }
            }
            Ldc1 { rs, ft, imm } => {
                let va = self.gpr[rs as usize].wrapping_add(imm as i64 as u64);
                if let Some(v) = self.load64(bus, va) {
                    self.set64(ft, v);
                }
            }
            Swc1 { rs, ft, imm } => {
                let va = self.gpr[rs as usize].wrapping_add(imm as i64 as u64);
                let v = self.get32(ft);
                self.store32(bus, va, v);
            }
            Sdc1 { rs, ft, imm } => {
                let va = self.gpr[rs as usize].wrapping_add(imm as i64 as u64);
                let v = self.get64(ft);
                self.store64(bus, va, v);
            }
            Fpu { fmt, op, ft, fs, fd } => self.fpu_op(fmt, op, ft, fs, fd, word),
            _ => self.unimplemented_op(word),
        }
    }

    fn fpu_op(&mut self, fmt: FpFmt, op: FpOp, ft: u8, fs: u8, fd: u8, word: u32) {
        let rm = self.fpu.fcr31 & 3;
        let a = self.read_val(fmt, fs);
        let b = self.read_val(fmt, ft);
        let mut r = Raised::default();
        // Arithmetic is defined on S and D only.
        let arith = matches!(fmt, FpFmt::S | FpFmt::D);
        let binop = |x: Val, y: Val, r: &mut Raised, f32op: fn(f32, f32) -> f32, f64op: fn(f64, f64) -> f64| {
            let out = match (x, y) {
                (Val::S(x), Val::S(y)) => {
                    let o = f32op(x, y);
                    if o.is_nan() && !x.is_nan() && !y.is_nan() {
                        r.bits |= 1 << X_V;
                    }
                    if o.is_infinite() && x.is_finite() && y.is_finite() {
                        r.bits |= 1 << X_O;
                    }
                    Val::S(o)
                }
                (Val::D(x), Val::D(y)) => {
                    let o = f64op(x, y);
                    if o.is_nan() && !x.is_nan() && !y.is_nan() {
                        r.bits |= 1 << X_V;
                    }
                    if o.is_infinite() && x.is_finite() && y.is_finite() {
                        r.bits |= 1 << X_O;
                    }
                    Val::D(o)
                }
                _ => unreachable!(),
            };
            out
        };
        let result: Option<Val> = match op {
            FpOp::Add if arith => Some(binop(a, b, &mut r, |x, y| x + y, |x, y| x + y)),
            FpOp::Sub if arith => Some(binop(a, b, &mut r, |x, y| x - y, |x, y| x - y)),
            FpOp::Mul if arith => Some(binop(a, b, &mut r, |x, y| x * y, |x, y| x * y)),
            FpOp::Div if arith => {
                let zero = match b {
                    Val::S(y) => y == 0.0,
                    Val::D(y) => y == 0.0,
                };
                let num_finite_nonzero = match a {
                    Val::S(x) => x.is_finite() && x != 0.0,
                    Val::D(x) => x.is_finite() && x != 0.0,
                };
                let out = binop(a, b, &mut r, |x, y| x / y, |x, y| x / y);
                if zero && num_finite_nonzero {
                    r.bits = (r.bits & !(1 << X_O)) | (1 << X_Z);
                }
                Some(out)
            }
            FpOp::Sqrt if arith => Some(match a {
                Val::S(x) => {
                    if x < 0.0 {
                        r.bits |= 1 << X_V;
                    }
                    Val::S(x.sqrt())
                }
                Val::D(x) => {
                    if x < 0.0 {
                        r.bits |= 1 << X_V;
                    }
                    Val::D(x.sqrt())
                }
            }),
            FpOp::Abs if arith => Some(match a {
                Val::S(x) => Val::S(x.abs()),
                Val::D(x) => Val::D(x.abs()),
            }),
            FpOp::Neg if arith => Some(match a {
                Val::S(x) => Val::S(-x),
                Val::D(x) => Val::D(-x),
            }),
            FpOp::Mov if arith => {
                // A move copies bits, NaN payloads included.
                match fmt {
                    FpFmt::S => {
                        let v = self.get32(fs);
                        self.set32(fd, v)
                    }
                    _ => {
                        let v = self.get64(fs);
                        self.set64(fd, v)
                    }
                }
                return;
            }
            FpOp::RoundW | FpOp::TruncW | FpOp::CeilW | FpOp::FloorW | FpOp::CvtW
            | FpOp::RoundL | FpOp::TruncL | FpOp::CeilL | FpOp::FloorL | FpOp::CvtL
                if arith =>
            {
                let mode = match op {
                    FpOp::RoundW | FpOp::RoundL => 0,
                    FpOp::TruncW | FpOp::TruncL => 1,
                    FpOp::CeilW | FpOp::CeilL => 2,
                    FpOp::FloorW | FpOp::FloorL => 3,
                    _ => rm,
                };
                let wide = matches!(op, FpOp::RoundL | FpOp::TruncL | FpOp::CeilL | FpOp::FloorL | FpOp::CvtL);
                let v = match a {
                    Val::S(x) => x as f64,
                    Val::D(x) => x,
                };
                match Self::to_int(v, mode, wide) {
                    Some(i) => {
                        if !self.fpu_raise(r) {
                            return;
                        }
                        if wide {
                            self.set64(fd, i as u64);
                        } else {
                            self.set32(fd, i as u32);
                        }
                    }
                    None => {
                        self.log_fpu_once(word, "integer conversion out of range or NaN");
                        r.unimplemented = true;
                        self.fpu_raise(r);
                    }
                }
                return;
            }
            FpOp::CvtS => Some(match a {
                Val::S(x) => Val::S(x),
                Val::D(x) => Val::S(x as f32),
            }),
            FpOp::CvtD => Some(match a {
                Val::S(x) => Val::D(x as f64),
                Val::D(x) => Val::D(x),
            }),
            FpOp::C(cond) if arith => {
                let (x, y) = match (a, b) {
                    (Val::S(x), Val::S(y)) => (x as f64, y as f64),
                    (Val::D(x), Val::D(y)) => (x, y),
                    _ => unreachable!(),
                };
                let unordered = x.is_nan() || y.is_nan();
                let c = (unordered && cond & 1 != 0)
                    || (!unordered && x == y && cond & 2 != 0)
                    || (!unordered && x < y && cond & 4 != 0);
                if unordered && cond & 8 != 0 {
                    r.bits |= 1 << X_V;
                }
                if !self.fpu_raise(r) {
                    return;
                }
                if c {
                    self.fpu.fcr31 |= COND;
                } else {
                    self.fpu.fcr31 &= !COND;
                }
                return;
            }
            _ => None,
        };
        let Some(v) = result else {
            self.unimplemented_op(word);
            return;
        };
        if rm != 0 && matches!(op, FpOp::Add | FpOp::Sub | FpOp::Mul | FpOp::Div | FpOp::Sqrt | FpOp::CvtS | FpOp::CvtD) {
            self.log_fpu_once(word, "rounding mode other than nearest: result rounded to nearest");
        }
        if self.fpu_raise(r) {
            self.write_val(fd, v);
        }
    }

    fn log_fpu_once(&mut self, word: u32, what: &str) {
        if self.logged_fpu.insert(self.cur_pc) {
            eprintln!("cfinterp: FPU at {:08X} ({word:08X}): {what}", self.cur_pc as u32);
        }
    }
}
