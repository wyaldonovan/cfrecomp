use vr4300::{decode, disasm, FpFmt, FpOp, Op};

#[test]
fn decodes_known_words() {
    let cases: &[(u32, Op)] = &[
        (0x27BD_FFE8, Op::Addiu { rs: 29, rt: 29, imm: -24 }),
        (0x03E0_0008, Op::Jr { rs: 31 }),
        (0x0C00_0100, Op::Jal { target: 0x400 }),
        (0x5040_FFFF, Op::Beql { rs: 2, rt: 0, imm: -1 }),
        (0x0004_203C, Op::Dsll32 { rt: 4, rd: 4, sa: 0 }),
        (0x4620_0005, Op::Fpu { fmt: FpFmt::D, op: FpOp::Abs, ft: 0, fs: 0, fd: 0 }),
        (0x4200_0018, Op::Eret),
        (0xFC00_0000, Op::Sd { rs: 0, rt: 0, imm: 0 }),
        (0x7C00_0000, Op::Unknown(0x7C00_0000)),
        (0x0000_0000, Op::Sll { rt: 0, rd: 0, sa: 0 }),
        (0x4080_6000, Op::Mtc0 { rt: 0, rd: 12 }),
        (0x4502_0003, Op::Bc1 { tf: false, likely: true, imm: 3 }),
        (0x4600_1083, Op::Fpu { fmt: FpFmt::S, op: FpOp::Div, ft: 0, fs: 2, fd: 2 }),
        (0x4600_103C, Op::Fpu { fmt: FpFmt::S, op: FpOp::C(0xC), ft: 0, fs: 2, fd: 0 }),
        (0x4680_1020, Op::Fpu { fmt: FpFmt::W, op: FpOp::CvtS, ft: 0, fs: 2, fd: 0 }),
        (0x0411_0002, Op::Bgezal { rs: 0, imm: 2 }),
        (0x0085_001A, Op::Div { rs: 4, rt: 5 }),
        (0xBC00_0000, Op::Cache { op: 0, rs: 0, imm: 0 }),
    ];
    for (w, op) in cases {
        assert_eq!(decode(*w), *op, "word {w:08X}");
    }
}

#[test]
fn branch_classification() {
    assert!(decode(0x5040_FFFF).is_branch());
    assert!(decode(0x5040_FFFF).is_likely());
    assert!(decode(0x03E0_0008).is_branch());
    assert!(!decode(0x03E0_0008).is_likely());
    assert!(!decode(0x27BD_FFE8).is_branch());
}

#[test]
fn disassembles() {
    assert_eq!(disasm(0x8000_0400, 0x27BD_FFE8), "addiu $sp, $sp, -24");
    assert_eq!(disasm(0x8000_0400, 0x03E0_0008), "jr $ra");
    assert_eq!(disasm(0x8000_0400, 0x0C00_0100), "jal 0x80000400");
    assert_eq!(disasm(0x8000_0400, 0x5040_FFFF), "beql $v0, $zero, 0x80000400");
}
