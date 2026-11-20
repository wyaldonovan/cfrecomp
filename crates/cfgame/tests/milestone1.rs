//! Milestone 1: the game reaches its title screen with picture and sound.
//! Run with `CF_ROM=<path> cargo test --release -p cfgame --test milestone1 -- --ignored`.
//! Fails, not skips, without CF_ROM.

use n64rom::Rom;
use n64rt::{Machine, PadState};
use std::collections::HashSet;

/// The title screen ("Clay Fighter Sculptor's Cut" over the island) shows
/// at this frame with no buttons pressed.
const TITLE_FRAME: u64 = 1000;
const NO_PADS: [PadState; 4] = [PadState { buttons: 0, x: 0, y: 0 }; 4];

fn machine() -> Machine {
    let path = std::env::var("CF_ROM").expect("set CF_ROM to your Clay Fighter ROM");
    let rom = Rom::open(path.as_ref()).unwrap();
    rom.check_clay_fighter().unwrap();
    Machine::boot(rom).unwrap()
}

#[test]
#[ignore]
fn reaches_title_with_picture_and_sound() {
    let mut m = machine();
    let mut gpu = render::Headless::new(1).expect("a GPU");
    let mut audio: Vec<i16> = Vec::new();
    let mut gfx_per_frame = Vec::new();
    for f in 0..TITLE_FRAME {
        let out = m.run_frame(NO_PADS);
        gpu.frame(&out.draws, &out.vi, &out.fb);
        gfx_per_frame.push(out.draws.len());
        if f >= TITLE_FRAME - 600 {
            audio.extend_from_slice(&out.samples);
        }
    }

    assert_eq!(m.cpu.unimplemented, 0, "unimplemented instructions");
    assert_eq!(m.bus.unmapped, 0, "unmapped accesses");

    let last60 = &gfx_per_frame[gfx_per_frame.len() - 60..];
    assert!(last60.iter().all(|&n| n >= 1), "a graphics task every frame: {last60:?}");

    let (w, h, px) = gpu.capture();
    assert_eq!((w, h), (320, 240));
    let lit = px.chunks(4).filter(|p| p[0] as u32 + p[1] as u32 + p[2] as u32 > 30).count();
    let colors: HashSet<[u8; 3]> = px.chunks(4).map(|p| [p[0], p[1], p[2]]).collect();
    assert!(lit >= 2000, "non-black pixels: {lit}");
    assert!(colors.len() >= 32, "distinct colors: {}", colors.len());

    let rms = (audio.iter().map(|&s| s as f64 * s as f64).sum::<f64>() / audio.len().max(1) as f64).sqrt();
    assert!(rms > 200.0, "sound over the last 600 frames: rms {rms:.0}");

    let mut again = machine();
    for _ in 0..TITLE_FRAME {
        again.run_frame(NO_PADS);
    }
    assert_eq!(m.state_hash(), again.state_hash(), "two runs differ");
}
