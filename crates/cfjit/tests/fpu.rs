mod common;
use common::*;
use n64rt::Executor;

/// Interesting float bit patterns: zeros, ones, NaNs, infinities, denormals,
/// big and small values.
fn fval(r: &mut Rng, double: bool) -> u64 {
    if double {
        let picks = [0u64, 0x8000_0000_0000_0000, 0x3FF0_0000_0000_0000, 0xBFF8_0000_0000_0000, 0x7FF0_0000_0000_0000, 0xFFF0_0000_0000_0000, 0x7FF8_0000_0000_0001, 0x0000_0000_0000_0001, 0x7FEF_FFFF_FFFF_FFFF];
        if r.next() % 3 == 0 {
            picks[(r.next() % picks.len() as u64) as usize]
        } else {
            f64::from_bits(r.next()).clamp(-1e300, 1e300).to_bits() ^ (r.next() & 0x8000_0000_0000_0000)
        }
    } else {
        let picks = [0u32, 0x8000_0000, 0x3F80_0000, 0xBFC0_0000, 0x7F80_0000, 0xFF80_0000, 0x7FC0_1234, 0x0000_0001, 0x7F7F_FFFF];
        let v = if r.next() % 3 == 0 { picks[(r.next() % picks.len() as u64) as usize] } else { r.next() as u32 };
        (r.next() & 0xFFFF_FFFF_0000_0000) | v as u64
    }
}

fn fpu_case(jit: &mut cfjit::Jit, word: u32, r: &mut Rng, what: &str) {
    let mut prog = vec![word, 0x2508_0001];
    prog.extend(std::iter::repeat_n(0, 70));
    let regs = r.regs();
    let (mut ci, mut bi) = machine(&prog, &regs);
    let mut cj = ci.clone();
    let (_, mut bj) = machine(&prog, &regs);
    let double = (word >> 21) & 0x1F == 0x11;
    for k in 0..32 {
        let v = fval(r, double);
        ci.fpu.fgr[k] = v;
        cj.fpu.fgr[k] = v;
    }
    // Both register modes; exceptions sometimes enabled (the game enables
    // invalid-operation), so some operations trap to the interpreter.
    let enables = match r.next() % 4 {
        0 => 1 << 11,
        1 => (r.next() as u32 & 0x1F) << 7,
        _ => 0,
    };
    let fcr = (r.next() & 3) as u32 | enables | ((r.next() as u32 & 0x1F) << 2) | if r.next() % 2 == 0 { 1 << 24 } else { 0 };
    ci.fpu.fcr31 = fcr;
    cj.fpu.fcr31 = fcr;
    if r.next() % 2 == 0 {
        ci.cop0.status &= !(1 << 26);
        cj.cop0.status &= !(1 << 26);
    }
    jit.forget_blocks();
    for b in 0..2 {
        run_interp(&mut ci, &mut bi);
        jit.run_block(&mut cj, &mut bj, u64::MAX);
        assert_eq!(ci.state_bytes(), cj.state_bytes(), "{what} block {b}: word {word:08X} ({})", vr4300::disasm(PROG, word));
        assert!(bi.rdram == bj.rdram, "{what} block {b}: RAM");
    }
}

#[test]
fn fpu_arithmetic_matches_the_interpreter() {
    let mut r = Rng(0xF10A_7000_0000_0001);
    let mut jit = cfjit::Jit::new();
    // add sub mul div sqrt abs mov neg, conversions to integer (round, trunc,
    // ceil, floor, cvt; W and L), cvt.s / cvt.d, and compares.
    let functs = [
        0x00u32, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F, 0x20, 0x21, 0x24, 0x25,
        0x30, 0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38, 0x3A, 0x3C, 0x3E,
    ];
    for fmt in [0x10u32, 0x11] {
        for &f in &functs {
            for case in 0..150 {
                let (ft, fs, fd) = (r.next() % 32, r.next() % 32, r.next() % 32);
                let word = 0x4400_0000 | (fmt << 21) | ((ft as u32) << 16) | ((fs as u32) << 11) | ((fd as u32) << 6) | f;
                assert!(cfjit::emits_natively(word), "{word:08X} ({}) is not native", vr4300::disasm(PROG, word));
                fpu_case(&mut jit, word, &mut r, &format!("fmt {fmt:X} funct {f:X} case {case}"));
            }
        }
    }
}

