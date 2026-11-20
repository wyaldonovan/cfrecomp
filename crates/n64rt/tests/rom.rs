//! Tests on the user's own ROM. Run with
//! `CF_ROM=<path> cargo test --release -p n64rt -- --ignored`.
//! They fail, not skip, when CF_ROM is unset.

use n64rom::Rom;
use n64rt::{Machine, PadState};
use std::collections::HashSet;

fn machine() -> Machine {
    let path = std::env::var("CF_ROM").expect("set CF_ROM to your Clay Fighter ROM");
    Machine::boot(Rom::open(path.as_ref()).unwrap()).unwrap()
}

const NO_PADS: [PadState; 4] = [PadState { buttons: 0, x: 0, y: 0 }; 4];

#[test]
#[ignore]
fn boots_and_takes_vi_interrupts() {
    let mut m = machine();
    for _ in 0..120 {
        m.run_frame(NO_PADS);
    }
    assert_eq!(m.cpu.unimplemented, 0, "unimplemented instructions");
    assert!(m.bus.vi_acks >= 100, "VI interrupts acknowledged: {}", m.bus.vi_acks);
}

#[test]
#[ignore]
fn game_swaps_framebuffers() {
    let mut m = machine();
    let mut origins = HashSet::new();
    for _ in 0..300 {
        let out = m.run_frame(NO_PADS);
        if out.vi.origin != 0 {
            origins.insert(out.vi.origin);
        }
    }
    assert!(origins.len() >= 2, "framebuffer origins seen: {origins:X?}");
}

#[test]
#[ignore]
fn same_inputs_same_ram() {
    let mut a = machine();
    let mut b = machine();
    for _ in 0..300 {
        a.run_frame(NO_PADS);
        b.run_frame(NO_PADS);
    }
    assert_eq!(a.ram_hash(), b.ram_hash());
}

#[test]
#[ignore]
fn wrong_boot_chip_is_refused() {
    let path = std::env::var("CF_ROM").expect("set CF_ROM");
    let mut bytes = std::fs::read(path).unwrap();
    bytes[0x40] ^= 0xFF;
    let err = Machine::boot(Rom::from_bytes(bytes).unwrap()).err().expect("refused");
    assert!(err.to_string().contains("6102"), "{err}");
}
