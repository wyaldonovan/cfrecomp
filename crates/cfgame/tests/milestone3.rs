//! Milestone 3: every part of the game plays clean at 4x with sharp text,
//! and a fight renders at full speed. Run with
//! `CF_ROM=<path> cargo test --release -p cfgame --test milestone3 -- --ignored`.
//! Fails, not skips, without CF_ROM.

mod common;
use common::*;

/// The VS match's fight: from "FIGHT!" on.
const FIGHT: std::ops::Range<u64> = 2300..2900;

#[test]
#[ignore]
fn milestone3_plays_clean_and_sharp() {
    let all = play_all(Some(4));
    for (name, s) in &all {
        println!("{name}: {} letters redrawn", s.text.replaced);
    }
    let mut fails: Vec<String> = all.iter().flat_map(|(_, s)| s.fails.iter().cloned()).collect();
    fails.extend(text_fails(&all));
    assert!(fails.is_empty(), "{} failed checks:\n{}", fails.len(), fails.join("\n"));

    // Full speed in a fight at 4x with sharp text: the best of three runs.
    let s = script("vs_match");
    let mut best = 0.0f64;
    for _ in 0..3 {
        let mut m = machine();
        m.bus.pif.present = s.ports();
        let mut jit = cfjit::Jit::chained();
        jit.precompile(&mut m.bus, m.entry);
        let mut gpu = render::Headless::new(4).expect("a GPU");
        gpu.renderer.set_text_replacement(true);
        for f in 0..FIGHT.start {
            m.run_frame_with(s.pads(f), &mut jit);
        }
        let t = std::time::Instant::now();
        for f in FIGHT {
            let out = m.run_frame_with(s.pads(f), &mut jit);
            gpu.frame(&out.draws, &out.vi, &out.fb);
        }
        let _ = gpu.capture(); // waits for the GPU to finish
        best = best.max((FIGHT.end - FIGHT.start) as f64 / t.elapsed().as_secs_f64());
    }
    println!("a fight with rendering at 4x and sharp text: best {best:.1} frames/s");
    assert!(best >= 60.0, "{best:.1} frames/s");
}
