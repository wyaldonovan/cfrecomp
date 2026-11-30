//! The recompiler against the interpreter on the user's own ROM. Run with
//! `CF_ROM=<path> cargo test --release -p cfjit --test rom -- --ignored`.
//! Fails, not skips, without CF_ROM.

use n64rom::Rom;
use n64rt::{Machine, PadState};

fn machine() -> Machine {
    let path = std::env::var("CF_ROM").expect("set CF_ROM to your Clay Fighter ROM");
    Machine::boot(Rom::open(path.as_ref()).unwrap()).unwrap()
}

const NO_PADS: [PadState; 4] = [PadState { buttons: 0, x: 0, y: 0 }; 4];

/// Start presses past the title, then A presses through the menus.
pub fn script(f: u64) -> [PadState; 4] {
    let mut p = NO_PADS;
    if f >= 1050 && f % 120 < 4 {
        p[0].buttons = if f < 1500 { 0x1000 } else { 0x8000 };
    }
    p
}

/// Where two machines differ: CPU registers, device state, RAM.
fn report(a: &Machine, b: &Machine) {
    for r in 0..32 {
        if a.cpu.gpr[r] != b.cpu.gpr[r] {
            println!("gpr {r}: {:016X} vs {:016X}", a.cpu.gpr[r], b.cpu.gpr[r]);
        }
    }
    let (ca, cb) = (a.cpu.state_bytes(), b.cpu.state_bytes());
    for (i, (x, y)) in ca.chunks(8).zip(cb.chunks(8)).enumerate() {
        if x != y {
            println!("cpu state word {i}: {:016X} vs {:016X}", u64::from_le_bytes(x.try_into().unwrap()), u64::from_le_bytes(y.try_into().unwrap()));
        }
    }
    let (da, db) = (a.bus.state_bytes(), b.bus.state_bytes());
    let n = da.iter().zip(&db).filter(|(x, y)| x != y).count();
    println!("device state bytes differing: {n} (lengths {} {})", da.len(), db.len());
    let fa: Vec<u64> = da[8256..].chunks(8).map(|c| u64::from_le_bytes(c.try_into().unwrap())).collect();
    let fb: Vec<u64> = db[8256..].chunks(8).map(|c| u64::from_le_bytes(c.try_into().unwrap())).collect();
    println!("device tail a: {:?}", &fa[55..]);
    println!("device tail b: {:?}", &fb[55..]);
    println!("ai queue a {:?} b {:?}", a.bus.ai.queue, b.bus.ai.queue);
    for (i, (x, y)) in da.iter().zip(&db).enumerate() {
        if x != y {
            let region = if i < 4096 { format!("dmem {i:03X}") } else if i < 8192 { format!("imem {:03X}", i - 4096) } else if i < 8256 { format!("pif {}", i - 8192) } else { format!("field {} byte {}", (i - 8256) / 8, (i - 8256) % 8) };
            println!("device byte {i} ({region}): {x:02X} vs {y:02X}");
        }
    }
    let mut shown = 0;
    for i in (0..0x40_0000).step_by(4) {
        if a.bus.rdram[i..i + 4] != b.bus.rdram[i..i + 4] {
            if shown < 12 {
                println!("ram {:08X}: {:02X?} vs {:02X?}", 0x8000_0000u32 + i as u32, &a.bus.rdram[i..i + 4], &b.bus.rdram[i..i + 4]);
            }
            shown += 1;
        }
    }
    println!("ram words differing: {shown}");
}

fn agree(frames: u64, pads: fn(u64) -> [PadState; 4]) {
    let mut a = machine();
    let mut b = machine();
    let mut jit = cfjit::Jit::chained();
    for f in 0..frames {
        a.run_frame(pads(f));
        b.run_frame_with(pads(f), &mut jit);
        if a.state_hash() != b.state_hash() {
            report(&a, &b);
        }
        assert!(
            a.state_hash() == b.state_hash(),
            "engines differ after frame {f}: pc {:08X} vs {:08X}, cycles {} vs {}",
            a.cpu.pc() as u32,
            b.cpu.pc() as u32,
            a.cpu.cycles,
            b.cpu.cycles
        );
    }
    println!("{frames} frames agree; {} blocks compiled, {} interpreted", jit.compiled_blocks(), jit.interpreted_blocks);
}

#[test]
#[ignore]
fn engines_agree_frame_by_frame() {
    agree(300, |_| NO_PADS);
}

#[test]
#[ignore]
fn engines_agree_through_the_menus() {
    agree(2000, script);
}

#[test]
#[ignore]
fn jit_speed_report() {
    let mut m = machine();
    let mut jit = cfjit::Jit::chained();
    let t = std::time::Instant::now();
    for f in 0..1000 {
        m.run_frame_with(script(f), &mut jit);
    }
    let s = t.elapsed().as_secs_f64();
    let (native, helper) = jit.insn_counts();
    println!(
        "jit: {:.1} frames/s, {} blocks, {} native / {} helper instructions compiled, {} skipped idle",
        1000.0 / s,
        jit.compiled_blocks(),
        native,
        helper,
        m.idle_skipped
    );
}

