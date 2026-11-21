//! Code that keeps changing does not make the recompiler's memory grow.
//! Alone in its file: it measures this process's committed memory.

mod common;
use cfinterp::Bus;
use common::*;
use n64rt::{Executor, Interp};

#[cfg(windows)]
fn committed_bytes() -> usize {
    #[repr(C)]
    struct Counters {
        cb: u32,
        page_faults: u32,
        peak_working_set: usize,
        working_set: usize,
        quota_peak_paged: usize,
        quota_paged: usize,
        quota_peak_nonpaged: usize,
        quota_nonpaged: usize,
        pagefile: usize,
        peak_pagefile: usize,
    }
    extern "system" {
        fn GetCurrentProcess() -> isize;
        fn K32GetProcessMemoryInfo(process: isize, counters: *mut Counters, cb: u32) -> i32;
    }
    let mut c: Counters = unsafe { std::mem::zeroed() };
    c.cb = std::mem::size_of::<Counters>() as u32;
    assert!(unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) } != 0);
    c.pagefile
}

#[cfg(windows)]
#[test]
fn rewriting_a_block_again_and_again_stays_bounded() {
    // addiu t0,t0,imm ; j PROG ; nop, with imm changed before every run.
    let jump = 0x0800_0000 | (PROG & 0x0FFF_FFFF) >> 2;
    let prog = [0x2508_0000, jump, 0, 0, 0];
    let (mut ci, mut bi) = machine(&prog, &[0; 32]);
    let (mut cj, mut bj) = machine(&prog, &[0; 32]);
    let mut jit = cfjit::Jit::new();
    let mut base = 0;
    for k in 0..40_000u32 {
        if k == 4_000 {
            base = committed_bytes();
        }
        let w = 0x2508_0000 | (k & 0x7FFF);
        bi.write32(PROG & 0x1FFF_FFFF, w);
        bj.write32(PROG & 0x1FFF_FFFF, w);
        Interp.run_block(&mut ci, &mut bi, u64::MAX);
        jit.run_block(&mut cj, &mut bj, u64::MAX);
        if k % 997 == 0 {
            assert_eq!(ci.state_bytes(), cj.state_bytes(), "run {k}");
        }
    }
    assert_eq!(ci.state_bytes(), cj.state_bytes());
    let grew = committed_bytes().saturating_sub(base);
    println!("committed growth over 36000 recompiles: {} KB", grew / 1024);
    assert!(grew < 24 << 20, "committed memory grew {} MB", grew >> 20);
    assert!(jit.tracked_block_keys() < 16, "line lists hold {} keys", jit.tracked_block_keys());
}
