//! Instruction decoding for the VR4300 (MIPS III, as the N64 uses it).

/// Floating-point operand format (the `fmt` field of COP1 arithmetic).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FpFmt {
    S,
    D,
    W,
    L,
}

/// COP1 arithmetic and conversion operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FpOp {
    Add,
    Sub,
    Mul,
    Div,
    Sqrt,
    Abs,
    Mov,
    Neg,
    RoundL,
    TruncL,
    CeilL,
    FloorL,
    RoundW,
    TruncW,
    CeilW,
    FloorW,
    CvtS,
    CvtD,
    CvtW,
    CvtL,
    /// `C.cond.fmt`: the low 4 bits of the function field.
    C(u8),
}

/// One decoded instruction. Register fields are 0..=31; `imm` is the raw
/// 16-bit immediate as signed (logical ops reinterpret it as `u16`);
/// `target` is the jump field shifted to a byte offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    // SPECIAL
    Sll { rt: u8, rd: u8, sa: u8 },
    Srl { rt: u8, rd: u8, sa: u8 },
    Sra { rt: u8, rd: u8, sa: u8 },
    Sllv { rs: u8, rt: u8, rd: u8 },
    Srlv { rs: u8, rt: u8, rd: u8 },
    Srav { rs: u8, rt: u8, rd: u8 },
    Jr { rs: u8 },
    Jalr { rs: u8, rd: u8 },
    Syscall,
    Break,
    Sync,
    Mfhi { rd: u8 },
    Mthi { rs: u8 },
    Mflo { rd: u8 },
    Mtlo { rs: u8 },
    Dsllv { rs: u8, rt: u8, rd: u8 },
    Dsrlv { rs: u8, rt: u8, rd: u8 },
    Dsrav { rs: u8, rt: u8, rd: u8 },
    Mult { rs: u8, rt: u8 },
    Multu { rs: u8, rt: u8 },
    Div { rs: u8, rt: u8 },
    Divu { rs: u8, rt: u8 },
    Dmult { rs: u8, rt: u8 },
    Dmultu { rs: u8, rt: u8 },
    Ddiv { rs: u8, rt: u8 },
    Ddivu { rs: u8, rt: u8 },
    Add { rs: u8, rt: u8, rd: u8 },
    Addu { rs: u8, rt: u8, rd: u8 },
    Sub { rs: u8, rt: u8, rd: u8 },
    Subu { rs: u8, rt: u8, rd: u8 },
    And { rs: u8, rt: u8, rd: u8 },
    Or { rs: u8, rt: u8, rd: u8 },
    Xor { rs: u8, rt: u8, rd: u8 },
    Nor { rs: u8, rt: u8, rd: u8 },
    Slt { rs: u8, rt: u8, rd: u8 },
    Sltu { rs: u8, rt: u8, rd: u8 },
    Dadd { rs: u8, rt: u8, rd: u8 },
    Daddu { rs: u8, rt: u8, rd: u8 },
    Dsub { rs: u8, rt: u8, rd: u8 },
    Dsubu { rs: u8, rt: u8, rd: u8 },
    Tge { rs: u8, rt: u8 },
    Tgeu { rs: u8, rt: u8 },
    Tlt { rs: u8, rt: u8 },
    Tltu { rs: u8, rt: u8 },
    Teq { rs: u8, rt: u8 },
    Tne { rs: u8, rt: u8 },
    Dsll { rt: u8, rd: u8, sa: u8 },
    Dsrl { rt: u8, rd: u8, sa: u8 },
    Dsra { rt: u8, rd: u8, sa: u8 },
    Dsll32 { rt: u8, rd: u8, sa: u8 },
    Dsrl32 { rt: u8, rd: u8, sa: u8 },
    Dsra32 { rt: u8, rd: u8, sa: u8 },
    // REGIMM
    Bltz { rs: u8, imm: i16 },
    Bgez { rs: u8, imm: i16 },
    Bltzl { rs: u8, imm: i16 },
    Bgezl { rs: u8, imm: i16 },
    Bltzal { rs: u8, imm: i16 },
    Bgezal { rs: u8, imm: i16 },
    Bltzall { rs: u8, imm: i16 },
    Bgezall { rs: u8, imm: i16 },
    Tgei { rs: u8, imm: i16 },
    Tgeiu { rs: u8, imm: i16 },
    Tlti { rs: u8, imm: i16 },
    Tltiu { rs: u8, imm: i16 },
    Teqi { rs: u8, imm: i16 },
    Tnei { rs: u8, imm: i16 },
    // Jumps and branches
    J { target: u32 },
    Jal { target: u32 },
    Beq { rs: u8, rt: u8, imm: i16 },
    Bne { rs: u8, rt: u8, imm: i16 },
    Blez { rs: u8, imm: i16 },
    Bgtz { rs: u8, imm: i16 },
    Beql { rs: u8, rt: u8, imm: i16 },
    Bnel { rs: u8, rt: u8, imm: i16 },
    Blezl { rs: u8, imm: i16 },
    Bgtzl { rs: u8, imm: i16 },
    // Immediate arithmetic
    Addi { rs: u8, rt: u8, imm: i16 },
    Addiu { rs: u8, rt: u8, imm: i16 },
    Slti { rs: u8, rt: u8, imm: i16 },
    Sltiu { rs: u8, rt: u8, imm: i16 },
    Andi { rs: u8, rt: u8, imm: i16 },
    Ori { rs: u8, rt: u8, imm: i16 },
    Xori { rs: u8, rt: u8, imm: i16 },
    Lui { rt: u8, imm: i16 },
    Daddi { rs: u8, rt: u8, imm: i16 },
    Daddiu { rs: u8, rt: u8, imm: i16 },
    // Loads and stores: address = gpr[rs] + imm
    Lb { rs: u8, rt: u8, imm: i16 },
    Lbu { rs: u8, rt: u8, imm: i16 },
    Lh { rs: u8, rt: u8, imm: i16 },
    Lhu { rs: u8, rt: u8, imm: i16 },
    Lw { rs: u8, rt: u8, imm: i16 },
    Lwu { rs: u8, rt: u8, imm: i16 },
    Lwl { rs: u8, rt: u8, imm: i16 },
    Lwr { rs: u8, rt: u8, imm: i16 },
    Ld { rs: u8, rt: u8, imm: i16 },
    Ldl { rs: u8, rt: u8, imm: i16 },
    Ldr { rs: u8, rt: u8, imm: i16 },
    Ll { rs: u8, rt: u8, imm: i16 },
    Lld { rs: u8, rt: u8, imm: i16 },
    Sb { rs: u8, rt: u8, imm: i16 },
    Sh { rs: u8, rt: u8, imm: i16 },
    Sw { rs: u8, rt: u8, imm: i16 },
    Swl { rs: u8, rt: u8, imm: i16 },
    Swr { rs: u8, rt: u8, imm: i16 },
    Sd { rs: u8, rt: u8, imm: i16 },
    Sdl { rs: u8, rt: u8, imm: i16 },
    Sdr { rs: u8, rt: u8, imm: i16 },
    Sc { rs: u8, rt: u8, imm: i16 },
    Scd { rs: u8, rt: u8, imm: i16 },
    Lwc1 { rs: u8, ft: u8, imm: i16 },
    Ldc1 { rs: u8, ft: u8, imm: i16 },
    Swc1 { rs: u8, ft: u8, imm: i16 },
    Sdc1 { rs: u8, ft: u8, imm: i16 },
    Cache { op: u8, rs: u8, imm: i16 },
    // COP0
    Mfc0 { rt: u8, rd: u8 },
    Mtc0 { rt: u8, rd: u8 },
    Dmfc0 { rt: u8, rd: u8 },
    Dmtc0 { rt: u8, rd: u8 },
    Tlbr,
    Tlbwi,
    Tlbwr,
    Tlbp,
    Eret,
    // COP1
    Mfc1 { rt: u8, fs: u8 },
    Dmfc1 { rt: u8, fs: u8 },
    Cfc1 { rt: u8, fs: u8 },
    Mtc1 { rt: u8, fs: u8 },
    Dmtc1 { rt: u8, fs: u8 },
    Ctc1 { rt: u8, fs: u8 },
    /// BC1F / BC1T / BC1FL / BC1TL.
    Bc1 { tf: bool, likely: bool, imm: i16 },
    Fpu { fmt: FpFmt, op: FpOp, ft: u8, fs: u8, fd: u8 },
    Unknown(u32),
}