fn verify_run(frames: u64, plant: bool) -> cfjit::Verify {
    let mut m = machine();
    let mut v = cfjit::Verify::new();
    v.plant_addu_as_subu(plant);
    for f in 0..frames {
        m.run_frame_with(script(f), &mut v);
    }
    println!(
        "verify: {} verified, {} unverifiable, {} mismatches",
        v.verified, v.unverifiable, v.mismatches
    );
    v
}

#[test]
#[ignore]
fn verify_mode_finds_no_mismatch() {
    let v = verify_run(1000, false);
    assert_eq!(v.mismatches, 0);
    assert!(v.verified > 100_000, "verified {}", v.verified);
}

#[test]
#[ignore]
fn verify_catches_a_planted_codegen_bug() {
    let v = verify_run(200, true);
    assert!(v.mismatches > 0, "a miscompiled ADDU went unnoticed");
}

#[test]
#[ignore]
fn most_code_is_compiled_before_it_runs() {
    let mut m = machine();
    let t = std::time::Instant::now();
    let mut jit = cfjit::Jit::chained();
    jit.precompile(&mut m.bus, m.entry);
    let secs = t.elapsed().as_secs_f64();
    let pre = jit.compiled_blocks();
    for f in 0..4000 {
        m.run_frame_with(script(f), &mut jit);
    }
    let late = jit.compiled_blocks() - pre;
    let (used, arena) = jit.code_bytes();
    println!("precompiled {pre} blocks in {secs:.2} s; {late} compiled late over 4000 frames");
    println!("code memory {:.1} MB of a {} MB arena, {} rebuilds", used as f64 / 1048576.0, arena >> 20, jit.rebuilds);
    assert!(used * 2 < arena, "the game's code fills over half the code arena");
    assert!((late as f64) < 0.10 * (pre + late) as f64, "{late} late of {}", pre + late);
}

#[test]
#[ignore]
fn late_blocks_still_agree() {
    let mut a = machine();
    let mut b = machine();
    let mut jit = cfjit::Jit::chained();
    jit.precompile(&mut b.bus, b.entry);
    for f in 0..4000 {
        a.run_frame(script(f));
        b.run_frame_with(script(f), &mut jit);
        assert!(a.state_hash() == b.state_hash(), "engines differ after frame {f}");
    }
}

/// Resident memory of this process, in MB (Linux: VmRSS).
#[cfg(target_os = "linux")]
fn resident_mb() -> f64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let kb = status.lines().find_map(|l| l.strip_prefix("VmRSS:")).and_then(|v| v.trim().trim_end_matches("kB").trim().parse::<f64>().ok());
    kb.unwrap_or(0.0) / 1024.0
}

/// Resident memory of this process, in MB (Windows).
#[cfg(windows)]
fn resident_mb() -> f64 {
    #[repr(C)]
    #[derive(Default)]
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
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> isize;
        fn K32GetProcessMemoryInfo(process: isize, counters: *mut Counters, cb: u32) -> i32;
    }
    let mut c = Counters { cb: std::mem::size_of::<Counters>() as u32, ..Default::default() };
    // SAFETY: a plain Win32 call filling a struct of the size we pass.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
    c.working_set as f64 / (1024.0 * 1024.0)
}

#[test]
#[ignore]
fn jit_runs_at_full_speed_with_headroom() {
    // Speed: the best of three runs of 1000 frames (the desktop's other work
    // only ever slows a run down; the best run shows what the engine can do).
    let mut runs = Vec::new();
    for _ in 0..3 {
        let mut m = machine();
        let mut jit = cfjit::Jit::chained();
        jit.precompile(&mut m.bus, m.entry);
        let t = std::time::Instant::now();
        for f in 0..1000 {
            m.run_frame_with(script(f), &mut jit);
        }
        runs.push(1000.0 / t.elapsed().as_secs_f64());
    }
    let best = runs.iter().cloned().fold(0.0, f64::max);
    // Growth: one long run.
    let mut m = machine();
    let mut jit = cfjit::Jit::chained();
    jit.precompile(&mut m.bus, m.entry);
    for f in 0..1000 {
        m.run_frame_with(script(f), &mut jit);
    }
    let (blocks_1000, mem_1000) = (jit.compiled_blocks(), resident_mb());
    for f in 1000..5000 {
        m.run_frame_with(script(f), &mut jit);
    }
    let (blocks_5000, mem_5000) = (jit.compiled_blocks(), resident_mb());
    println!(
        "speed: runs {runs:.1?} frames/s, best {best:.1}; blocks {blocks_1000} -> {blocks_5000}; resident {mem_1000:.0} MB -> {mem_5000:.0} MB; invalidated {}",
        jit.invalidated_blocks
    );
    assert!(best >= 120.0, "{best:.1} frames/s");
    assert!(blocks_5000 as f64 <= blocks_1000 as f64 * 1.05, "blocks keep growing");
    assert!(mem_5000 <= mem_1000 * 1.05 + 16.0, "memory keeps growing");
}
