//! Scripted sessions through every part of the game, checked at their
//! checkpoints. Run with
//! `CF_ROM=<path> cargo test --release -p cfgame --test sessions -- --ignored --test-threads 1`.
//! Fails, not skips, without CF_ROM.

mod common;
use common::*;

#[test]
#[ignore]
fn every_session_plays_clean() {
    let fails: Vec<String> = play_all(None).into_iter().flat_map(|(_, s)| s.fails).collect();
    assert!(fails.is_empty(), "{} failed checks:\n{}", fails.len(), fails.join("\n"));
}

#[test]
#[ignore]
fn game_text_is_replaced() {
    let all = play_all(Some(1));
    for (name, s) in &all {
        println!("{name}: {} letters redrawn", s.text.replaced);
    }
    let fails = text_fails(&all);
    assert!(fails.is_empty(), "{}", fails.join("\n"));
}

#[cfg(windows)]
fn resident_bytes() -> usize {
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
    c.working_set
}

#[cfg(windows)]
#[test]
#[ignore]
fn long_attract_stays_flat() {
    let s = script("attract");
    let mut m = machine();
    let mut jit = cfjit::Jit::chained();
    jit.precompile(&mut m.bus, m.entry);
    const FRAMES: u64 = 20_000;
    let mut base = 0;
    let mut first = 0.0f64;
    let mut t = std::time::Instant::now();
    for f in 0..FRAMES {
        if f == 1000 {
            first = t.elapsed().as_secs_f64();
            base = resident_bytes();
        }
        if f == FRAMES - 1000 {
            t = std::time::Instant::now();
        }
        m.run_frame_with(s.pads(f), &mut jit);
    }
    let last = t.elapsed().as_secs_f64();
    let grew = resident_bytes().saturating_sub(base);
    println!("first 1000 frames {first:.2} s, last 1000 {last:.2} s; resident grew {} MB", grew >> 20);
    assert_eq!(m.cpu.unimplemented, 0);
    assert!(grew < 32 << 20, "resident memory grew {} MB", grew >> 20);
    assert!(last <= first * 1.10, "slower at the end: {last:.2} s against {first:.2} s");
}