impl Op {
    /// Instructions with a delay slot.
    pub fn is_branch(&self) -> bool {
        use Op::*;
        matches!(
            self,
            Jr { .. } | Jalr { .. } | J { .. } | Jal { .. } | Beq { .. } | Bne { .. }
                | Blez { .. } | Bgtz { .. } | Beql { .. } | Bnel { .. } | Blezl { .. }
                | Bgtzl { .. } | Bltz { .. } | Bgez { .. } | Bltzl { .. } | Bgezl { .. }
                | Bltzal { .. } | Bgezal { .. } | Bltzall { .. } | Bgezall { .. } | Bc1 { .. }
        )
    }

    /// Branch-likely: the delay slot is skipped when the branch is not taken.
    pub fn is_likely(&self) -> bool {
        use Op::*;
        matches!(
            self,
            Beql { .. } | Bnel { .. } | Blezl { .. } | Bgtzl { .. } | Bltzl { .. }
                | Bgezl { .. } | Bltzall { .. } | Bgezall { .. }
                | Bc1 { likely: true, .. }
        )
    }
}

pub fn decode(w: u32) -> Op {
    let rs = ((w >> 21) & 31) as u8;
    let rt = ((w >> 16) & 31) as u8;
    let rd = ((w >> 11) & 31) as u8;
    let sa = ((w >> 6) & 31) as u8;
    let imm = w as u16 as i16;
    let target = (w & 0x03FF_FFFF) << 2;
    use Op::*;
    match w >> 26 {
        0x00 => match w & 0x3F {
            0x00 => Sll { rt, rd, sa },
            0x02 => Srl { rt, rd, sa },
            0x03 => Sra { rt, rd, sa },
            0x04 => Sllv { rs, rt, rd },
            0x06 => Srlv { rs, rt, rd },
            0x07 => Srav { rs, rt, rd },
            0x08 => Jr { rs },
            0x09 => Jalr { rs, rd },
            0x0C => Syscall,
            0x0D => Break,
            0x0F => Sync,
            0x10 => Mfhi { rd },
            0x11 => Mthi { rs },
            0x12 => Mflo { rd },
            0x13 => Mtlo { rs },
            0x14 => Dsllv { rs, rt, rd },
            0x16 => Dsrlv { rs, rt, rd },
            0x17 => Dsrav { rs, rt, rd },
            0x18 => Mult { rs, rt },
            0x19 => Multu { rs, rt },
            0x1A => Div { rs, rt },
            0x1B => Divu { rs, rt },
            0x1C => Dmult { rs, rt },
            0x1D => Dmultu { rs, rt },
            0x1E => Ddiv { rs, rt },
            0x1F => Ddivu { rs, rt },
            0x20 => Add { rs, rt, rd },
            0x21 => Addu { rs, rt, rd },
            0x22 => Sub { rs, rt, rd },
            0x23 => Subu { rs, rt, rd },
            0x24 => And { rs, rt, rd },
            0x25 => Or { rs, rt, rd },
            0x26 => Xor { rs, rt, rd },
            0x27 => Nor { rs, rt, rd },
            0x2A => Slt { rs, rt, rd },
            0x2B => Sltu { rs, rt, rd },
            0x2C => Dadd { rs, rt, rd },
            0x2D => Daddu { rs, rt, rd },
            0x2E => Dsub { rs, rt, rd },
            0x2F => Dsubu { rs, rt, rd },
            0x30 => Tge { rs, rt },
            0x31 => Tgeu { rs, rt },
            0x32 => Tlt { rs, rt },
            0x33 => Tltu { rs, rt },
            0x34 => Teq { rs, rt },
            0x36 => Tne { rs, rt },
            0x38 => Dsll { rt, rd, sa },
            0x3A => Dsrl { rt, rd, sa },
            0x3B => Dsra { rt, rd, sa },
            0x3C => Dsll32 { rt, rd, sa },
            0x3E => Dsrl32 { rt, rd, sa },
            0x3F => Dsra32 { rt, rd, sa },
            _ => Unknown(w),
        },
        0x01 => match rt {
            0x00 => Bltz { rs, imm },
            0x01 => Bgez { rs, imm },
            0x02 => Bltzl { rs, imm },
            0x03 => Bgezl { rs, imm },
            0x08 => Tgei { rs, imm },
            0x09 => Tgeiu { rs, imm },
            0x0A => Tlti { rs, imm },
            0x0B => Tltiu { rs, imm },
            0x0C => Teqi { rs, imm },
            0x0E => Tnei { rs, imm },
            0x10 => Bltzal { rs, imm },
            0x11 => Bgezal { rs, imm },
            0x12 => Bltzall { rs, imm },
            0x13 => Bgezall { rs, imm },
            _ => Unknown(w),
        },
        0x02 => J { target },
        0x03 => Jal { target },
        0x04 => Beq { rs, rt, imm },
        0x05 => Bne { rs, rt, imm },
        0x06 => Blez { rs, imm },
        0x07 => Bgtz { rs, imm },
        0x08 => Addi { rs, rt, imm },
        0x09 => Addiu { rs, rt, imm },
        0x0A => Slti { rs, rt, imm },
        0x0B => Sltiu { rs, rt, imm },
        0x0C => Andi { rs, rt, imm },
        0x0D => Ori { rs, rt, imm },
        0x0E => Xori { rs, rt, imm },
        0x0F => Lui { rt, imm },
        0x10 => decode_cop0(w, rs, rt, rd),
        0x11 => decode_cop1(w, rs, rt, rd, sa, imm),
        0x14 => Beql { rs, rt, imm },
        0x15 => Bnel { rs, rt, imm },
        0x16 => Blezl { rs, imm },
        0x17 => Bgtzl { rs, imm },
        0x18 => Daddi { rs, rt, imm },
        0x19 => Daddiu { rs, rt, imm },
        0x1A => Ldl { rs, rt, imm },
        0x1B => Ldr { rs, rt, imm },
        0x20 => Lb { rs, rt, imm },
        0x21 => Lh { rs, rt, imm },
        0x22 => Lwl { rs, rt, imm },
        0x23 => Lw { rs, rt, imm },
        0x24 => Lbu { rs, rt, imm },
        0x25 => Lhu { rs, rt, imm },
        0x26 => Lwr { rs, rt, imm },
        0x27 => Lwu { rs, rt, imm },
        0x28 => Sb { rs, rt, imm },
        0x29 => Sh { rs, rt, imm },
        0x2A => Swl { rs, rt, imm },
        0x2B => Sw { rs, rt, imm },
        0x2C => Sdl { rs, rt, imm },
        0x2D => Sdr { rs, rt, imm },
        0x2E => Swr { rs, rt, imm },
        0x2F => Cache { op: rt, rs, imm },
        0x30 => Ll { rs, rt, imm },
        0x31 => Lwc1 { rs, ft: rt, imm },
        0x34 => Lld { rs, rt, imm },
        0x35 => Ldc1 { rs, ft: rt, imm },
        0x37 => Ld { rs, rt, imm },
        0x38 => Sc { rs, rt, imm },
        0x39 => Swc1 { rs, ft: rt, imm },
        0x3C => Scd { rs, rt, imm },
        0x3D => Sdc1 { rs, ft: rt, imm },
        0x3F => Sd { rs, rt, imm },
        _ => Unknown(w),
    }
}

