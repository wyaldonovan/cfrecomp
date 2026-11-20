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
    // Mostly the fast path (FR=1, no enables); sometimes the slow one.
    let fcr = (r.next() & 3) as u32 | if r.next() % 8 == 0 { 1 << 10 } else { 0 } | ((r.next() as u32 & 0x1F) << 2);
    ci.fpu.fcr31 = fcr;
    cj.fpu.fcr31 = fcr;
    if r.next() % 8 == 0 {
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
    // add sub mul div sqrt? (sqrt stays a helper) abs mov neg, and compares.
    let functs = [0x00u32, 0x01, 0x02, 0x03, 0x05, 0x06, 0x07, 0x30, 0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38, 0x3A, 0x3C, 0x3E];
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
