//! Shared by the ROM session tests: the scripts, and a player that checks
//! a session at its checkpoints.
#![allow(dead_code)]

use cfgame::script::Script;
use n64rom::Rom;
use n64rt::{Interp, Machine};
use std::collections::VecDeque;

pub const SCRIPTS: [&str; 4] = ["attract", "vs_match", "arcade", "options"];

pub fn machine() -> Machine {
    let path = std::env::var("CF_ROM").expect("set CF_ROM to your Clay Fighter ROM");
    Machine::boot(Rom::open(path.as_ref()).unwrap()).unwrap()
}

pub fn script(name: &str) -> Script {
    let path = format!("{}/tests/scripts/{name}.txt", env!("CARGO_MANIFEST_DIR"));
    Script::parse(&std::fs::read_to_string(&path).unwrap()).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// What a session did: every failed check, and text replacement's record
/// when it was rendered.
pub struct Session {
    pub fails: Vec<String>,
    pub text: render::text::TextStats,
}

/// Plays one script recompiled, rendering every frame at `scale` with sharp
/// text when given. At every checkpoint: no unimplemented instructions or
/// unmapped accesses, a picture that changed within 10 frames, sound over
/// the last second (unless the name ends `_quiet`), and at the first two
/// checkpoints the interpreter's state.
pub fn play(name: &str, scale: Option<u32>) -> Session {
    let s = script(name);
    let mut m = machine();
    m.bus.pif.present = s.ports();
    let mut jit = cfjit::Jit::chained();
    jit.precompile(&mut m.bus, m.entry);
    let mut gpu = scale.map(|k| {
        let mut g = render::Headless::new(k).expect("a GPU");
        g.renderer.set_text_replacement(true);
        g
    });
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
        if let Some(g) = gpu.as_mut() {
            g.frame(&out.draws, &out.vi, &out.fb);
        }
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
    let text = gpu.as_mut().map(|g| g.renderer.take_text_stats()).unwrap_or_default();
    Session { fails, text }
}

/// Every script at once, one thread each.
pub fn play_all(scale: Option<u32>) -> Vec<(&'static str, Session)> {
    std::thread::scope(|sc| {
        let runs: Vec<_> = SCRIPTS.iter().map(|n| (*n, sc.spawn(move || play(n, scale)))).collect();
        runs.into_iter().map(|(n, r)| (n, r.join().unwrap())).collect()
    })
}

/// Text checks: no small rectangle texture missing from the glyph table,
/// and on the options pages, letters redrawn, the menu font's X among them
/// ("SFX VOICE VOLUME", seen only there: the script reached the options).
pub fn text_fails(all: &[(&str, Session)]) -> Vec<String> {
    const MENU_X: u64 = 0x3B24_9D34_165A_675A;
    let mut fails = Vec::new();
    for (name, s) in all {
        if !s.text.unknown.is_empty() {
            let keys: Vec<String> = s.text.unknown.iter().map(|k| format!("{k:016X}")).collect();
            fails.push(format!("{name}: small textures neither letters nor listed as not text: {keys:?}"));
        }
        if *name == "options" {
            if s.text.replaced < 20 {
                fails.push(format!("options: {} letters redrawn", s.text.replaced));
            }
            if !s.text.drawn.contains(&MENU_X) {
                fails.push("options: the options page was never reached (no SFX on screen)".into());
            }
        }
    }
    fails
}
