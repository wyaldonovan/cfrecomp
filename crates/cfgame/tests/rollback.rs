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

fn net_pads(s: &Script, f: u64) -> [cfgame::online::NetPad; 2] {
    let p = s.pads(f);
    [p[0].into(), p[1].into()]
}

/// GGRS's sync test: every frame it rolls back 7 frames, re-simulates
/// them and compares checksums with the first run, through the menus,
/// character select and into the fight. Any state the snapshots miss, or
/// anything not decided by the inputs, fails it.
#[test]
#[ignore]
fn ggrs_sync_test_over_a_vs_match() {
    let s = vs_match();
    let (mut m, mut jit) = boot(&s);
    let mut session = ggrs::SessionBuilder::<cfgame::online::GgrsConfig>::new()
        .with_num_players(2)
        .unwrap()
        .with_check_distance(7)
        .with_input_delay(0)
        .start_synctest_session()
        .unwrap();
    let mut ring = cfgame::online::Ring::default();
    for f in 0..2700u64 {
        let pads = net_pads(&s, f);
        for (h, p) in pads.iter().enumerate() {
            session.add_local_input(h, *p).unwrap();
        }
        let requests = session.advance_frame().unwrap_or_else(|e| panic!("frame {f}: {e}"));
        cfgame::online::handle(requests, &mut m, &mut jit, &mut ring, 1);
    }
    assert!(cfgame::online::fighting(&m), "the run reached the fight");
}

/// Online nobody can pause a fight: Start pressed mid-fight changes the
/// game offline (it pauses), and changes nothing at all online.
#[test]
#[ignore]
fn start_cannot_pause_a_fight_online() {
    use cfgame::online::{step, NetPad};
    let s = vs_match();
    let (mut m, mut jit) = boot(&s);
    // Into the fight (the always-on unlock moves the menus' timing a little).
    let mut f0 = 0;
    while !cfgame::online::fighting(&m) || f0 < 2450 {
        step(&mut m, &mut jit, net_pads(&s, f0));
        f0 += 1;
        assert!(f0 < 4000, "never reached the fight");
    }
    // Well into it: past the round's opening.
    for _ in 0..200 {
        step(&mut m, &mut jit, net_pads(&s, f0));
        f0 += 1;
    }
    assert!(cfgame::online::fighting(&m), "in the fight at frame {f0}");
    let at = m.snapshot();
    let start = |mut p: [NetPad; 2], f: u64| {
        if (f0 + 10..f0 + 14).contains(&f) {
            p[0].buttons |= n64types::buttons::START;
        }
        p
    };
    let mut run = |m: &mut Machine, online: bool, press: bool| {
        m.restore(&at);
        for f in f0..f0 + 300 {
            let p = if press { start(net_pads(&s, f), f) } else { net_pads(&s, f) };
            if online {
                step(m, &mut jit, p);
            } else {
                cfgame::game::apply(&mut m.bus.rdram, &cfgame::game::UNLOCK_ALL);
                m.run_frame_with([p[0].pad(), p[1].pad(), Default::default(), Default::default()], &mut jit);
            }
        }
        m.state_hash()
    };
    let plain = run(&mut m, true, false);
    let pressed_online = run(&mut m, true, true);
    let plain_offline = run(&mut m, false, false);
    let pressed_offline = run(&mut m, false, true);
    assert_eq!(plain, plain_offline, "online and offline agree without Start");
    assert_ne!(pressed_offline, plain_offline, "offline, Start pauses the fight");
    assert_eq!(pressed_online, plain, "online, Start does nothing in a fight");
}

/// After a match the game goes back to character select, where Start picks
/// a fighter: online, Start works again there, and a second fight (the
/// rematch) starts.
#[test]
#[ignore]
fn a_rematch_after_the_fight_works_online() {
    use cfgame::online::{fighting, step, NetPad};
    let s = vs_match();
    let (mut m, mut jit) = boot(&s);
    let mut fought = false;
    for f in 0..s.length() {
        step(&mut m, &mut jit, net_pads(&s, f));
        fought |= fighting(&m);
    }
    assert!(fought, "the scripted match had a fight");
    assert!(!fighting(&m), "back at character select after the match");
    // Without Start nobody picks: no second fight in that time.
    let at_select = m.snapshot();
    let first = s.length();
    for _ in 0..3000 {
        step(&mut m, &mut jit, [NetPad::default(); 2]);
    }
    assert!(!fighting(&m), "no fight without picking");
    // Both pick with Start, then the second fight starts.
    m.restore(&at_select);
    let start = |f: u64, at: u64| if (at..at + 4).contains(&f) { n64types::buttons::START } else { 0 };
    let mut f = first;
    while !fighting(&m) {
        let p = [NetPad { buttons: start(f, first + 60), ..Default::default() }, NetPad { buttons: start(f, first + 160), ..Default::default() }];
        step(&mut m, &mut jit, p);
        f += 1;
        assert!(f < first + 3000, "no second fight");
    }
}

/// What rollback costs mid-fight: saving a frame must stay well under a
/// millisecond and a half, restoring under two (16.7 ms is the whole frame).
#[test]
#[ignore]
fn rollback_costs_fit_in_a_frame() {
    use cfgame::online::{step, Ring};
    let s = vs_match();
    let (mut m, mut jit) = boot(&s);
    for f in 0..3000 {
        step(&mut m, &mut jit, net_pads(&s, f));
    }
    let mut ring = Ring::default();
    for f in 0..16 {
        ring.save(f, &m);
    }
    let n = 200;
    let t = std::time::Instant::now();
    for f in 0..n {
        ring.save(f, &m);
    }
    let save = t.elapsed() / n as u32;
    let snap = ring.get(3).unwrap().clone();
    let t = std::time::Instant::now();
    for _ in 0..n {
        m.restore(&snap);
    }
    let restore = t.elapsed() / n as u32;
    let t = std::time::Instant::now();
    for f in 3000..3000 + n as u64 {
        step(&mut m, &mut jit, net_pads(&s, f));
    }
    let frame = t.elapsed() / n as u32;
    let t = std::time::Instant::now();
    for _ in 0..n {
        cfgame::online::checksum(&m);
    }
    let sum = t.elapsed() / n as u32;
    println!("save {save:?}  restore {restore:?}  frame {frame:?}  checksum {sum:?}");
    assert!(save < std::time::Duration::from_micros(1500), "save {save:?}");
    assert!(restore < std::time::Duration::from_millis(2), "restore {restore:?}");
}
