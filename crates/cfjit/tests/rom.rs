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

fn agree(frames: u64, pads: fn(u64) -> [PadState; 4]) {
    let mut a = machine();
    let mut b = machine();
    let mut jit = cfjit::Jit::new();
    for f in 0..frames {
        a.run_frame(pads(f));
        b.run_frame_with(pads(f), &mut jit);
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
