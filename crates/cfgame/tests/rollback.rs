//! Snapshots and rollback: the game restored to an earlier frame and played
//! forward again must arrive at exactly the same state. Needs CF_ROM.

mod common;

use cfgame::script::Script;
use n64rt::Machine;

fn rom() -> n64rom::Rom {
    let path = std::env::var("CF_ROM").expect("set CF_ROM to your Clay Fighter ROM");
    n64rom::Rom::open(path.as_ref()).unwrap()
}

fn vs_match() -> Script {
    Script::parse(include_str!("scripts/vs_match.txt")).unwrap()
}

fn boot(script: &Script) -> (Machine, cfjit::Jit) {
    let mut m = Machine::boot(rom()).unwrap();
    let mut jit = cfjit::Jit::chained();
    jit.precompile(&mut m.bus, m.entry);
    m.bus.pif.present = script.ports();
    (m, jit)
}

/// Restored to a snapshot and run again with the same inputs, the game
/// reaches the same state, including across the load from the menus into a
/// fight (new code over old in RAM, so stale compiled code must go).
#[test]
#[ignore]
fn a_restored_snapshot_plays_forward_identically() {
    let s = vs_match();
    let (mut m, mut jit) = boot(&s);
    for f in 0..1300 {
        m.run_frame_with(s.pads(f), &mut jit);
    }
    let at_menus = m.snapshot();
    let at_menus_hash = m.state_hash();
    for f in 1300..2600 {
        m.run_frame_with(s.pads(f), &mut jit);
    }
    let first = m.state_hash();
    let in_fight = m.snapshot();
    for f in 2600..2900 {
        m.run_frame_with(s.pads(f), &mut jit);
    }
    let later = m.state_hash();

    m.restore(&at_menus);
    assert_eq!(m.state_hash(), at_menus_hash, "restore puts back every byte");
    for f in 1300..2600 {
        m.run_frame_with(s.pads(f), &mut jit);
    }
    assert_eq!(m.state_hash(), first, "menus to fight again: same state");

    m.restore(&in_fight);
    for f in 2600..2900 {
        m.run_frame_with(s.pads(f), &mut jit);
    }
    assert_eq!(m.state_hash(), later, "in the fight again: same state");
}

/// A run that rolls back 7 frames and replays them every frame ends exactly
/// where a straight run does, over menus, select and the fight.
#[test]
#[ignore]
fn rolling_back_every_frame_changes_nothing() {
    let s = vs_match();
    let end = 3200;
    let (mut straight, mut jit) = boot(&s);
    for f in 0..end {
        straight.run_frame_with(s.pads(f), &mut jit);
    }
    let (mut m, mut jit) = boot(&s);
    let mut ring: std::collections::VecDeque<(u64, n64rt::Snapshot)> = Default::default();
    let mut f = 0;
    while f < end {
        ring.push_back((f, m.snapshot()));
        if ring.len() > 8 {
            ring.pop_front();
        }
        m.run_frame_with(s.pads(f), &mut jit);
        f += 1;
        if f % 2 == 0 && f > 8 {
            // Back 7 frames, then forward again to where we were.
            let (back, snap) = ring.iter().find(|(g, _)| *g + 7 == f).map(|(g, s)| (*g, s.clone())).unwrap();
            m.restore(&snap);
            for g in back..f {
                m.run_frame_with(s.pads(g), &mut jit);
            }
        }
    }
    assert_eq!(m.state_hash(), straight.state_hash());
}
