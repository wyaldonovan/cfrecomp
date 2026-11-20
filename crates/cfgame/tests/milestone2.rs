//! Milestone 2: the recompiled game matches the interpreter and runs at
//! full speed. Run with
//! `CF_ROM=<path> cargo test --release -p cfgame --test milestone2 -- --ignored`.
//! Fails, not skips, without CF_ROM.

use n64rom::Rom;
use n64rt::{Machine, PadState};
use std::collections::HashSet;

const TITLE_FRAME: u64 = 1000;
const NO_PADS: [PadState; 4] = [PadState { buttons: 0, x: 0, y: 0 }; 4];

fn machine() -> Machine {
    let path = std::env::var("CF_ROM").expect("set CF_ROM to your Clay Fighter ROM");
    Machine::boot(Rom::open(path.as_ref()).unwrap()).unwrap()
}

#[test]
#[ignore]
fn recompiled_game_matches_and_runs_full_speed() {
    // The same states as the interpreter at frames 300 and 1000.
    let mut reference = machine();
    let mut m = machine();
    let mut jit = cfjit::Jit::chained();
    jit.precompile(&mut m.bus, m.entry);
    let mut gpu = render::Headless::new(2).expect("a GPU");
    let mut audio = Vec::new();
    let t = std::time::Instant::now();
    for f in 0..TITLE_FRAME {
        reference.run_frame(NO_PADS);
        let out = m.run_frame_with(NO_PADS, &mut jit);
        gpu.frame(&out.draws, &out.vi, &out.fb);
        if f >= TITLE_FRAME - 600 {
            audio.extend_from_slice(&out.samples);
        }
        if f + 1 == 300 || f + 1 == TITLE_FRAME {
            assert!(reference.state_hash() == m.state_hash(), "recompiled state differs at frame {}", f + 1);
        }
    }
    let _ = t;

    // The title screen, picture and sound, from the recompiled game.
    assert_eq!(m.cpu.unimplemented, 0);
    assert_eq!(m.bus.unmapped, 0);
    let (w, h, px) = gpu.capture();
    assert_eq!((w, h), (640, 480));
    let lit = px.chunks(4).filter(|p| p[0] as u32 + p[1] as u32 + p[2] as u32 > 30).count();
    let colors: HashSet<[u8; 3]> = px.chunks(4).map(|p| [p[0], p[1], p[2]]).collect();
    assert!(lit >= 8000, "non-black pixels: {lit}");
    assert!(colors.len() >= 32, "distinct colors: {}", colors.len());
    let rms = (audio.iter().map(|&s| s as f64 * s as f64).sum::<f64>() / audio.len().max(1) as f64).sqrt();
    assert!(rms > 200.0, "sound: rms {rms:.0}");

    // Full speed with rendering at 2x: the best of three runs of 600 frames.
    let mut best = 0.0f64;
    for _ in 0..3 {
        let mut m = machine();
        let mut jit = cfjit::Jit::chained();
        jit.precompile(&mut m.bus, m.entry);
        let t = std::time::Instant::now();
        for _ in 0..600 {
            let out = m.run_frame_with(NO_PADS, &mut jit);
            gpu.frame(&out.draws, &out.vi, &out.fb);
        }
        best = best.max(600.0 / t.elapsed().as_secs_f64());
    }
    println!("with rendering at 2x: best {best:.1} frames/s");
    assert!(best >= 60.0, "{best:.1} frames/s");
}
