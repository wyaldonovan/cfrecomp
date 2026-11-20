mod common;
use cfinterp::Cpu;
use common::*;

const FMT_S: u32 = 0x4600_0000;
const FMT_D: u32 = 0x4620_0000;
fn fop(fmt: u32, ft: u32, fs: u32, fd: u32, funct: u32) -> u32 {
    fmt | (ft << 16) | (fs << 11) | (fd << 6) | funct
}
fn mfc1(rt: u32, fs: u32) -> u32 {
    0x4400_0000 | (rt << 16) | (fs << 11)
}

/// Runs `words` with FR=1 and the given setup.
fn run_with(words: &[u32], steps: usize, setup: impl FnOnce(&mut Cpu)) -> (Cpu, TestBus) {
    let mut bus = TestBus::new();
    bus.put(0, words);
    let mut cpu = cpu_at_reset();
    setup(&mut cpu);
    for _ in 0..steps {
        cpu.step(&mut bus);
    }
    (cpu, bus)
}

fn s(v: f32) -> u64 {
    v.to_bits() as u64
}

#[test]
fn add_s() {
    let (c, _) = run_with(&[fop(FMT_S, 2, 0, 4, 0x00), mfc1(T2, 4)], 2, |c| {
        c.fpu.fgr[0] = s(1.5);
        c.fpu.fgr[2] = s(2.25);
    });
    assert_eq!(c.gpr[10] as u32, 0x4070_0000);
}

#[test]
fn mul_d() {
    let (c, _) = run_with(&[fop(FMT_D, 2, 0, 4, 0x02)], 1, |c| {
        c.fpu.fgr[0] = 2.0f64.to_bits();
        c.fpu.fgr[2] = 3.0f64.to_bits();
    });
    assert_eq!(f64::from_bits(c.fpu.fgr[4]), 6.0);
}

#[test]
fn div_by_zero_sets_cause_and_flag() {
    let (c, _) = run_with(&[fop(FMT_S, 2, 0, 4, 0x03)], 1, |c| {
        c.fpu.fgr[0] = s(1.0);
        c.fpu.fgr[2] = s(0.0);
    });
    assert!(c.fpu.fcr31 & (1 << 15) != 0, "cause Z");
    assert!(c.fpu.fcr31 & (1 << 5) != 0, "flag Z");
    assert_eq!(f32::from_bits(c.fpu.fgr[4] as u32), f32::INFINITY);
    assert_eq!(c.pc(), 0xFFFF_FFFF_8000_0004, "no exception");
}

#[test]
fn div_by_zero_enabled_raises_fpe() {
    let (c, _) = run_with(&[fop(FMT_S, 2, 0, 4, 0x03)], 1, |c| {
        c.fpu.fgr[0] = s(1.0);
        c.fpu.fgr[2] = s(0.0);
        c.fpu.fcr31 = 1 << 10;
    });
    assert_eq!(c.cop0.exc_code(), 15);
}

#[test]
fn nan_is_canonical() {
    let (c, _) = run_with(&[fop(FMT_S, 2, 0, 4, 0x03), fop(FMT_D, 2, 0, 6, 0x03)], 2, |c| {
        c.fpu.fgr[0] = 0x7FC0_1234; // a quiet NaN with a payload
        c.fpu.fgr[2] = s(1.0);
        c.fpu.fcr31 = 0;
    });
    assert_eq!(c.fpu.fgr[4] as u32, 0x7FBF_FFFF);
    let (c, _) = run_with(&[fop(FMT_D, 2, 0, 6, 0x03)], 1, |c| {
        c.fpu.fgr[0] = 0.0f64.to_bits();
        c.fpu.fgr[2] = 0.0f64.to_bits();
    });
    assert_eq!(c.fpu.fgr[6], 0x7FF7_FFFF_FFFF_FFFF);
    assert!(c.fpu.fcr31 & (1 << 16) != 0, "cause V");
}

#[test]
fn cvt_w_s_follows_rounding() {
    for (rm, want) in [(0u32, 2i32), (1, 2), (2, 3), (3, 2)] {
        let (c, _) = run_with(&[fop(FMT_S, 0, 0, 2, 0x24)], 1, |c| {
            c.fpu.fgr[0] = s(2.5);
            c.fpu.fcr31 = rm;
        });
        assert_eq!(c.fpu.fgr[2] as u32 as i32, want, "rm {rm}");
    }
    // -2.5 rounding down is -3
    let (c, _) = run_with(&[fop(FMT_S, 0, 0, 2, 0x24)], 1, |c| {
        c.fpu.fgr[0] = s(-2.5);
        c.fpu.fcr31 = 3;
    });
    assert_eq!(c.fpu.fgr[2] as u32 as i32, -3);
}