fn decode_cop0(w: u32, rs: u8, rt: u8, rd: u8) -> Op {
    use Op::*;
    match rs {
        0x00 => Mfc0 { rt, rd },
        0x01 => Dmfc0 { rt, rd },
        0x04 => Mtc0 { rt, rd },
        0x05 => Dmtc0 { rt, rd },
        0x10..=0x1F => match w & 0x3F {
            0x01 => Tlbr,
            0x02 => Tlbwi,
            0x06 => Tlbwr,
            0x08 => Tlbp,
            0x18 => Eret,
            _ => Unknown(w),
        },
        _ => Unknown(w),
    }
}

fn decode_cop1(w: u32, rs: u8, rt: u8, rd: u8, sa: u8, imm: i16) -> Op {
    use Op::*;
    let fs = rd;
    match rs {
        0x00 => Mfc1 { rt, fs },
        0x01 => Dmfc1 { rt, fs },
        0x02 => Cfc1 { rt, fs },
        0x04 => Mtc1 { rt, fs },
        0x05 => Dmtc1 { rt, fs },
        0x06 => Ctc1 { rt, fs },
        0x08 => match rt & 3 {
            0 => Bc1 { tf: false, likely: false, imm },
            1 => Bc1 { tf: true, likely: false, imm },
            2 => Bc1 { tf: false, likely: true, imm },
            _ => Bc1 { tf: true, likely: true, imm },
        },
        0x10 | 0x11 | 0x14 | 0x15 => {
            let fmt = match rs {
                0x10 => FpFmt::S,
                0x11 => FpFmt::D,
                0x14 => FpFmt::W,
                _ => FpFmt::L,
            };
            let op = match w & 0x3F {
                0x00 => FpOp::Add,
                0x01 => FpOp::Sub,
                0x02 => FpOp::Mul,
                0x03 => FpOp::Div,
                0x04 => FpOp::Sqrt,
                0x05 => FpOp::Abs,
                0x06 => FpOp::Mov,
                0x07 => FpOp::Neg,
                0x08 => FpOp::RoundL,
                0x09 => FpOp::TruncL,
                0x0A => FpOp::CeilL,
                0x0B => FpOp::FloorL,
                0x0C => FpOp::RoundW,
                0x0D => FpOp::TruncW,
                0x0E => FpOp::CeilW,
                0x0F => FpOp::FloorW,
                0x20 => FpOp::CvtS,
                0x21 => FpOp::CvtD,
                0x24 => FpOp::CvtW,
                0x25 => FpOp::CvtL,
                f @ 0x30..=0x3F => FpOp::C((f & 0xF) as u8),
                _ => return Unknown(w),
            };
            Fpu { fmt, op, ft: rt, fs, fd: sa }
        }
        _ => Unknown(w),
    }
}
