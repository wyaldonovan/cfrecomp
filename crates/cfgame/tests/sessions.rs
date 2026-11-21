//! Scripted sessions through every part of the game, checked at their
//! checkpoints. Run with
//! `CF_ROM=<path> cargo test --release -p cfgame --test sessions -- --ignored --test-threads 1`.
//! Fails, not skips, without CF_ROM.

use cfgame::script::Script;
use n64rom::Rom;
use n64rt::{Interp, Machine};
use std::collections::VecDeque;

const SCRIPTS: [&str; 4] = ["attract", "vs_match", "arcade", "options"];

fn machine() -> Machine {
    let path = std::env::var("CF_ROM").expect("set CF_ROM to your Clay Fighter ROM");
    Machine::boot(Rom::open(path.as_ref()).unwrap()).unwrap()
}

fn script(name: &str) -> Script {
    let path = format!("{}/tests/scripts/{name}.txt", env!("CARGO_MANIFEST_DIR"));
    Script::parse(&std::fs::read_to_string(&path).unwrap()).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// Plays one script recompiled; returns every failed check.
fn play(name: &str) -> Vec<String> {
    let s = script(name);
    let mut m = machine();
    m.bus.pif.present = s.ports();
    let mut jit = cfjit::Jit::chained();
    jit.precompile(&mut m.bus, m.entry);
    // The interpreter plays alongside up to the second checkpoint.
    let compare_until = s.checkpoints().get(1).map_or(0, |c| c.0);
    let mut reference = machine();
    reference.bus.pif.present = s.ports();
    let mut fails = Vec::new();
    let mut last_origin = 0u32;
    let mut origin_changed_at = 0u64;
    let mut recent: VecDeque<Vec<i16>> = VecDeque::new();
    for f in 0..s.length() {
        let pads = s.pads(f);
        let out = m.run_frame_with(pads, &mut jit);
        if f < compare_until {
            reference.run_frame_with(pads, &mut Interp);
        }
        if out.vi.origin != last_origin {
            last_origin = out.vi.origin;
            origin_changed_at = f + 1;
        }
        recent.push_back(out.samples);
        if recent.len() > 60 {
            recent.pop_front();
        }
        for (_, cp) in s.checkpoints().iter().filter(|c| c.0 == f + 1) {
            let at = format!("{name}/{cp} (frame {})", f + 1);
            if m.cpu.unimplemented != 0 {
                fails.push(format!("{at}: {} unimplemented instructions", m.cpu.unimplemented));
            }
            if m.bus.unmapped != 0 {
                fails.push(format!("{at}: {} unmapped accesses", m.bus.unmapped));
            }
            if f + 1 - origin_changed_at > 10 {
                fails.push(format!("{at}: the picture last changed at frame {origin_changed_at}"));
            }
            let all: Vec<i16> = recent.iter().flatten().copied().collect();
            let rms = (all.iter().map(|&v| v as f64 * v as f64).sum::<f64>() / all.len().max(1) as f64).sqrt();
            if !cp.ends_with("_quiet") && rms <= 100.0 {
                fails.push(format!("{at}: silent, rms {rms:.0} over the last second"));
            }
            if f < compare_until && reference.state_hash() != m.state_hash() {
                fails.push(format!("{at}: the recompiled state differs from the interpreter's"));
            }
        }
    }
    fails
}

#[test]
#[ignore]
fn every_session_plays_clean() {
    let fails: Vec<String> = std::thread::scope(|sc| {
        let runs: Vec<_> = SCRIPTS.iter().map(|n| sc.spawn(move || play(n))).collect();
        runs.into_iter().flat_map(|r| r.join().unwrap()).collect()
    });
    assert!(fails.is_empty(), "{} failed checks:\n{}", fails.len(), fails.join("\n"));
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
    let (mut first, mut last) = (0.0f64, 0.0f64);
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
    last = last.max(t.elapsed().as_secs_f64());
    let grew = resident_bytes().saturating_sub(base);
    println!("first 1000 frames {first:.2} s, last 1000 {last:.2} s; resident grew {} MB", grew >> 20);
    assert_eq!(m.cpu.unimplemented, 0);
    assert!(grew < 32 << 20, "resident memory grew {} MB", grew >> 20);
    assert!(last <= first * 1.10, "slower at the end: {last:.2} s against {first:.2} s");
}

/// Plays a script rendering every frame with sharp text; returns what text
/// replacement did.
fn text_stats(name: &str) -> render::text::TextStats {
    let s = script(name);
    let mut m = machine();
    m.bus.pif.present = s.ports();
    let mut jit = cfjit::Jit::chained();
    jit.precompile(&mut m.bus, m.entry);
    let mut gpu = render::Headless::new(1).expect("a GPU");
    gpu.renderer.set_text_replacement(true);
    for f in 0..s.length() {
        let out = m.run_frame_with(s.pads(f), &mut jit);
        gpu.frame(&out.draws, &out.vi, &out.fb);
    }
    gpu.renderer.take_text_stats()
}

#[test]
#[ignore]
fn game_text_is_replaced() {
    let all: Vec<(&str, render::text::TextStats)> = std::thread::scope(|sc| {
        let runs: Vec<_> = SCRIPTS.iter().map(|n| (*n, sc.spawn(move || text_stats(n)))).collect();
        runs.into_iter().map(|(n, r)| (n, r.join().unwrap())).collect()
    });
    for (name, stats) in &all {
        println!("{name}: {} letters redrawn", stats.replaced);
        let unknown: Vec<String> = stats.unknown.iter().map(|k| format!("{k:016X}")).collect();
        assert!(unknown.is_empty(), "{name}: small textures neither letters nor listed as not text: {unknown:?}");
    }
    let options = &all.iter().find(|(n, _)| *n == "options").unwrap().1;
    assert!(options.replaced >= 20, "{} letters redrawn on the options pages", options.replaced);
}