#[test]
fn trunc_w_ignores_rounding_mode() {
    let (c, _) = run_with(&[fop(FMT_S, 0, 0, 2, 0x0D)], 1, |c| {
        c.fpu.fgr[0] = s(-2.7);
        c.fpu.fcr31 = 2;
    });
    assert_eq!(c.fpu.fgr[2] as u32 as i32, -2);
}

#[test]
fn cvt_w_out_of_range_is_unimplemented_operation() {
    let (c, _) = run_with(&[fop(FMT_S, 0, 0, 2, 0x24)], 1, |c| {
        c.fpu.fgr[0] = s(3.0e9);
    });
    assert_eq!(c.cop0.exc_code(), 15);
    assert!(c.fpu.fcr31 & (1 << 17) != 0, "cause E");
}

#[test]
fn cvt_d_w_and_cvt_s_d() {
    let (c, _) = run_with(&[0x4680_0021 | (2 << 6), fop(FMT_D, 0, 2, 4, 0x20)], 2, |c| {
        c.fpu.fgr[0] = (-7i32) as u32 as u64;
    });
    assert_eq!(f64::from_bits(c.fpu.fgr[2]), -7.0);
    assert_eq!(f32::from_bits(c.fpu.fgr[4] as u32), -7.0);
}

#[test]
fn fr0_pairs() {
    let mut words = vec![lui(T1, 0x8000), 0xD520_0100, mfc1(T0, 1), mfc1(T2, 0)];
    words.resize(0x40, 0);
    words.push(0x1111_1111);
    words.push(0x2222_2222);
    let (c, _) = run_with(&words, 4, |c| c.cop0.status &= !(1 << 26));
    assert_eq!(c.gpr[8] as u32, 0x1111_1111);
    assert_eq!(c.gpr[10] as u32, 0x2222_2222);
}

#[test]
fn fr0_single_writes_keep_the_other_half() {
    // mtc1 t0,$f1 writes the high half of fgr[0] only
    let (c, _) = run_with(&[0x4488_0800], 1, |c| {
        c.cop0.status &= !(1 << 26);
        c.gpr[8] = 0xAAAA_AAAA;
        c.fpu.fgr[0] = 0x1111_1111_2222_2222;
    });
    assert_eq!(c.fpu.fgr[0], 0xAAAA_AAAA_2222_2222);
}

#[test]
fn c_lt_s_and_bc1t() {
    // c.lt.s f0,f2 ; bc1t +2 ; nop ; addiu t1,1 (skipped) ; addiu t2,2
    let words = [fop(FMT_S, 2, 0, 0, 0x3C), 0x4501_0002, NOP, addiu(T1, 0, 1), addiu(T2, 0, 2)];
    let (c, _) = run_with(&words, 4, |c| {
        c.fpu.fgr[0] = s(1.0);
        c.fpu.fgr[2] = s(2.0);
    });
    assert!(c.fpu.fcr31 & (1 << 23) != 0);
    assert_eq!((c.gpr[9], c.gpr[10]), (0, 2));
}

#[test]
fn c_eq_d_false_clears_condition() {
    let (c, _) = run_with(&[fop(FMT_D, 2, 0, 0, 0x32)], 1, |c| {
        c.fpu.fgr[0] = 1.0f64.to_bits();
        c.fpu.fgr[2] = 2.0f64.to_bits();
        c.fpu.fcr31 = 1 << 23;
    });
    assert!(c.fpu.fcr31 & (1 << 23) == 0);
}

#[test]
fn cfc1_and_ctc1() {
    // ctc1 t0,$31 ; cfc1 t1,$31 ; cfc1 t2,$0
    let (c, _) = run_with(&[0x44C8_F800, 0x4449_F800, 0x444A_0000], 3, |c| c.gpr[8] = 0x0000_0003);
    assert_eq!(c.gpr[9] as u32, 3);
    assert_eq!(c.gpr[10] as u32, 0x0A00);
}

#[test]
fn cu1_disabled_raises_exception() {
    let (c, _) = run_with(&[fop(FMT_S, 2, 0, 4, 0x00)], 1, |c| c.cop0.status &= !(1 << 29));
    assert_eq!(c.cop0.exc_code(), 11);
    assert_eq!((c.cop0.cause >> 28) & 3, 1);
}
