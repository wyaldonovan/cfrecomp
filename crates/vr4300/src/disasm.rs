//! Human-readable disassembly, for logs.

use crate::op::{decode, FpFmt, FpOp, Op};

const REG: [&str; 32] = [
    "zero", "at", "v0", "v1", "a0", "a1", "a2", "a3", "t0", "t1", "t2", "t3", "t4", "t5", "t6", "t7",
    "s0", "s1", "s2", "s3", "s4", "s5", "s6", "s7", "t8", "t9", "k0", "k1", "gp", "sp", "fp", "ra",
];

fn r(n: u8) -> String {
    format!("${}", REG[n as usize])
}

fn branch_target(pc: u32, imm: i16) -> u32 {
    pc.wrapping_add(4).wrapping_add((imm as i32 as u32) << 2)
}

/// `pc` is the instruction's own address (for branch and jump targets).
pub fn disasm(pc: u32, word: u32) -> String {
    use Op::*;
    let op = decode(word);
    let name = format!("{op:?}");
    let mnem = name
        .split(|c: char| c == ' ' || c == '{' || c == '(')
        .next()
        .unwrap_or("")
        .to_lowercase();
    match op {
        Addi { rs, rt, imm } | Addiu { rs, rt, imm } | Slti { rs, rt, imm } | Sltiu { rs, rt, imm }
        | Daddi { rs, rt, imm } | Daddiu { rs, rt, imm } => {
            format!("{mnem} {}, {}, {imm}", r(rt), r(rs))
        }
        Andi { rs, rt, imm } | Ori { rs, rt, imm } | Xori { rs, rt, imm } => {
            format!("{mnem} {}, {}, 0x{:x}", r(rt), r(rs), imm as u16)
        }
        Lui { rt, imm } => format!("lui {}, 0x{:x}", r(rt), imm as u16),
        Lb { rs, rt, imm } | Lbu { rs, rt, imm } | Lh { rs, rt, imm } | Lhu { rs, rt, imm }
        | Lw { rs, rt, imm } | Lwu { rs, rt, imm } | Lwl { rs, rt, imm } | Lwr { rs, rt, imm }
        | Ld { rs, rt, imm } | Ldl { rs, rt, imm } | Ldr { rs, rt, imm } | Ll { rs, rt, imm }
        | Lld { rs, rt, imm } | Sb { rs, rt, imm } | Sh { rs, rt, imm } | Sw { rs, rt, imm }
        | Swl { rs, rt, imm } | Swr { rs, rt, imm } | Sd { rs, rt, imm } | Sdl { rs, rt, imm }
        | Sdr { rs, rt, imm } | Sc { rs, rt, imm } | Scd { rs, rt, imm } => {
            format!("{mnem} {}, {imm}({})", r(rt), r(rs))
        }
        Lwc1 { rs, ft, imm } | Ldc1 { rs, ft, imm } | Swc1 { rs, ft, imm } | Sdc1 { rs, ft, imm } => {
            format!("{mnem} $f{ft}, {imm}({})", r(rs))
        }
        J { target } | Jal { target } => {
            format!("{mnem} 0x{:08x}", (pc.wrapping_add(4) & 0xF000_0000) | target)
        }
        Jr { rs } => format!("jr {}", r(rs)),
        Jalr { rs, rd } => format!("jalr {}, {}", r(rd), r(rs)),
        Beq { rs, rt, imm } | Bne { rs, rt, imm } | Beql { rs, rt, imm } | Bnel { rs, rt, imm } => {
            format!("{mnem} {}, {}, 0x{:08x}", r(rs), r(rt), branch_target(pc, imm))
        }
        Blez { rs, imm } | Bgtz { rs, imm } | Blezl { rs, imm } | Bgtzl { rs, imm } | Bltz { rs, imm }
        | Bgez { rs, imm } | Bltzl { rs, imm } | Bgezl { rs, imm } | Bltzal { rs, imm }
        | Bgezal { rs, imm } | Bltzall { rs, imm } | Bgezall { rs, imm } => {
            format!("{mnem} {}, 0x{:08x}", r(rs), branch_target(pc, imm))
        }
        Bc1 { tf, likely, imm } => format!(
            "bc1{}{} 0x{:08x}",
            if tf { "t" } else { "f" },
            if likely { "l" } else { "" },
            branch_target(pc, imm)
        ),
        Sll { rt, rd, sa } | Srl { rt, rd, sa } | Sra { rt, rd, sa } | Dsll { rt, rd, sa }
        | Dsrl { rt, rd, sa } | Dsra { rt, rd, sa } | Dsll32 { rt, rd, sa } | Dsrl32 { rt, rd, sa }
        | Dsra32 { rt, rd, sa } => {
            if word == 0 {
                "nop".into()
            } else {
                format!("{mnem} {}, {}, {sa}", r(rd), r(rt))
            }
        }
        Sllv { rs, rt, rd } | Srlv { rs, rt, rd } | Srav { rs, rt, rd } | Dsllv { rs, rt, rd }
        | Dsrlv { rs, rt, rd } | Dsrav { rs, rt, rd } => format!("{mnem} {}, {}, {}", r(rd), r(rt), r(rs)),
        Add { rs, rt, rd } | Addu { rs, rt, rd } | Sub { rs, rt, rd } | Subu { rs, rt, rd }
        | And { rs, rt, rd } | Or { rs, rt, rd } | Xor { rs, rt, rd } | Nor { rs, rt, rd }
        | Slt { rs, rt, rd } | Sltu { rs, rt, rd } | Dadd { rs, rt, rd } | Daddu { rs, rt, rd }
        | Dsub { rs, rt, rd } | Dsubu { rs, rt, rd } => format!("{mnem} {}, {}, {}", r(rd), r(rs), r(rt)),
        Mult { rs, rt } | Multu { rs, rt } | Div { rs, rt } | Divu { rs, rt } | Dmult { rs, rt }
        | Dmultu { rs, rt } | Ddiv { rs, rt } | Ddivu { rs, rt } | Tge { rs, rt } | Tgeu { rs, rt }
        | Tlt { rs, rt } | Tltu { rs, rt } | Teq { rs, rt } | Tne { rs, rt } => {
            format!("{mnem} {}, {}", r(rs), r(rt))
        }
        Mfhi { rd } | Mflo { rd } => format!("{mnem} {}", r(rd)),
        Mthi { rs } | Mtlo { rs } => format!("{mnem} {}", r(rs)),
        Mfc0 { rt, rd } | Mtc0 { rt, rd } | Dmfc0 { rt, rd } | Dmtc0 { rt, rd } => {
            format!("{mnem} {}, ${rd}", r(rt))
        }
        Mfc1 { rt, fs } | Dmfc1 { rt, fs } | Mtc1 { rt, fs } | Dmtc1 { rt, fs } => {
            format!("{mnem} {}, $f{fs}", r(rt))
        }
        Cfc1 { rt, fs } | Ctc1 { rt, fs } => format!("{mnem} {}, $fcr{fs}", r(rt)),
        Fpu { fmt, op, ft, fs, fd } => {
            let f = match fmt {
                FpFmt::S => "s",
                FpFmt::D => "d",
                FpFmt::W => "w",
                FpFmt::L => "l",
            };
            match op {
                FpOp::C(c) => format!("c.{c}.{f} $f{fs}, $f{ft}"),
                _ => format!("{}.{f} $f{fd}, $f{fs}, $f{ft}", format!("{op:?}").to_lowercase()),
            }
        }
        Cache { op, rs, imm } => format!("cache 0x{op:x}, {imm}({})", r(rs)),
        Unknown(w) => format!(".word 0x{w:08x}"),
        _ => mnem,
    }
}
