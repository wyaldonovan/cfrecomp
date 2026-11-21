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
    assert_eq!(a.state_hash(), b.state_hash());
}

#[test]
#[ignore]
fn rom_submits_gfx_and_audio_tasks_with_known_ucode() {
    use n64types::Ucode;
    let mut m = machine();
    for _ in 0..300 {
        m.run_frame(NO_PADS);
    }
    let r = &m.bus.rsp;
    assert!(r.gfx_tasks > 0 && r.audio_tasks > 0, "gfx {} audio {}", r.gfx_tasks, r.audio_tasks);
    for (u, _) in &r.ucodes_seen {
        assert!(
            matches!(u, Ucode::F3dex121 | Ucode::F3dlx121Non | Ucode::F3dlx121Rej | Ucode::F3dlp121Rej | Ucode::Audio),
            "unexpected ucode {u:?}"
        );
    }
}

#[test]
#[ignore]
fn idle_skipping_changes_nothing() {
    let mut a = machine();
    let mut b = machine();
    b.idle_skip = false;
    // Through the title screen (frame 1000).
    for _ in 0..1000 {
        a.run_frame(NO_PADS);
        b.run_frame(NO_PADS);
    }
    assert!(a.idle_skipped > 0, "the skip never fired");
    assert_eq!(b.idle_skipped, 0);
    assert_eq!(a.state_hash(), b.state_hash());
}

#[test]
#[ignore]
fn wrong_boot_chip_is_refused() {
    let path = std::env::var("CF_ROM").expect("set CF_ROM");
    let mut bytes = std::fs::read(path).unwrap();
    bytes[0x40] ^= 0xFF;
    let err = Machine::boot(Rom::from_bytes(bytes).unwrap()).err().expect("refused");
    assert!(err.to_string().contains("6102"), "{err}");
    assert!(err.to_string().contains("NC2E"), "{err}");
}

#[test]
#[ignore]
fn bad_entry_point_is_refused_not_a_panic() {
    let path = std::env::var("CF_ROM").expect("set CF_ROM");
    let mut bytes = std::fs::read(path).unwrap();
    // The entry point is outside the boot-code CRC: a bad dump can pass that.
    bytes[8..12].copy_from_slice(&0x8078_0000u32.to_be_bytes());
    let err = Machine::boot(Rom::from_bytes(bytes).unwrap()).err().expect("refused");
    assert!(err.to_string().contains("NC2E"), "{err}");
}

#[test]
#[ignore]
fn state_hash_covers_cpu_and_devices() {
    let pair = || {
        let (mut a, mut b) = (machine(), machine());
        for _ in 0..5 {
            a.run_frame(NO_PADS);
            b.run_frame(NO_PADS);
        }
        assert_eq!(a.state_hash(), b.state_hash());
        (a, b)
    };
    let changes: [(&str, fn(&mut Machine)); 6] = [
        ("hi", |m| m.cpu.hi ^= 1),
        ("count", |m| m.cpu.cop0.count ^= 1),
        ("random", |m| m.cpu.cop0.random ^= 1),
        ("fpu", |m| m.cpu.fpu.fgr[3] ^= 1),
        ("mi mask", |m| m.bus.mi.mask ^= 1),
        ("ai rate", |m| m.bus.ai.dacrate ^= 1),
    ];
    for (name, change) in changes {
        let (mut a, b) = pair();
        change(&mut a);
        assert_ne!(a.state_hash(), b.state_hash(), "{name} is not in the hash");
    }
}

#[test]
#[ignore]
fn a_start_press_reaches_the_game() {
    let mut a = machine();
    let mut b = machine();
    let start = [PadState { buttons: 0x1000, x: 0, y: 0 }, NO_PADS[1], NO_PADS[2], NO_PADS[3]];
    let mut seen = false;
    for f in 0..1100u64 {
        a.run_frame(NO_PADS);
        b.run_frame(if (1000..=1003).contains(&f) { start } else { NO_PADS });
        if (1000..=1004).contains(&f) {
            let d = b.bus.si.dram_addr as usize;
            seen |= b.bus.rdram[d..d + 64].windows(2).any(|w| w == [0x10, 0x00]);
        }
    }
    assert!(seen, "the game's controller buffer never held Start");
    assert_ne!(a.state_hash(), b.state_hash(), "pressing Start changed nothing");
}