#[test]
fn fpu_moves_loads_and_stores_match_the_interpreter() {
    let mut r = Rng(0xF10A_7000_0000_0002);
    let mut jit = cfjit::Jit::new();
    for case in 0..1500 {
        let (rt, fs) = (1 + (r.next() % 31) as u32, (r.next() % 32) as u32);
        let rt = if rt == 16 { 17 } else { rt };
        let off = (r.next() % 16) as u32 * 4;
        let word = match case % 6 {
            0 => 0x4400_0000 | (rt << 16) | (fs << 11),           // mfc1
            1 => 0x4480_0000 | (rt << 16) | (fs << 11),           // mtc1
            2 => 0xC400_0000 | (16 << 21) | (fs << 16) | off,     // lwc1 fs, off(s0)
            3 => 0xE400_0000 | (16 << 21) | (fs << 16) | off,     // swc1
            4 => 0xD400_0000 | (16 << 21) | (fs << 16) | off * 2, // ldc1
            _ => 0xF400_0000 | (16 << 21) | (fs << 16) | off * 2, // sdc1
        };
        assert!(cfjit::emits_natively(word), "{word:08X} is not native");
        fpu_case(&mut jit, word, &mut r, &format!("move case {case}"));
    }
}

/// The game runs its FPU in 32-bit mode (FR=0) with the invalid-operation
/// exception enabled: its usual work (arithmetic, square roots, conversions
/// between single, double and integer, compares) runs natively there, not
/// one instruction at a time through the interpreter (which made its
/// float-heavy code run at interpreter speed: the stalls under the sound).
#[test]
fn the_games_fpu_work_runs_natively_in_32_bit_mode() {
    let s = |fmt: u32, ft: u32, fs: u32, fd: u32, f: u32| 0x4400_0000 | (fmt << 21) | (ft << 16) | (fs << 11) | (fd << 6) | f;
    let prog = vec![
        s(0x10, 2, 4, 6, 0x00),  // add.s f6, f4, f2
        s(0x10, 2, 4, 7, 0x02),  // mul.s f7 (odd single), f4, f2
        s(0x10, 0, 4, 8, 0x21),  // cvt.d.s f8, f4
        s(0x11, 10, 8, 12, 0x03), // div.d f12, f8, f10
        s(0x11, 0, 12, 14, 0x04), // sqrt.d f14, f12
        s(0x11, 0, 14, 5, 0x20),  // cvt.s.d f5, f14
        s(0x11, 0, 12, 16, 0x0D), // trunc.w.d f16, f12
        s(0x14, 0, 16, 18, 0x20), // cvt.s.w f18, f16
        s(0x10, 2, 7, 0, 0x3C),   // c.lt.s f7, f2
        s(0x10, 0, 7, 9, 0x06),   // mov.s f9, f7
        0x2508_0001,
    ];
    let mut all = prog.clone();
    all.extend(std::iter::repeat_n(0, 64));
    let (mut ci, mut bi) = machine(&all, &[0; 32]);
    let mut cj = ci.clone();
    let (_, mut bj) = machine(&all, &[0; 32]);
    for c in [&mut ci, &mut cj] {
        c.cop0.status &= !(1 << 26); // FR=0
        c.cop0.status |= 1 << 29; // COP1 usable
        c.fpu.fcr31 = 0x0100_0800; // FS, invalid-operation exception enabled
        c.fpu.fgr[2] = 1.5f32.to_bits() as u64;
        c.fpu.fgr[4] = 2.25f32.to_bits() as u64;
        c.fpu.fgr[10] = 0.75f64.to_bits();
    }
    for w in &prog {
        assert!(cfjit::emits_natively(*w), "{w:08X} ({}) is not native", vr4300::disasm(PROG, *w));
    }
    let mut jit = cfjit::Jit::new();
    run_interp(&mut ci, &mut bi);
    jit.run_block(&mut cj, &mut bj, u64::MAX);
    assert_eq!(ci.state_bytes(), cj.state_bytes(), "the same results as the interpreter");
    assert_eq!(jit.helper_insns, 0, "instructions handed to the interpreter");
}

#[test]
fn integer_to_float_conversions_match_the_interpreter() {
    let mut r = Rng(0xF10A_7000_0000_0003);
    let mut jit = cfjit::Jit::new();
    for fmt in [0x14u32, 0x15] {
        for f in [0x20u32, 0x21] {
            for case in 0..300 {
                let (fs, fd) = (r.next() % 32, r.next() % 32);
                let word = 0x4400_0000 | (fmt << 21) | ((fs as u32) << 11) | ((fd as u32) << 6) | f;
                assert!(cfjit::emits_natively(word), "{word:08X} ({}) is not native", vr4300::disasm(PROG, word));
                fpu_case(&mut jit, word, &mut r, &format!("fmt {fmt:X} funct {f:X} case {case}"));
            }
        }
    }
}
